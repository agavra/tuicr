use crate::editor::{EditorError, LaunchState};
use crate::forge::local_git::read_blob;
use crate::forge::traits::ForgeFileLinesRequest;

use super::editor_target::{materialize, short_sha, snapshot_path, snapshot_root};
use super::*;

/// The parts of a `DiffFile` that editor-target resolution needs.
///
/// Copied out before resolving so the `&mut self` message setters stay usable
/// with `self.diff_files` no longer borrowed.
struct ReviewedFile {
    display_path: PathBuf,
    old_path: Option<PathBuf>,
    new_path: Option<PathBuf>,
    status: FileStatus,
    is_binary: bool,
}

impl App {
    pub fn can_stage(&self) -> bool {
        matches!(
            self.diff_source,
            DiffSource::Unstaged | DiffSource::StagedAndUnstaged
        )
    }

    pub fn stage_reviewed_files(&mut self) {
        if !self.can_stage() {
            self.set_error("Staging only available when viewing unstaged diffs");
            return;
        }
        let reviewed_paths: Vec<_> = self
            .diff_files
            .iter()
            .filter(|file| self.is_diff_reviewed(file))
            .map(|file| {
                let path = file.display_path().clone();
                let old_path = file
                    .old_path
                    .clone()
                    .filter(|old_path| file.status == FileStatus::Renamed && *old_path != path);
                (path, old_path)
            })
            .collect();
        if reviewed_paths.is_empty() {
            self.set_warning("No reviewed files to stage");
            return;
        }
        let mut staged = 0;
        for (path, old_path) in &reviewed_paths {
            for stage_path in std::iter::once(path).chain(old_path.as_ref()) {
                if let Err(e) = self.vcs.stage_file(stage_path) {
                    self.set_error(format!("Failed to stage {}: {e}", stage_path.display()));
                    return;
                }
            }
            staged += 1;
        }
        self.set_message(format!("Staged {} reviewed file(s)", staged));
        match self.reload_diff_files() {
            Err(TuicrError::NoChanges) => {
                self.diff_files.clear();
                self.reset_diff_state();
                self.file_list_state = FileListState::default();
                self.clear_expanded_gaps();
                self.rebuild_annotations();
            }
            Err(error) => self.set_error(format!("Reload after staging failed: {error}")),
            Ok(_) => {}
        }
    }

    pub fn current_file(&self) -> Option<&DiffFile> {
        self.diff_files.get(self.diff_state.current_file_idx)
    }

    pub fn current_file_path(&self) -> Option<&PathBuf> {
        if self.is_cursor_in_overview() {
            return None;
        }
        self.current_file().map(|f| f.display_path())
    }

    /// Takes the queued editor target after action dispatch.
    ///
    /// The main event loop consumes this after leaving raw mode and the
    /// alternate screen,
    /// because `App` does not own terminal state.
    pub fn take_pending_editor_target(&mut self) -> Option<EditorTarget> {
        self.pending_editor_target.take()
    }

    /// Tracks a launched windowed editor so it gets cleaned up once it exits
    /// and a failed launch gets reported.
    pub fn track_editor_launch(&mut self, launch: EditorLaunch) {
        self.editor_launches.push(launch);
    }

    /// Cleans up exited windowed editors and reports the ones that never
    /// started.
    ///
    /// Returns whether a message was set.
    pub fn poll_editor_launches(&mut self) -> bool {
        let mut failures = Vec::new();
        self.editor_launches
            .retain_mut(|launch| match launch.poll() {
                LaunchState::Running => true,
                LaunchState::Exited => false,
                LaunchState::FailedToLaunch(status) => {
                    failures.push(status);
                    false
                }
            });
        let reported = !failures.is_empty();
        for status in failures {
            self.set_error(EditorError::Exit(status).to_string());
        }
        reported
    }

    /// Resolves the currently focused UI item into an editor target.
    ///
    /// The resolved target is queued on `pending_editor_target` so the main
    /// event loop can perform the terminal handoff.
    /// Invalid focus states are reported through the status bar instead.
    pub fn queue_editor_for_focused_item(&mut self) {
        match self.focused_panel {
            FocusedPanel::FileList => match self.get_selected_tree_item() {
                Some(FileTreeItem::File { file_idx, .. }) => {
                    self.queue_editor_for_file_idx(file_idx, None)
                }
                Some(FileTreeItem::Directory { .. }) => {
                    self.set_warning("Select a file to open in editor");
                }
                None => self.set_warning("No file selected"),
            },
            FocusedPanel::Diff => {
                let annotation = self.line_annotations.get(self.diff_state.cursor_line);
                let file_idx = match annotation {
                    Some(
                        AnnotatedLine::Expander { gap_id, .. }
                        | AnnotatedLine::HiddenLines { gap_id, .. }
                        | AnnotatedLine::ExpandedContext { gap_id, .. },
                    ) => gap_id.file_idx,
                    Some(annotation) => {
                        annotation_file_idx(annotation).unwrap_or(self.diff_state.current_file_idx)
                    }
                    None => self.diff_state.current_file_idx,
                };
                let line = match annotation {
                    Some(AnnotatedLine::ExpandedContext { gap_id, line_idx }) => self
                        .get_expanded_line(gap_id, *line_idx)
                        .and_then(|line| line.new_lineno.or(line.old_lineno)),
                    _ => self.get_line_at_cursor().map(|(line, _side)| line),
                };
                self.queue_editor_for_file_idx(file_idx, line);
            }
            FocusedPanel::Comments | FocusedPanel::CommitSelector => {
                self.set_warning("Focus a file or diff line to open in editor");
            }
        }
    }

    fn queue_editor_for_file_idx(&mut self, file_idx: usize, line: Option<u32>) {
        let Some(file) = self.diff_files.get(file_idx) else {
            self.set_warning("No file selected");
            return;
        };
        if file.is_commit_message {
            self.set_warning("Commit message has no local file to open");
            return;
        }

        let reviewed_file = ReviewedFile {
            display_path: file.display_path().clone(),
            old_path: file.old_path.clone(),
            new_path: file.new_path.clone(),
            status: file.status,
            is_binary: file.is_binary,
        };
        // PR mode's root_path is the synthetic forge:host/owner/repo
        // identity, never a real directory.
        let checkout = if self.vcs_info.root_path.is_absolute() {
            Some(self.vcs_info.root_path.clone())
        } else {
            self.forge_backend
                .as_deref()
                .and_then(|backend| backend.local_checkout_path())
        };

        // A PR diff describes the PR's revision, which the checkout may not
        // hold — resolving against the working tree would open the wrong text,
        // at a line number computed for other content.
        if let DiffSource::PullRequest(pr) = self.diff_source.clone() {
            match self.pr_editor_target(&pr, &reviewed_file, checkout.as_deref(), line) {
                Ok(target) => self.pending_editor_target = Some(target),
                Err(warning) => self.set_warning(warning),
            }
            return;
        }

        let Some(root) = checkout else {
            self.set_warning(format!(
                "Cannot open {}: no local checkout",
                reviewed_file.display_path.display()
            ));
            return;
        };

        let path = root.join(&reviewed_file.display_path);
        // Deleted files have diff rows, but no worktree file the external
        // editor can open.
        if !path.exists() {
            self.set_warning(format!(
                "Cannot open {}: file does not exist",
                path.display()
            ));
            return;
        }

        self.pending_editor_target = Some(EditorTarget {
            label: reviewed_file.display_path.display().to_string(),
            path,
            line,
        });
    }

    /// Resolve a PR file to something `$EDITOR` can open at the revision under
    /// review.
    ///
    /// The worktree copy wins when it *is* that revision, because it is the only
    /// file the user can edit. Otherwise the reviewed content goes to a
    /// read-only snapshot, so the text and the line the cursor sits on match the
    /// diff. `Err` carries the status-bar warning: nothing here is worth
    /// stopping the review for.
    fn pr_editor_target(
        &self,
        pr: &PullRequestDiffSource,
        file: &ReviewedFile,
        checkout: Option<&Path>,
        line: Option<u32>,
    ) -> std::result::Result<EditorTarget, String> {
        let display_path = file.display_path.display().to_string();
        let Some(request) = ForgeFileLinesRequest::for_file(
            pr.key.repository.clone(),
            pr.base_sha.clone(),
            pr.key.head_sha.clone(),
            file.status,
            file.old_path.as_ref(),
            file.new_path.as_ref(),
            (0, 0),
        ) else {
            return Err(format!("Cannot open {display_path}: the diff has no path"));
        };
        let revision_path = request.path.clone();
        let sha = request.sha().to_string();
        let short = short_sha(&sha).to_string();
        let worktree = checkout.map(|root| root.join(&revision_path));

        // Blob reads and forge responses are lossy UTF-8, so snapshotting a
        // binary file would corrupt it; the worktree copy is the only one safe
        // to hand over.
        if file.is_binary {
            return match worktree.filter(|path| path.exists()) {
                Some(path) => Ok(EditorTarget {
                    path,
                    line,
                    label: display_path,
                }),
                None => Err(format!(
                    "Cannot open {display_path}: binary file is not in the local checkout"
                )),
            };
        }

        let content = match checkout.and_then(|root| read_blob(root, &sha, &revision_path)) {
            Some(content) => content,
            None => match self.forge_backend.as_deref() {
                Some(backend) => backend
                    .fetch_file_content(request)
                    .map_err(|err| format!("Cannot read {display_path} at {short}: {err}"))?,
                None => {
                    return Err(format!(
                        "Cannot open {display_path}: no local checkout and no forge backend"
                    ));
                }
            },
        };

        if let Some(path) = worktree
            && std::fs::read_to_string(&path).is_ok_and(|on_disk| on_disk == content)
        {
            return Ok(EditorTarget {
                path,
                line,
                label: display_path,
            });
        }

        let root = snapshot_root(&pr.key, &sha)
            .map_err(|err| format!("Cannot write a {short} copy of {display_path}: {err}"))?;
        let Some(path) = snapshot_path(&root, &revision_path) else {
            return Err(format!(
                "Cannot open {display_path}: the path escapes the snapshot directory"
            ));
        };
        materialize(&root, &path, &content)
            .map_err(|err| format!("Cannot write a {short} copy of {display_path}: {err}"))?;
        Ok(EditorTarget {
            path,
            line,
            label: format!("{display_path} @ {short} (read-only PR copy)"),
        })
    }

    pub fn toggle_reviewed(&mut self) {
        if self.is_cursor_on_pr_description() {
            self.toggle_pr_description_reviewed();
            return;
        }
        let file_idx = self.diff_state.current_file_idx;
        self.toggle_reviewed_for_file_idx(file_idx, true);
    }

    fn is_cursor_on_pr_description(&self) -> bool {
        matches!(
            self.line_annotations.get(self.diff_state.cursor_line),
            Some(AnnotatedLine::PrInfoLine { .. })
        )
    }

    /// Mark the PR description reviewed (collapsing it to its title row) or
    /// unreviewed (expanding it again). The cursor parks on the title row,
    /// which is the only row left when collapsing.
    pub fn toggle_pr_description_reviewed(&mut self) {
        if self.pr_info.is_none() {
            return;
        }
        self.session.pr_description_reviewed = !self.session.pr_description_reviewed;
        self.dirty = true;
        self.rebuild_annotations();
        self.diff_state.cursor_line = 0;
        self.ensure_cursor_visible();
        self.autosave_marks();
    }

    /// Reviewing a file in every commit that changes it reviews it in total,
    /// which is what `tuicr review list` and the exit summary count; taking the
    /// mark off one of those commits takes it off the total. Local reviews
    /// only: a PR's whole-review mark is never built from its commits' marks
    /// (`load_single_commit_diffs`), so a commit's unmark must not drop it.
    fn sync_whole_review_mark(&mut self, path: &Path, reviewed: bool) {
        if matches!(self.diff_source, DiffSource::PullRequest(_)) {
            return;
        }
        let Some((start, end)) = self.commit_selection_range else {
            return;
        };
        if !Self::is_strict_commit_selection(self.commit_selection_range, self.review_commits.len())
        {
            // The whole review's own diff: once every commit is marked,
            // unmarking it unmarks each of them too, or
            // `promote_whole_review_marks` would mark it again. Short of that,
            // their marks stay, so marking and unmarking it keeps `◩`.
            if !reviewed && self.review_commits.len() >= 2 && self.has_commit_marks() {
                self.load_single_commit_diffs();
                if self.is_reviewed_in_each_row(path, start, end) {
                    self.unmark_each_row(path, start, end);
                }
            }
            return;
        }
        // Unmarking needs the rows too: a later rename names the whole
        // review's file.
        self.load_single_commit_diffs();
        if start != end && !reviewed {
            self.unmark_each_row(path, start, end);
        }
        let whole_path = self.newest_name_of(path, start);
        let reviewed_in_each_row =
            reviewed && self.is_reviewed_in_each_row(&whole_path, 0, self.review_commits.len() - 1);
        let Some(review) = self.session.get_file_mut(&whole_path) else {
            return;
        };
        let Some(whole) = review.content_hash else {
            return;
        };
        if !reviewed || reviewed_in_each_row {
            review.set_diff_reviewed(whole, reviewed);
        }
    }

    /// A file whose every commit has its own diff marked is reviewed in total
    /// even with no mark of the whole: a session saved before marks added up
    /// (#1028) opens that way, and `tuicr review list` reads the saved mark.
    pub(in crate::app) fn promote_whole_review_marks(&mut self) {
        if matches!(self.diff_source, DiffSource::PullRequest(_)) || self.review_commits.len() < 2 {
            return;
        }
        let last = self.review_commits.len() - 1;
        let promoted: Vec<(PathBuf, u64)> = self
            .session
            .files
            .iter()
            .filter_map(|(path, review)| {
                let whole = review.content_hash?;
                (!review.is_diff_reviewed(whole) && self.is_reviewed_in_each_row(path, 0, last))
                    .then(|| (path.clone(), whole))
            })
            .collect();
        if promoted.is_empty() {
            return;
        }
        for (path, whole) in promoted {
            if let Some(review) = self.session.get_file_mut(&path) {
                review.set_diff_reviewed(whole, true);
            }
        }
        self.dirty = true;
        self.autosave_marks();
    }

    /// Unmarking a diff of several commits unmarks each of them, so it does
    /// not read back as reviewed from them (`refresh_selection_reviewed`).
    /// Marking one marks that diff only: it can hide a change one commit made
    /// and a later one reverted, which their own diffs show.
    fn unmark_each_row(&mut self, path: &Path, start: usize, end: usize) {
        let row_marks: Vec<(PathBuf, u64)> = self
            .row_diffs_of(path, start, end)
            .into_iter()
            .flatten()
            .map(|row_diff| (row_diff.display_path().clone(), row_diff.content_hash))
            .collect();
        for (row_path, content_hash) in row_marks {
            if let Some(review) = self.session.get_file_mut(&row_path) {
                review.set_diff_reviewed(content_hash, false);
            }
        }
    }

    /// A diff of several commits also shows reviewed, without a mark of its
    /// own, once each of its commits' own diffs is marked. Worked out for the
    /// files on screen by `rebuild_annotations`, which every change to them or
    /// to the marks (`r`, `:clear`, a merged session, a reload) goes through,
    /// and kept out of the session: it holds for this selection only. The
    /// whole review's diff keeps its own mark (`sync_whole_review_mark`).
    pub(in crate::app) fn refresh_selection_reviewed(&mut self) {
        self.selection_reviewed.clear();
        let Some((start, end)) = self.commit_selection_range else {
            return;
        };
        if start == end
            || matches!(self.diff_source, DiffSource::PullRequest(_))
            || !Self::is_strict_commit_selection(
                self.commit_selection_range,
                self.review_commits.len(),
            )
            || !self.has_commit_marks()
        {
            return;
        }
        let rows = self.row_indexes(start, end);
        let derived: Vec<(PathBuf, u64)> = self
            .diff_files
            .iter()
            .filter(|file| {
                if self.session.is_diff_reviewed(file) {
                    return false;
                }
                let diffs = Self::row_diffs_in(&rows, file.display_path());
                !diffs.is_empty()
                    && diffs
                        .into_iter()
                        .all(|row| row.is_some_and(|row| self.session.is_diff_reviewed(row)))
            })
            .map(|file| (file.display_path().clone(), file.content_hash))
            .collect();
        self.selection_reviewed.extend(derived);
    }

    /// Whether the diff on screen shows reviewed: marked itself, or a diff of
    /// several commits each reviewed (`refresh_selection_reviewed`). Display,
    /// filtering, counting and `S` go through this.
    pub fn is_diff_reviewed(&self, file: &DiffFile) -> bool {
        self.session.is_diff_reviewed(file)
            || self.selection_reviewed.get(file.display_path()) == Some(&file.content_hash)
    }

    pub fn toggle_reviewed_for_file_idx(&mut self, file_idx: usize, adjust_cursor: bool) {
        self.toggle_file_mark(file_idx, adjust_cursor);
        self.autosave_marks();
    }

    fn toggle_file_mark(&mut self, file_idx: usize, adjust_cursor: bool) {
        let Some((path, content_hash)) = self
            .diff_files
            .get(file_idx)
            .map(|file| (file.display_path().clone(), file.content_hash))
        else {
            return;
        };

        self.revealed_reviewed_file = None;
        // Marking a file reviewed (or unreviewed) restates how it should look,
        // so a `Space` override from before must not keep it open or shut.
        self.collapse_override.remove(&path);
        let reviewed = !self
            .diff_files
            .get(file_idx)
            .is_some_and(|file| self.is_diff_reviewed(file));
        if let Some(review) = self.session.get_file_mut(&path) {
            review.set_diff_reviewed(content_hash, reviewed);
            self.dirty = true;
            self.sync_whole_review_mark(&path, reviewed);

            // Update current_file_idx before rebuilding annotations:
            // single-file view filters annotations against it.
            if adjust_cursor {
                self.diff_state.current_file_idx = file_idx;
            }
            self.rebuild_annotations();

            // With reviewed files hidden, the row just marked is gone: there is
            // no header line left to park on, and the tree selection would be
            // pointing at whatever shifted up into its place. Move to the next
            // file still in the queue instead. Runs regardless of
            // `adjust_cursor`, because the tree selection has to move either
            // way once the row it names disappears.
            if !self.file_idx_passes_filter(file_idx) {
                self.advance_past_hidden_file(file_idx);
                return;
            }

            if reviewed
                && self.advance_on_reviewed
                && let Some(next) = self.next_unreviewed_file(file_idx)
            {
                self.jump_to_file(next);
                return;
            }

            if adjust_cursor {
                let header_line = self.calculate_file_scroll_offset(file_idx);
                self.diff_state.cursor_line = header_line;
                self.ensure_cursor_visible();
            }
        }
    }

    /// Land somewhere sensible after marking `file_idx` reviewed hid it: the
    /// next file still visible after it, wrapping to the first, or the overview
    /// when the queue is empty.
    fn advance_past_hidden_file(&mut self, file_idx: usize) {
        match self.next_unreviewed_file(file_idx) {
            Some(idx) => self.jump_to_file(idx),
            None => {
                // Nothing left to review. Park at the overview so the diff
                // pane shows its empty state rather than a stale offset, and
                // name the command that brings the rows back.
                self.diff_state.current_file_idx = 0;
                self.diff_state.cursor_line = 0;
                self.diff_state.scroll_offset = 0;
                self.file_list_state.select(0);
                self.set_message("All files reviewed \u{00b7} :set reviewed shows them again");
            }
        }
    }

    /// The next file after `file_idx` that is on screen and not reviewed,
    /// wrapping to the first such file.
    fn next_unreviewed_file(&self, file_idx: usize) -> Option<usize> {
        let pending: Vec<usize> = self
            .filtered_file_indices()
            .into_iter()
            .filter(|&idx| !self.is_diff_reviewed(&self.diff_files[idx]))
            .collect();
        pending
            .iter()
            .find(|&&idx| idx > file_idx)
            .or_else(|| pending.first())
            .copied()
    }

    /// The first unreviewed hunk on screen after `(file_idx, hunk_idx)`.
    ///
    /// Walks `diff_files` rather than `line_annotations`: single-file view
    /// only annotates the current file, so the next file's hunks are not there.
    fn next_unreviewed_hunk(&self, file_idx: usize, hunk_idx: usize) -> Option<(usize, usize)> {
        self.filtered_file_indices()
            .into_iter()
            .filter(|&idx| idx >= file_idx && !self.should_collapse_file(idx))
            .flat_map(|idx| (0..self.diff_files[idx].hunks.len()).map(move |hunk| (idx, hunk)))
            .find(|&(idx, hunk)| {
                (idx, hunk) > (file_idx, hunk_idx) && !self.is_hunk_reviewed(idx, hunk)
            })
    }

    fn hunk_at_cursor(&self) -> Option<(usize, usize)> {
        match self.line_annotations.get(self.diff_state.cursor_line)? {
            AnnotatedLine::HunkHeader { file_idx, hunk_idx }
            | AnnotatedLine::DiffLine {
                file_idx, hunk_idx, ..
            }
            | AnnotatedLine::SideBySideLine {
                file_idx, hunk_idx, ..
            } => Some((*file_idx, *hunk_idx)),
            _ => None,
        }
    }

    fn hunk_review_target(&self, file_idx: usize, hunk_idx: usize) -> Option<(PathBuf, String)> {
        let file = self.diff_files.get(file_idx)?;
        let key = self.hunk_keys.keys(file).get(hunk_idx)?.clone();
        Some((file.display_path().clone(), key))
    }

    pub(in crate::app) fn hunk_header_line(
        &self,
        file_idx: usize,
        hunk_idx: usize,
    ) -> Option<usize> {
        self.line_annotations.iter().position(|line| {
            matches!(
                line,
                AnnotatedLine::HunkHeader {
                    file_idx: candidate_file_idx,
                    hunk_idx: candidate_hunk_idx
                } if *candidate_file_idx == file_idx && *candidate_hunk_idx == hunk_idx
            )
        })
    }

    /// Some of the selected commits that change `file` have their own diff of
    /// it marked, but the diff shown is not reviewed: the reviewer has seen
    /// part of it.
    pub fn is_diff_partly_reviewed(&self, file: &DiffFile) -> bool {
        let Some((start, end)) = self.commit_selection_range else {
            return false;
        };
        if start == end || self.is_diff_reviewed(file) {
            return false;
        }
        self.row_diffs_of(file.display_path(), start, end)
            .into_iter()
            .flatten()
            .any(|commit_file| self.session.is_diff_reviewed(commit_file))
    }

    pub fn is_hunk_reviewed(&self, file_idx: usize, hunk_idx: usize) -> bool {
        // Skip key computation (which hashes every hunk in the file the first
        // time) when this file has no reviewed hunks — the common case for users not using `R`.
        let Some(file) = self.diff_files.get(file_idx) else {
            return false;
        };
        match self.session.files.get(file.display_path()) {
            Some(review) if !review.reviewed_hunks.is_empty() => {}
            _ => return false,
        }

        let Some((path, key)) = self.hunk_review_target(file_idx, hunk_idx) else {
            return false;
        };
        self.session.is_hunk_reviewed(&path, &key)
    }

    /// Whether a file should currently hide its body, leaving only its header
    /// row.
    ///
    /// Checked in override order. `Space` sets an explicit per-file entry in
    /// `collapse_override` that always wins, because it is what lets a
    /// reviewed or generated file be peeked at (or re-hidden) without
    /// touching either status. Failing that, reviewed files collapse so a
    /// long review stream shrinks as it is worked through. Failing that,
    /// files `.gitattributes` marks as code-generated collapse when collapse
    /// is on. A summary jump reveals its target file ahead of all of these,
    /// without changing any persisted marker.
    ///
    /// The checks are ordered so a session with no overrides and no generated
    /// files costs what it did before: `collapse_override` is empty unless the
    /// user has pressed `Space`, and `collapse_generated` is a bare bool.
    pub fn should_collapse_file(&self, file_idx: usize) -> bool {
        if self.is_single_file_view {
            return false;
        }

        let Some(file) = self.diff_files.get(file_idx) else {
            return false;
        };
        let path = file.display_path();
        // A summary jump has to land on a drawn row, so its target beats
        // every other reason to collapse, including a `Space` override.
        if self.revealed_reviewed_file.as_ref() == Some(path) {
            return false;
        }
        if let Some(entry) = self.collapse_override.get(path)
            && entry.content_hash == file.content_hash
        {
            return entry.collapsed;
        }
        self.is_diff_reviewed(file)
            || (self.collapse_generated && self.generated_files.contains(path))
    }

    /// Toggle whether the file under the cursor shows its diff body,
    /// independent of its reviewed or generated status — those only decide
    /// the default before `Space` is pressed.
    ///
    /// Keyed by path rather than index so the override survives the reloads
    /// and commit-selection changes that replace `diff_files` wholesale.
    pub fn toggle_file_collapse(&mut self) -> bool {
        // Single-file view never collapses, so an override would report a
        // change that never reaches the screen.
        if self.is_single_file_view {
            return false;
        }
        // Above the first file (PR description, review or issue comments)
        // `current_file_idx` still reads 0, but no file is under the cursor.
        if self.is_cursor_in_overview() {
            return false;
        }
        let file_idx = self.diff_state.current_file_idx;
        let Some((path, content_hash)) = self
            .diff_files
            .get(file_idx)
            .map(|file| (file.display_path().clone(), file.content_hash))
        else {
            return false;
        };
        let currently_collapsed = self.should_collapse_file(file_idx);
        // An explicit `Space` replaces a summary or comment reveal, which
        // would otherwise outrank the override and swallow the keypress.
        if self.revealed_reviewed_file.as_ref() == Some(&path) {
            self.revealed_reviewed_file = None;
        }
        self.collapse_override.insert(
            path,
            CollapseOverride {
                collapsed: !currently_collapsed,
                content_hash,
            },
        );
        self.rebuild_annotations();
        self.diff_state.cursor_line = self.calculate_file_scroll_offset(file_idx);
        self.ensure_cursor_visible();
        self.set_message(if currently_collapsed {
            "File expanded"
        } else {
            "File collapsed"
        });
        true
    }

    /// Local comments plus visible remote threads on a file whose body is
    /// collapsed, for the count on its header. Zero for an expanded file,
    /// whose comments render inline.
    pub fn collapsed_file_comment_count(&self, file_idx: usize) -> usize {
        if !self.should_collapse_file(file_idx) {
            return 0;
        }
        let Some(file) = self.diff_files.get(file_idx) else {
            return 0;
        };
        let path = file.display_path();
        let mut count = 0;
        if let Some(review) = self.session.files.get(path)
            && (!review.file_comments.is_empty() || !review.line_comments.is_empty())
        {
            let commit_set = self.selected_commit_set();
            count += review
                .file_comments
                .iter()
                .chain(review.line_comments.values().flatten())
                .filter(|comment| Self::comment_visible_with(comment, commit_set.as_ref()))
                .count();
        }
        let visibility = self.session.remote_comments_visibility;
        if !self.forge_review_threads.is_empty()
            && !matches!(
                visibility,
                crate::forge::remote_comments::PrCommentsVisibility::Hide
            )
        {
            let path = path.to_string_lossy();
            count += self
                .forge_review_threads
                .iter()
                .filter(|thread| thread.path == *path)
                .filter(|thread| visibility.render_decision(thread).is_some())
                .count();
        }
        count
    }

    /// Show the body of a collapsed file without touching its reviewed mark
    /// or `Space` override, so a jump or a new comment lands on drawn rows.
    /// Returns whether anything changed; the caller rebuilds annotations.
    pub(in crate::app) fn reveal_file_if_collapsed(&mut self, file_idx: usize) -> bool {
        if !self.should_collapse_file(file_idx) {
            return false;
        }
        self.reveal_reviewed_file(file_idx);
        true
    }

    pub(in crate::app) fn reveal_reviewed_file(&mut self, file_idx: usize) {
        self.revealed_reviewed_file = self
            .diff_files
            .get(file_idx)
            .map(|file| file.display_path().clone());
    }

    /// Whether a reviewed hunk should currently hide its body. Summary jumps
    /// may temporarily reveal one reviewed hunk without changing the persisted
    /// reviewed marker used by [`Self::is_hunk_reviewed`].
    pub fn should_collapse_hunk(&self, file_idx: usize, hunk_idx: usize) -> bool {
        if !self.is_hunk_reviewed(file_idx, hunk_idx) {
            return false;
        }

        self.hunk_review_target(file_idx, hunk_idx)
            .is_none_or(|target| self.revealed_reviewed_hunk.as_ref() != Some(&target))
    }

    pub(in crate::app) fn reveal_reviewed_hunk(&mut self, file_idx: usize, hunk_idx: usize) {
        self.revealed_reviewed_hunk = self.hunk_review_target(file_idx, hunk_idx);
    }

    /// Which stubs the gap shows, or `None` when it is not drawn.
    ///
    /// The gap sits between hunk `hunk_idx - 1` (above) and hunk `hunk_idx`
    /// (below); the end-of-file gap has no hunk below, the top-of-file gap
    /// none above. A collapsed hunk hides only its own expander, so the open
    /// neighbour keeps its way into the hidden lines. The gap disappears once
    /// no open hunk touches it.
    ///
    /// Does not check whether the file itself is collapsed.
    pub(crate) fn gap_stubs(&self, &GapId { file_idx, hunk_idx }: &GapId) -> Option<GapStubs> {
        let hunk_count = self.diff_files.get(file_idx)?.hunks.len();
        let is_open = |idx: usize| !self.should_collapse_hunk(file_idx, idx);
        let above_open = hunk_idx.checked_sub(1).map(is_open);
        let below_open = (hunk_idx < hunk_count).then(|| is_open(hunk_idx));
        match (above_open, below_open) {
            (Some(true), Some(true)) => Some(GapStubs::Between),
            (Some(true), _) => Some(GapStubs::Down),
            (_, Some(true)) => Some(GapStubs::Up),
            _ => None,
        }
    }

    fn all_hunks_reviewed(&self, file_idx: usize) -> bool {
        let Some(file) = self.diff_files.get(file_idx) else {
            return false;
        };
        let Some(review) = self.session.files.get(file.display_path()) else {
            return false;
        };
        !file.hunks.is_empty()
            && self
                .hunk_keys
                .keys(file)
                .iter()
                .all(|key| review.reviewed_hunks.contains(key))
    }

    pub fn toggle_hunk_reviewed(&mut self) {
        let Some((file_idx, hunk_idx)) = self.hunk_at_cursor() else {
            self.set_warning("Move cursor to a hunk to toggle reviewed");
            return;
        };
        self.revealed_reviewed_hunk = None;

        let Some((path, key)) = self.hunk_review_target(file_idx, hunk_idx) else {
            self.set_warning("Move cursor to a hunk to toggle reviewed");
            return;
        };

        let Some(review) = self.session.get_file_mut(&path) else {
            return;
        };

        let reviewed = review.toggle_hunk_reviewed(key);
        self.dirty = true;

        let mut completed_file = false;
        if reviewed
            && self.complete_file_on_hunks
            && self.all_hunks_reviewed(file_idx)
            && !self.is_diff_reviewed(&self.diff_files[file_idx])
        {
            let content_hash = self.diff_files[file_idx].content_hash;
            self.revealed_reviewed_file = None;
            self.collapse_override.remove(&path);
            if let Some(review) = self.session.get_file_mut(&path) {
                review.toggle_diff_reviewed(content_hash);
            }
            completed_file = true;
        }

        self.rebuild_annotations();

        let next_hunk = if reviewed && self.advance_on_reviewed {
            self.next_unreviewed_hunk(file_idx, hunk_idx)
        } else {
            None
        };

        // Completing the file can hide it, leaving no row to stay on when
        // there is no next hunk to move to.
        if next_hunk.is_none() && completed_file && !self.file_idx_passes_filter(file_idx) {
            self.advance_past_hidden_file(file_idx);
            self.autosave_marks();
            return;
        }

        let (file_idx, hunk_idx) = next_hunk.unwrap_or((file_idx, hunk_idx));
        let switched_file = file_idx != self.diff_state.current_file_idx;
        self.diff_state.current_file_idx = file_idx;
        if switched_file && self.is_single_file_view {
            // Single-file view only annotates the current file.
            self.rebuild_annotations();
        }
        if switched_file {
            let file_path = self.diff_files[file_idx].display_path().clone();
            let mut current = file_path.parent();
            while let Some(parent) = current {
                if parent != std::path::Path::new("") {
                    self.expanded_dirs
                        .insert(parent.to_string_lossy().to_string());
                }
                current = parent.parent();
            }
        }
        self.ensure_valid_tree_selection();
        if let Some(header_line) = self.hunk_header_line(file_idx, hunk_idx) {
            self.diff_state.cursor_line = header_line;
        } else if completed_file {
            self.diff_state.cursor_line = self.calculate_file_scroll_offset(file_idx);
        }
        self.ensure_cursor_visible();

        if completed_file {
            self.set_message("File marked reviewed (all hunks reviewed)");
        } else if reviewed {
            self.set_message("Hunk marked reviewed");
        } else {
            self.set_message("Hunk marked unreviewed");
        }
        self.autosave_marks();
    }

    /// Files in the review population: everything surviving the `i`/`e`
    /// patterns, whether or not it is currently reviewed.
    ///
    /// Deliberately *not* scoped by the reviewed-files toggle. This is the
    /// denominator of the tree title's `reviewed/total` fraction, which has to
    /// keep reporting progress while reviewed rows are hidden.
    pub fn file_count(&self) -> usize {
        if !self.file_filter_active() {
            return self.diff_files.len();
        }
        self.diff_files
            .iter()
            .filter(|file| self.file_matches_patterns(file))
            .count()
    }

    /// Total files in the diff, ignoring filters. Used to report how much a
    /// filter is hiding.
    pub fn unfiltered_file_count(&self) -> usize {
        self.diff_files.len()
    }

    /// Reviewed files within the population `file_count()` reports, so the two
    /// always form a coherent fraction.
    pub fn reviewed_count(&self) -> usize {
        // Counting the whole session would include files outside `diff_files`
        // (e.g. a narrowed commit selection), so count only reviewed files
        // that survive the patterns. Hiding them does not remove them from
        // the count.
        self.diff_files
            .iter()
            .filter(|file| self.file_matches_patterns(file) && self.is_diff_reviewed(file))
            .count()
    }

    /// Returns `(total_files, total_additions, total_deletions)` across the
    /// files currently shown (filters applied).
    pub fn diff_stat(&self) -> (usize, usize, usize) {
        let mut additions = 0;
        let mut deletions = 0;
        let mut files = 0;
        for file in &self.diff_files {
            if !self.file_passes_filter(file) {
                continue;
            }
            files += 1;
            let (a, d) = file.stat();
            additions += a;
            deletions += d;
        }
        (files, additions, deletions)
    }

    /// Returns true when the cursor is in the review comments area above all files.
    ///
    /// Minimal mode opens on the first file via [`Self::apply_minimal_ui_start`],
    /// so this is false at startup even when review-level rows still sit above it.
    pub fn is_cursor_in_overview(&self) -> bool {
        self.diff_state.cursor_line < self.review_comments_render_height()
    }

    /// Drop the diff panel's outer border and title.
    ///
    /// A sole diff pane already does this. Minimal mode does it even when the
    /// file list or commit selector is open, so those panes keep their own chrome.
    pub(crate) fn hide_diff_frame(&self) -> bool {
        self.minimal_ui || self.is_diff_sole_pane()
    }

    /// Whether the bottom status row should draw its contents.
    ///
    /// The row itself is always reserved, so the diff never shifts when a
    /// message comes or goes. Minimal mode leaves it blank while review
    /// input is idle. Commands, search, comment entry, confirmation, help,
    /// and every other non-review mode still draw it, as do in-flight forge
    /// work, a dirty session, and transient messages.
    pub(crate) fn shows_status_bar(&self) -> bool {
        if !self.minimal_ui {
            return true;
        }
        if self.message.is_some()
            || self.dirty
            || self.pending_count.is_some()
            || self.forge_review_threads_loading
            || self.pr_submit_state.is_some()
            || self.pr_reload_state.is_some()
            || self.pr_range_reload_state.is_some()
            || self.file_tree_prompt_editing()
        {
            return true;
        }
        !matches!(self.input_mode, InputMode::Normal)
    }

    /// Open on the first file instead of the overview landing.
    ///
    /// Review-level and inline comment rows stay in the document. The cursor
    /// and scroll begin at the first file so an empty landing is not what
    /// the review opens on.
    ///
    /// Before a render has measured the diff viewport, row heights such as a
    /// wrapped PR description are not yet known, so the landing is deferred
    /// to [`Self::apply_pending_minimal_ui_start`].
    pub fn apply_minimal_ui_start(&mut self) {
        self.pending_minimal_ui_start = false;
        if !self.minimal_ui || self.diff_files.is_empty() {
            return;
        }
        if self.diff_state.viewport_width == 0 {
            self.pending_minimal_ui_start = true;
            return;
        }
        let Some(file_idx) = self
            .diff_files
            .iter()
            .position(|file| self.file_passes_filter(file))
        else {
            return;
        };
        if self.diff_state.current_file_idx != file_idx {
            self.diff_state.current_file_idx = file_idx;
            if self.is_single_file_view && self.navigation_index.valid {
                self.rebuild_annotations();
            }
        }
        let start = self.calculate_file_scroll_offset(file_idx);
        self.diff_state.cursor_line = start;
        self.diff_state.scroll_offset = start;
    }

    /// Land a deferred minimal-mode start once a render has measured the
    /// diff viewport. Returns true when it moved the cursor.
    pub fn apply_pending_minimal_ui_start(&mut self) -> bool {
        if !self.pending_minimal_ui_start || self.diff_state.viewport_width == 0 {
            return false;
        }
        self.apply_minimal_ui_start();
        true
    }

    /// Switch minimal mode mid-review (`:set minimal` / `:set nominimal` /
    /// `:set minimal!`). Only the chrome changes; the cursor stays put.
    pub fn set_minimal_ui(&mut self, enabled: bool) {
        self.minimal_ui = enabled;
        if !enabled {
            self.pending_minimal_ui_start = false;
        }
    }

    pub fn toggle_minimal_ui(&mut self) {
        self.set_minimal_ui(!self.minimal_ui);
    }
}
