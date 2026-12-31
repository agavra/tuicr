//! Explicit reuse of marks; selecting a source never resumes that review.

use super::*;
use crate::model::review_marks::{AppliedReviewMarks, record_verified_coverage};
use crate::review_store::{ReviewStore, SessionKind, SessionRef, SessionSummary};

#[derive(Default)]
pub struct ApplyReviewState {
    pub sources: Vec<SessionSummary>,
    pub draft: Option<String>,
    pub list_state: ratatui::widgets::ListState,
    before_draft: usize,
    destination_id: String,
    selection: Option<(usize, usize)>,
}

impl ApplyReviewState {
    pub fn filtered_indices(&self) -> Vec<usize> {
        let needle = self.draft.as_deref().unwrap_or_default().to_lowercase();
        self.sources
            .iter()
            .enumerate()
            .filter(|(_, source)| source.slug.to_lowercase().contains(&needle))
            .map(|(idx, _)| idx)
            .collect()
    }

    pub fn selected_source(&self) -> Option<&SessionSummary> {
        self.filtered_indices()
            .get(self.list_state.selected().unwrap_or(0))
            .and_then(|idx| self.sources.get(*idx))
    }
}

fn local_diff_source(source: SessionDiffSource) -> bool {
    matches!(
        source,
        SessionDiffSource::WorkingTree
            | SessionDiffSource::Staged
            | SessionDiffSource::Unstaged
            | SessionDiffSource::StagedAndUnstaged
            | SessionDiffSource::CommitRange
            | SessionDiffSource::WorkingTreeAndCommits
            | SessionDiffSource::StagedUnstagedAndCommits
    )
}

/// An old commit list may not reproduce an explicit range's original base.
/// Only matching saved hashes authorize coverage; never re-resolve its spec.
pub(super) fn recover_review_coverage(
    source: &mut ReviewSession,
    vcs: &dyn VcsBackend,
    highlighter: &SyntaxHighlighter,
) {
    let missing = source.files.values().any(|review| {
        review
            .reviewed_diffs
            .iter()
            .any(|hash| !review.reviewed_diff_hunks.contains_key(hash))
    });
    if !missing || source.diff_source != SessionDiffSource::CommitRange {
        return;
    }
    let Some(ids) = source.commit_range.as_deref().filter(|ids| !ids.is_empty()) else {
        return;
    };
    let range = ResolvedRevisionRange::from_commit_ids(ids, RevisionDiffTarget::CommitList);
    if let Ok(files) = vcs.get_commit_range_diff(&range, highlighter) {
        record_verified_coverage(source, &files);
    }
}

impl App {
    pub(in crate::app) fn can_apply_review(&self) -> bool {
        self.session.diff_source == SessionDiffSource::CommitRange
            && matches!(self.diff_source, DiffSource::CommitRange(_))
            && self.pr_info.is_none()
            && self.revision_draft_paths().is_empty()
    }

    fn validate_review_source(&self, source: &ReviewSession) -> Result<()> {
        if !self.can_apply_review() {
            return Err(TuicrError::InvalidInput(
                "Apply reviewed state requires a local commit-range review".into(),
            ));
        }
        if source.id == self.session.id {
            return Err(TuicrError::InvalidInput(
                "Choose a different saved review".into(),
            ));
        }
        if !local_diff_source(source.diff_source) || source.pr_session_key.is_some() {
            return Err(TuicrError::InvalidInput(
                "The source must be a local diff review".into(),
            ));
        }
        // Local sessions are indexed by checkout path, not a shared repository
        // identity. Relative paths alone cannot establish that two roots belong
        // to the same repository.
        if std::fs::canonicalize(&source.repo_path)?
            != std::fs::canonicalize(&self.session.repo_path)?
        {
            return Err(TuicrError::InvalidInput("The source review must belong to this checkout (cross-worktree transfer is not supported)".into()));
        }
        Ok(())
    }

    pub fn enter_apply_review(&mut self) {
        if !self.can_apply_review() {
            self.set_warning("Apply reviewed state requires a local commit-range review");
            return;
        }
        if self.save_would_drop_comments() {
            self.set_warning(
                "Save or reload the pending comment clear before applying reviewed state",
            );
            return;
        }
        let result = (|| -> Result<Vec<SessionSummary>> {
            let store = ReviewStore::new();
            let mut sources = Vec::new();
            for summary in store.list_sessions_for_repo(&self.session.repo_path)? {
                if summary.kind != SessionKind::Local
                    || !summary.has_review_marks
                    || self.session_path.as_deref() == Some(summary.session_ref.path())
                {
                    continue;
                }
                let source = store.get_review(&summary.session_ref)?;
                if self.validate_review_source(&source).is_ok() && source.has_reviewed_state() {
                    sources.push(summary);
                }
            }
            Ok(sources)
        })();
        match result {
            Ok(sources) if sources.is_empty() => {
                self.set_warning("No other saved reviews with marks in this checkout")
            }
            Ok(sources) => {
                self.apply_review = ApplyReviewState {
                    sources,
                    destination_id: self.session.id.clone(),
                    selection: self.commit_selection_range,
                    ..ApplyReviewState::default()
                };
                self.apply_review.list_state.select(Some(0));
                self.input_mode = InputMode::ApplyReview;
            }
            Err(err) => self.set_error(format!("Cannot list source reviews: {err}")),
        }
    }

    pub fn cancel_apply_review(&mut self) {
        self.apply_review = ApplyReviewState::default();
        self.input_mode = InputMode::Normal;
    }

    pub fn move_apply_review_selection(&mut self, delta: isize) {
        let len = self.apply_review.filtered_indices().len();
        if len > 0 {
            let current = self.apply_review.list_state.selected().unwrap_or(0) as isize;
            self.apply_review
                .list_state
                .select(Some((current + delta).clamp(0, len as isize - 1) as usize));
        }
    }

    pub fn apply_review_filtering(&self) -> bool {
        self.input_mode == InputMode::ApplyReview && self.apply_review.draft.is_some()
    }

    pub fn begin_apply_review_filter(&mut self) {
        self.apply_review.before_draft = self.apply_review.list_state.selected().unwrap_or(0);
        self.apply_review.draft = Some(String::new());
    }

    pub fn edit_apply_review_filter(&mut self, action: crate::input::Action) {
        use crate::input::Action;
        let Some(draft) = self.apply_review.draft.as_mut() else {
            return;
        };
        match action {
            Action::InsertChar(ch) => draft.push(ch),
            Action::Paste(text) => draft.push_str(&text.replace(['\r', '\n'], "")),
            Action::DeleteChar => {
                draft.pop();
            }
            Action::DeleteWord => {
                let _ = crate::text_edit::delete_word_before(draft, draft.len());
            }
            Action::ClearLine => draft.clear(),
            _ => return,
        }
        self.apply_review.list_state.select(Some(0));
    }

    pub fn cancel_apply_review_filter(&mut self) {
        self.apply_review.draft = None;
        self.apply_review
            .list_state
            .select(Some(self.apply_review.before_draft));
    }

    pub fn confirm_apply_review(&mut self) {
        if self.session.id != self.apply_review.destination_id
            || self.commit_selection_range != self.apply_review.selection
        {
            self.cancel_apply_review();
            self.set_warning("The destination review changed; run :apply-review again");
            return;
        }
        let Some(source_ref) = self
            .apply_review
            .selected_source()
            .map(|s| s.session_ref.clone())
        else {
            self.set_warning("No source reviews match");
            return;
        };
        match self.apply_review_from(&source_ref) {
            Ok(applied) => {
                self.cancel_apply_review();
                let message = if applied.files + applied.hunks == 0 {
                    "No matching reviewed changes".into()
                } else {
                    format!(
                        "Applied reviewed state: {} file marks, {} hunk marks",
                        applied.files, applied.hunks
                    )
                };
                if applied.unverified_diffs > 0 {
                    self.set_warning(format!(
                        "{message}; {} file marks lack verifiable hunk coverage",
                        applied.unverified_diffs
                    ));
                } else {
                    self.set_message(message);
                }
            }
            Err(err) => self.set_error(format!("Reviewed state not applied: {err}")),
        }
    }

    pub(in crate::app) fn apply_review_from(
        &mut self,
        source_ref: &SessionRef,
    ) -> Result<AppliedReviewMarks> {
        let mut source = ReviewStore::new().get_review(source_ref)?;
        self.validate_review_source(&source)?;
        if self.save_would_drop_comments() {
            return Err(TuicrError::InvalidInput(
                "Save or reload the pending comment clear before applying reviewed state".into(),
            ));
        }
        recover_review_coverage(
            &mut source,
            self.vcs.as_ref(),
            self.theme.syntax_highlighter(),
        );

        let previous = self
            .line_annotations
            .get(self.diff_state.cursor_line)
            .cloned();
        let hunk = match previous.as_ref() {
            Some(
                AnnotatedLine::DiffLine {
                    file_idx, hunk_idx, ..
                }
                | AnnotatedLine::SideBySideLine {
                    file_idx, hunk_idx, ..
                }
                | AnnotatedLine::HunkHeader { file_idx, hunk_idx },
            ) => Some((*file_idx, *hunk_idx)),
            _ => None,
        };
        let file_idx = self.diff_state.current_file_idx;
        let applied = self.persist_applied_review_marks(&source)?;
        // A persisted mark must override an old temporary reveal/collapse
        // exception, just as marking the file directly would.
        if applied.files + applied.hunks > 0 {
            self.revealed_reviewed_file = None;
            self.revealed_reviewed_hunk = None;
            self.collapse_override.retain(|path, _| {
                !self
                    .diff_files
                    .iter()
                    .any(|file| file.display_path() == path && self.session.is_diff_reviewed(file))
            });
        }
        self.rebuild_annotations();
        if self.diff_files.get(file_idx).is_some() && !self.file_idx_passes_filter(file_idx) {
            self.advance_past_hidden_file(file_idx);
        } else {
            let target = previous
                .and_then(|row| {
                    self.line_annotations
                        .iter()
                        .position(|candidate| candidate == &row)
                })
                .or_else(|| hunk.and_then(|(file, hunk)| self.hunk_header_line(file, hunk)))
                .unwrap_or_else(|| self.calculate_file_scroll_offset(file_idx));
            self.move_cursor_to_annotation(target);
        }
        self.ensure_valid_tree_selection();
        Ok(applied)
    }
}
