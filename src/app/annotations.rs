use std::borrow::Cow;

use super::*;

use crate::forge::traits::{ForgeFileLinesRequest, PrSessionKey};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};

#[derive(Default)]
pub(super) struct LineCounts {
    root: PathBuf,
    pr: Option<PrSessionKey>,
    // None is the live working copy. The inner Option records failed reads.
    revisions: HashMap<Option<String>, HashMap<PathBuf, Option<u32>>>,
    pending: Option<PrLineCountBatch>,
    worker: Option<PrLineCountWorker>,
}

struct PrLineCountBatch {
    revision: String,
    paths: Vec<PathBuf>,
    rx: Receiver<Vec<Option<u32>>>,
}

impl App {
    pub(super) fn invalidate_local_line_counts(&mut self) {
        self.line_counts.revisions.clear();
        self.file_line_count_cache.clear();
    }

    pub(super) fn invalidate_worktree_line_counts(&mut self) {
        self.line_counts.revisions.remove(&None);
        self.file_line_count_cache.clear();
    }

    pub(super) fn clear_failed_pr_line_counts(&mut self) {
        for counts in self.line_counts.revisions.values_mut() {
            counts.retain(|_, count| count.is_some());
        }
    }

    /// Fill the current view's index lookup from the revision/path cache.
    /// PR misses are handed to a worker in bounded batches. Only one batch
    /// for the current PR can be in flight, and each new batch uses the diff
    /// now on screen so a commit switch can move ahead of old pending work.
    pub(super) fn populate_file_line_count_cache(&mut self) {
        let pr = match &self.diff_source {
            DiffSource::PullRequest(pr) => Some(pr.as_ref()),
            _ => None,
        };
        let same_pr = match (self.line_counts.pr.as_ref(), pr) {
            (Some(old), Some(pr)) => {
                crate::slug::same_pr_identity(old, &pr.key) && old.head_sha == pr.key.head_sha
            }
            (None, None) => true,
            _ => false,
        };
        if self.line_counts.root != self.vcs_info.root_path || !same_pr {
            self.line_counts = LineCounts {
                root: self.vcs_info.root_path.clone(),
                pr: pr.map(|pr| pr.key.clone()),
                ..LineCounts::default()
            };
            self.file_line_count_cache.clear();
        }
        if !self.eof_gap_enabled() {
            return;
        }

        let pr_range =
            pr.map(|pr| Self::pr_context_revisions(pr, self.applied_pr_context.as_ref()));
        let revision = pr_range
            .map(|(_, head)| head)
            .or_else(|| self.ref_commit())
            .map(str::to_owned);
        let batch_size = self
            .forge_backend
            .as_ref()
            .map_or(0, |b| b.line_count_batch_size());
        let mut requests = Vec::new();
        for (idx, file) in self.diff_files.iter().enumerate() {
            // An added file's patch starts at line one and contains the entire
            // file, so it cannot have an EOF gap.
            if file.is_commit_message
                || file.hunks.is_empty()
                || matches!(file.status, FileStatus::Added | FileStatus::Deleted)
                || self.file_line_count_cache.contains_key(&idx)
                || !self.file_passes_filter(file)
            {
                continue;
            }
            let path = file.display_path();
            if let Some(count) = self
                .line_counts
                .revisions
                .get(&revision)
                .and_then(|counts| counts.get(path))
            {
                if let Some(count) = count {
                    self.file_line_count_cache.insert(idx, *count);
                }
                continue;
            }
            if let (Some(pr), Some((base, head))) = (pr, pr_range) {
                if self.line_counts.pending.is_none()
                    && requests.len() < batch_size
                    && let Some(request) = ForgeFileLinesRequest::for_file(
                        pr.key.repository.clone(),
                        base.to_owned(),
                        head.to_owned(),
                        file.status,
                        file.old_path.as_ref(),
                        file.new_path.as_ref(),
                        (0, 0),
                    )
                {
                    requests.push(request);
                }
            } else {
                let count = self
                    .vcs
                    .file_line_count(path, file.status, revision.as_deref())
                    .ok();
                self.line_counts
                    .revisions
                    .entry(revision.clone())
                    .or_default()
                    .insert(path.clone(), count);
                if let Some(count) = count {
                    self.file_line_count_cache.insert(idx, count);
                }
            }
        }
        if !requests.is_empty() {
            let worker = self.line_counts.worker.get_or_insert_with(|| {
                let repository = requests[0].repository.clone();
                let checkout = self
                    .forge_backend
                    .as_ref()
                    .and_then(|b| b.local_checkout_path());
                let options = self.forge_backend_options;
                PrLineCountWorker::spawn(move || {
                    let backend =
                        crate::forge::create_forge_backend(&repository, checkout, options);
                    move |requests| backend.file_line_counts(requests)
                })
            });
            self.line_counts.pending =
                Some(worker.request(revision.expect("PR line-count revision"), requests));
        }
    }

    /// Apply a completed PR batch on the main thread. EOF rows can shift the
    /// cursor and viewport even if the user's file did not change.
    pub fn poll_pr_line_counts(&mut self) -> bool {
        // Visual selections hold annotation indices. Leave the diff stable
        // until the user finishes the selection.
        if self.visual_selection.is_some() {
            return false;
        }
        let Some(batch) = self.line_counts.pending.as_ref() else {
            return false;
        };
        let results = match batch.rx.try_recv() {
            Ok(results) => results,
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Disconnected) => Vec::new(),
        };
        let batch = self
            .line_counts
            .pending
            .take()
            .expect("pending line counts");
        let counts = self
            .line_counts
            .revisions
            .entry(Some(batch.revision))
            .or_default();
        let mut results = results.into_iter();
        for path in batch.paths {
            counts.insert(path, results.next().flatten());
        }

        let before = self.file_line_count_cache.len();
        self.populate_file_line_count_cache();
        if before == self.file_line_count_cache.len() {
            return false;
        }
        let previous = std::mem::take(&mut self.line_annotations);
        let cursor = self.diff_state.cursor_line;
        let scroll = self.diff_state.scroll_offset;
        self.rebuild_annotations();
        // Match existing rows in order, including duplicate spacing and comment
        // rows. An expander between the viewport top and the cursor can move
        // the cursor without moving the top.
        let mut current = self.line_annotations.iter().enumerate();
        let mut target = cursor;
        for (old_idx, row) in previous.iter().enumerate().take(cursor.max(scroll) + 1) {
            let Some((idx, _)) = current.find(|(_, candidate)| *candidate == row) else {
                break;
            };
            if old_idx == scroll {
                self.diff_state.scroll_offset = idx;
            }
            if old_idx <= cursor {
                target = idx;
            }
        }
        if target != cursor {
            self.move_cursor_to_annotation(target);
        }
        true
    }

    /// Rebuild logical line annotations and their navigation indexes after changes
    /// to files, gaps, collapse state, filters, comments, the diff mode, or viewport
    /// width. Line wrapping maps these logical rows onto screen rows at render time.
    pub fn rebuild_annotations(&mut self) {
        self.populate_file_line_count_cache();
        // Which files are code-generated has to be known before the walk
        // below decides whose body to emit. Detection is hooked here rather
        // than at each of the fifteen `self.diff_files = ...` assignments
        // because every one of them rebuilds annotations afterwards, and a
        // missed call site would desynchronize the annotations from the
        // render. Repeat calls over an unchanged file set do no work.
        self.detect_generated_files();
        // The same goes for a diff of several commits reviewed from its
        // commits' own marks.
        self.refresh_selection_reviewed();

        self.line_annotations.clear();
        self.navigation_index.file_start_offsets.clear();
        self.navigation_index.hunk_rows.clear();
        self.cursor_tree_selection = None;
        self.colored_hunks.clear();

        // Pre-index remote threads by (path, line, side) for quick lookup
        // during the file/hunk walk. Threads whose visibility is
        // suppressed don't appear in this map at all, so no annotations
        // are emitted for them.
        let remote_index = self.build_remote_thread_index();
        // Commit-selection filter: comments scoped to a commit outside the
        // current inline selection are hidden. `None` => no selector, show all.
        let commit_set = self.selected_commit_set();

        let pr_line_count = crate::ui::pr_info_panel::pr_info_render_height(self);
        for line_idx in 0..pr_line_count {
            self.line_annotations
                .push(AnnotatedLine::PrInfoLine { line_idx });
        }

        // The review-comments header is omitted in single-file view and
        // until the section has content (see the matching guard in
        // `src/ui/diff_unified.rs`), so the annotation list mirrors the
        // render.
        if self.show_review_comments_header() {
            self.line_annotations
                .push(AnnotatedLine::ReviewCommentsHeader);
        }
        for (summary_idx, summary) in self.forge_review_summaries.iter().enumerate() {
            let summary_lines = crate::forge::remote_comments::summary_display_lines(summary);
            for _ in 0..summary_lines {
                self.line_annotations
                    .push(AnnotatedLine::RemoteReviewSummaryLine { summary_idx });
            }
        }
        for (comment_idx, comment) in self.session.review_comments.iter().enumerate() {
            let comment_lines =
                Self::comment_display_lines(comment, self.diff_state.viewport_width);
            for _ in 0..comment_lines {
                self.line_annotations
                    .push(AnnotatedLine::ReviewComment { comment_idx });
            }
        }

        // Emit annotation entries for remote review-level threads (line: None).
        {
            use crate::forge::remote_comments::PrCommentsVisibility;
            let visibility = self.session.remote_comments_visibility;
            if !matches!(visibility, PrCommentsVisibility::Hide) {
                for (thread_idx, thread) in self.forge_review_threads.iter().enumerate() {
                    if thread.line.is_some() {
                        continue;
                    }
                    let Some(_muted) = visibility.render_decision(thread) else {
                        continue;
                    };
                    Self::push_remote_thread_annotations(
                        &mut self.line_annotations,
                        thread_idx,
                        thread,
                    );
                }
            }
        }

        if let Some(info) = &self.pr_info
            && !info.issue_comments.is_empty()
        {
            if !self.is_single_file_view {
                self.line_annotations
                    .push(AnnotatedLine::IssueCommentsHeader);
            }
            for (comment_idx, comment) in info.issue_comments.iter().enumerate() {
                let comment_lines = crate::ui::pr_info_panel::issue_comment_display_lines(
                    comment,
                    self.diff_state.viewport_width,
                );
                for _ in 0..comment_lines {
                    self.line_annotations
                        .push(AnnotatedLine::IssueComment { comment_idx });
                }
            }
        }

        self.navigation_index.overview_rows = self.line_annotations.len();
        for (file_idx, file) in self.diff_files.iter().enumerate() {
            // Single-file view renders only the currently focused file,
            // so the annotation stream must skip every other file or
            // click handling lands on lines that aren't visible.
            if self.is_single_file_view && file_idx != self.diff_state.current_file_idx {
                continue;
            }
            // Hidden by an include/exclude filter: emit no annotations, the
            // same way the renderers emit no lines.
            if !self.file_passes_filter(file) {
                continue;
            }
            self.navigation_index
                .file_start_offsets
                .push((self.line_annotations.len(), file_idx));
            let path = file.display_path();

            // File header (only when shown — same gate as the renderer).
            if !self.is_single_file_view {
                self.line_annotations
                    .push(AnnotatedLine::FileHeader { file_idx });
            }

            // Reviewed and generated files normally collapse to their header in
            // continuous view, and `Space` can collapse or expand any file. A
            // summary jump, `--line`, or a new comment reveals its target file
            // without clearing the persisted marker. Single-file view also
            // shows reviewed file bodies, under a banner that needs a matching
            // annotation row.
            if self.should_collapse_file(file_idx) {
                continue;
            }
            if self.is_diff_reviewed(file) && self.is_single_file_view {
                self.line_annotations
                    .push(AnnotatedLine::ReviewedBanner { file_idx });
            }

            // File comments
            if let Some(review) = self.session.files.get(path) {
                for (comment_idx, comment) in review.file_comments.iter().enumerate() {
                    if !Self::comment_visible_with(comment, commit_set.as_ref()) {
                        continue;
                    }
                    let comment_lines =
                        Self::comment_display_lines(comment, self.diff_state.viewport_width);
                    for _ in 0..comment_lines {
                        self.line_annotations.push(AnnotatedLine::FileComment {
                            file_idx,
                            comment_idx,
                        });
                    }
                }
            }

            // Remote threads anchored on a line that has no row in any hunk
            // (e.g. a Gerrit comment on an unchanged line far from a change)
            // would otherwise never render. Show them under the file header.
            for thread_idx in self.remote_threads_outside_hunks(file) {
                Self::push_remote_thread_annotations(
                    &mut self.line_annotations,
                    thread_idx,
                    &self.forge_review_threads[thread_idx],
                );
            }

            if file.is_binary || file.hunks.is_empty() {
                self.line_annotations
                    .push(AnnotatedLine::BinaryOrEmpty { file_idx });
            } else {
                // Get line comments for this file
                let line_comments = self
                    .session
                    .files
                    .get(path)
                    .map(|r| &r.line_comments)
                    .cloned()
                    .unwrap_or_default();

                for (hunk_idx, hunk) in file.hunks.iter().enumerate() {
                    // Calculate gap before this hunk
                    let prev_hunk = if hunk_idx > 0 {
                        file.hunks.get(hunk_idx - 1)
                    } else {
                        None
                    };
                    let gap = gap_before_hunk(prev_hunk, hunk);

                    let gap_id = GapId { file_idx, hunk_idx };

                    if gap > 0
                        && let Some(stubs) = self.gap_stubs(&gap_id)
                    {
                        Self::push_gap_annotations(
                            &mut self.line_annotations,
                            &self.expanded_top,
                            &self.expanded_bottom,
                            gap_id,
                            gap as usize,
                            stubs,
                        );
                    }

                    // Hunk header
                    self.navigation_index
                        .hunk_rows
                        .push(self.line_annotations.len());
                    self.line_annotations
                        .push(AnnotatedLine::HunkHeader { file_idx, hunk_idx });
                    if self.should_collapse_hunk(file_idx, hunk_idx) {
                        continue;
                    }

                    // Diff lines - handle differently based on view mode
                    match self.diff_view_mode {
                        DiffViewMode::Unified => {
                            Self::build_unified_diff_annotations(
                                &mut self.line_annotations,
                                file_idx,
                                hunk_idx,
                                &hunk.lines,
                                &line_comments,
                                path,
                                &self.forge_review_threads,
                                &remote_index,
                                self.diff_state.viewport_width,
                                commit_set.as_ref(),
                            );
                        }
                        DiffViewMode::SideBySide => {
                            Self::build_side_by_side_annotations(
                                &mut self.line_annotations,
                                file_idx,
                                hunk_idx,
                                &hunk.lines,
                                &line_comments,
                                path,
                                &self.forge_review_threads,
                                &remote_index,
                                self.diff_state.viewport_width,
                                commit_set.as_ref(),
                            );
                        }
                    }
                }

                // End-of-file gap (after all hunks, not for deleted files)
                if file.status != FileStatus::Deleted
                    && let Some(last_hunk) = file.hunks.last()
                    && let Some(&total) = self.file_line_count_cache.get(&file_idx)
                {
                    let gap = eof_gap_after_hunk(last_hunk, total);
                    if gap > 0 {
                        let eof_gap_id = GapId {
                            file_idx,
                            hunk_idx: file.hunks.len(),
                        };
                        if let Some(stubs) = self.gap_stubs(&eof_gap_id) {
                            Self::push_gap_annotations(
                                &mut self.line_annotations,
                                &self.expanded_top,
                                &self.expanded_bottom,
                                eof_gap_id,
                                gap as usize,
                                stubs,
                            );
                        }
                    }
                }
            }

            // Spacing line
            self.line_annotations.push(AnnotatedLine::Spacing);
        }

        self.navigation_index.total_diff_lines = self.line_annotations.len();
        self.navigation_index.valid = true;
        self.refresh_search_matches();
    }

    /// Push a gap's rows: lines expanded down from its top, the `stubs` for
    /// what is still hidden, then lines expanded up from its bottom.
    /// `ExpandedContext::line_idx` counts across both runs.
    fn push_gap_annotations(
        annotations: &mut Vec<AnnotatedLine>,
        expanded_top: &HashMap<GapId, Vec<DiffLine>>,
        expanded_bottom: &HashMap<GapId, Vec<DiffLine>>,
        gap_id: GapId,
        gap: usize,
        stubs: GapStubs,
    ) {
        let top_len = expanded_top.get(&gap_id).map_or(0, Vec::len);
        let bot_len = expanded_bottom.get(&gap_id).map_or(0, Vec::len);
        let remaining = gap.saturating_sub(top_len + bot_len);

        let context = |line_idx| AnnotatedLine::ExpandedContext {
            gap_id: gap_id.clone(),
            line_idx,
        };
        annotations.extend((0..top_len).map(context));
        annotations.extend(stubs.rows(remaining).iter().map(|stub| match *stub {
            GapStub::Expander(direction) => AnnotatedLine::Expander {
                gap_id: gap_id.clone(),
                direction,
            },
            GapStub::HiddenLines => AnnotatedLine::HiddenLines {
                gap_id: gap_id.clone(),
                count: remaining,
            },
        }));
        annotations.extend((top_len..top_len + bot_len).map(context));
    }

    fn push_comments(
        annotations: &mut Vec<AnnotatedLine>,
        file_idx: usize,
        line_no: Option<u32>,
        line_comments: &std::collections::HashMap<u32, Vec<crate::model::Comment>>,
        side: LineSide,
        viewport_width: usize,
        commit_set: Option<&std::collections::HashSet<String>>,
    ) {
        let Some(ln) = line_no else {
            return;
        };

        let Some(comments) = line_comments.get(&ln) else {
            return;
        };

        for (idx, comment) in comments.iter().enumerate() {
            let matches_side =
                comment.side == Some(side) || (side == LineSide::New && comment.side.is_none());

            if !matches_side {
                continue;
            }

            // Hide comments scoped to a commit outside the current selection.
            // Uses the shared predicate so height math and rendering agree.
            if !Self::comment_visible_with(comment, commit_set) {
                continue;
            }

            let comment_lines = Self::comment_display_lines(comment, viewport_width);
            for _ in 0..comment_lines {
                annotations.push(AnnotatedLine::LineComment {
                    file_idx,
                    line: ln,
                    comment_idx: idx,
                    side,
                });
            }
        }
    }

    /// Per-file map of `(line, side)` -> indices into `forge_review_threads`.
    /// Sides use the `RemoteCommentSide` mapping: `Right` -> `LineSide::New`,
    /// `Left` -> `LineSide::Old`.
    pub(crate) fn build_remote_thread_index(&self) -> RemoteThreadIndex {
        use crate::forge::remote_comments::RemoteCommentSide;
        let mut by_file: std::collections::HashMap<
            String,
            std::collections::HashMap<(u32, LineSide), Vec<usize>>,
        > = std::collections::HashMap::new();
        let visibility = self.session.remote_comments_visibility;

        for (thread_idx, thread) in self.forge_review_threads.iter().enumerate() {
            if visibility.render_decision(thread).is_none() {
                continue;
            }
            let Some(line) = thread.line else { continue };
            let side = match thread.side {
                RemoteCommentSide::Right => LineSide::New,
                RemoteCommentSide::Left => LineSide::Old,
            };
            by_file
                .entry(thread.path.clone())
                .or_default()
                .entry((line, side))
                .or_default()
                .push(thread_idx);
        }

        RemoteThreadIndex { by_file }
    }

    /// Indices into `forge_review_threads` of the visible threads anchored at
    /// `(path, line, side)`, in thread order. The renderers build `index` once
    /// per frame, so it cannot go stale and no anchor row scans every thread.
    pub(crate) fn remote_threads_at<'a>(
        &self,
        index: &'a RemoteThreadIndex,
        path: &std::path::Path,
        line: u32,
        side: LineSide,
    ) -> Cow<'a, [usize]> {
        #[cfg(test)]
        if LINEAR_REMOTE_THREAD_SCAN.get() {
            return Cow::Owned(self.scan_remote_threads_at(path, line, side));
        }
        Cow::Borrowed(
            index
                .threads_at(path, line, side)
                .map_or(&[], Vec::as_slice),
        )
    }

    /// Reference implementation for the renderer parity tests.
    #[cfg(test)]
    fn scan_remote_threads_at(
        &self,
        path: &std::path::Path,
        line: u32,
        side: LineSide,
    ) -> Vec<usize> {
        use crate::forge::remote_comments::RemoteCommentSide;
        let visibility = self.session.remote_comments_visibility;
        let path = path.to_string_lossy();
        self.forge_review_threads
            .iter()
            .enumerate()
            .filter(|(_, thread)| visibility.render_decision(thread).is_some())
            .filter(|(_, thread)| thread.path == *path && thread.line == Some(line))
            .filter(|(_, thread)| {
                matches!(
                    (thread.side, side),
                    (RemoteCommentSide::Right, LineSide::New)
                        | (RemoteCommentSide::Left, LineSide::Old)
                )
            })
            .map(|(thread_idx, _)| thread_idx)
            .collect()
    }

    /// Indices into `forge_review_threads` of the visible line-anchored threads
    /// on `file` whose anchor has no row in any hunk under the current view
    /// mode. Forges such as Gerrit accept comments on any line of the file, so
    /// a thread can land on an unchanged line outside every hunk; with no row
    /// to attach to it would never render. These threads render under the
    /// file header instead (their box is labelled with the line), mirroring
    /// how review-level threads render away from any diff row.
    ///
    /// The anchor rules must match the per-row lookups in
    /// `build_unified_diff_annotations` / `build_side_by_side_annotations` and
    /// both renderers, so a thread renders exactly once: both views anchor
    /// old-side threads on every row with an old line number.
    pub(crate) fn remote_threads_outside_hunks(&self, file: &DiffFile) -> Vec<usize> {
        use crate::forge::remote_comments::{PrCommentsVisibility, RemoteCommentSide};
        let visibility = self.session.remote_comments_visibility;
        if matches!(visibility, PrCommentsVisibility::Hide) || self.forge_review_threads.is_empty()
        {
            return Vec::new();
        }
        let path = file.display_path().to_string_lossy();
        let has_row = |line: u32, side: RemoteCommentSide| {
            file.hunks
                .iter()
                .flat_map(|hunk| hunk.lines.iter())
                .any(|diff_line| match side {
                    RemoteCommentSide::Right => diff_line.new_lineno == Some(line),
                    RemoteCommentSide::Left => diff_line.old_lineno == Some(line),
                })
        };
        self.forge_review_threads
            .iter()
            .enumerate()
            .filter(|(_, thread)| thread.path == *path)
            .filter(|(_, thread)| visibility.render_decision(thread).is_some())
            .filter(|(_, thread)| thread.line.is_some_and(|line| !has_row(line, thread.side)))
            .map(|(thread_idx, _)| thread_idx)
            .collect()
    }

    /// Push one annotation for every rendered row in a remote thread, retaining
    /// the comment that owns each header, body, separator, and footer row.
    fn push_remote_thread_annotations(
        annotations: &mut Vec<AnnotatedLine>,
        thread_idx: usize,
        thread: &crate::forge::remote_comments::RemoteReviewThread,
    ) {
        for comment_idx in crate::forge::remote_comments::thread_display_comment_indices(thread) {
            annotations.push(AnnotatedLine::RemoteThreadLine {
                thread_idx,
                comment_idx,
            });
        }
    }

    fn push_remote_threads(
        annotations: &mut Vec<AnnotatedLine>,
        threads: &[crate::forge::remote_comments::RemoteReviewThread],
        index: &RemoteThreadIndex,
        path: &std::path::Path,
        line: u32,
        side: LineSide,
    ) {
        let Some(file_index) = index.by_file.get(path.to_string_lossy().as_ref()) else {
            return;
        };
        let Some(thread_indices) = file_index.get(&(line, side)) else {
            return;
        };
        for thread_idx in thread_indices {
            if let Some(thread) = threads.get(*thread_idx) {
                Self::push_remote_thread_annotations(annotations, *thread_idx, thread);
            }
        }
    }

    /// Build annotations for unified diff mode (one annotation per diff line)
    #[allow(clippy::too_many_arguments)]
    fn build_unified_diff_annotations(
        annotations: &mut Vec<AnnotatedLine>,
        file_idx: usize,
        hunk_idx: usize,
        lines: &[crate::model::DiffLine],
        line_comments: &std::collections::HashMap<u32, Vec<crate::model::Comment>>,
        path: &std::path::Path,
        remote_threads: &[crate::forge::remote_comments::RemoteReviewThread],
        remote_index: &RemoteThreadIndex,
        viewport_width: usize,
        commit_set: Option<&std::collections::HashSet<String>>,
    ) {
        for (line_idx, diff_line) in lines.iter().enumerate() {
            annotations.push(AnnotatedLine::DiffLine {
                file_idx,
                hunk_idx,
                line_idx,
                old_lineno: diff_line.old_lineno,
                new_lineno: diff_line.new_lineno,
            });

            // Line comments on old side (delete lines)
            if let Some(old_ln) = diff_line.old_lineno {
                Self::push_comments(
                    annotations,
                    file_idx,
                    Some(old_ln),
                    line_comments,
                    LineSide::Old,
                    viewport_width,
                    commit_set,
                );
                Self::push_remote_threads(
                    annotations,
                    remote_threads,
                    remote_index,
                    path,
                    old_ln,
                    LineSide::Old,
                );
            }

            // Line comments on new side (added/context lines)
            if let Some(new_ln) = diff_line.new_lineno {
                Self::push_comments(
                    annotations,
                    file_idx,
                    Some(new_ln),
                    line_comments,
                    LineSide::New,
                    viewport_width,
                    commit_set,
                );
                Self::push_remote_threads(
                    annotations,
                    remote_threads,
                    remote_index,
                    path,
                    new_ln,
                    LineSide::New,
                );
            }
        }
    }

    /// Build annotations for side-by-side diff mode, pairing deletions and additions into aligned rows.
    #[allow(clippy::too_many_arguments)]
    fn build_side_by_side_annotations(
        annotations: &mut Vec<AnnotatedLine>,
        file_idx: usize,
        hunk_idx: usize,
        lines: &[crate::model::DiffLine],
        line_comments: &std::collections::HashMap<u32, Vec<crate::model::Comment>>,
        path: &std::path::Path,
        remote_threads: &[crate::forge::remote_comments::RemoteReviewThread],
        remote_index: &RemoteThreadIndex,
        viewport_width: usize,
        commit_set: Option<&std::collections::HashSet<String>>,
    ) {
        let mut i = 0;
        while i < lines.len() {
            let diff_line = &lines[i];

            match diff_line.origin {
                LineOrigin::Context => {
                    annotations.push(AnnotatedLine::SideBySideLine {
                        file_idx,
                        hunk_idx,
                        del_line_idx: Some(i),
                        add_line_idx: Some(i),
                        old_lineno: diff_line.old_lineno,
                        new_lineno: diff_line.new_lineno,
                    });

                    for (line_no, side) in [
                        (diff_line.old_lineno, LineSide::Old),
                        (diff_line.new_lineno, LineSide::New),
                    ] {
                        Self::push_comments(
                            annotations,
                            file_idx,
                            line_no,
                            line_comments,
                            side,
                            viewport_width,
                            commit_set,
                        );
                        if let Some(ln) = line_no {
                            Self::push_remote_threads(
                                annotations,
                                remote_threads,
                                remote_index,
                                path,
                                ln,
                                side,
                            );
                        }
                    }

                    i += 1
                }

                LineOrigin::Deletion => {
                    // Find consecutive deletions
                    let del_start = i;
                    let mut del_end = i + 1;
                    while del_end < lines.len() && lines[del_end].origin == LineOrigin::Deletion {
                        del_end += 1;
                    }

                    // Find consecutive additions following deletions
                    let add_start = del_end;
                    let mut add_end = add_start;
                    while add_end < lines.len() && lines[add_end].origin == LineOrigin::Addition {
                        add_end += 1;
                    }

                    let del_count = del_end - del_start;
                    let add_count = add_end - add_start;
                    let max_lines = del_count.max(add_count);

                    for offset in 0..max_lines {
                        let del_idx = if offset < del_count {
                            Some(del_start + offset)
                        } else {
                            None
                        };
                        let add_idx = if offset < add_count {
                            Some(add_start + offset)
                        } else {
                            None
                        };

                        let old_lineno = del_idx.and_then(|idx| lines[idx].old_lineno);
                        let new_lineno = add_idx.and_then(|idx| lines[idx].new_lineno);

                        annotations.push(AnnotatedLine::SideBySideLine {
                            file_idx,
                            hunk_idx,
                            del_line_idx: del_idx,
                            add_line_idx: add_idx,
                            old_lineno,
                            new_lineno,
                        });

                        Self::push_comments(
                            annotations,
                            file_idx,
                            old_lineno,
                            line_comments,
                            LineSide::Old,
                            viewport_width,
                            commit_set,
                        );
                        if let Some(old_ln) = old_lineno {
                            Self::push_remote_threads(
                                annotations,
                                remote_threads,
                                remote_index,
                                path,
                                old_ln,
                                LineSide::Old,
                            );
                        }
                        Self::push_comments(
                            annotations,
                            file_idx,
                            new_lineno,
                            line_comments,
                            LineSide::New,
                            viewport_width,
                            commit_set,
                        );
                        if let Some(new_ln) = new_lineno {
                            Self::push_remote_threads(
                                annotations,
                                remote_threads,
                                remote_index,
                                path,
                                new_ln,
                                LineSide::New,
                            );
                        }
                    }

                    i = add_end;
                }
                LineOrigin::Addition => {
                    annotations.push(AnnotatedLine::SideBySideLine {
                        file_idx,
                        hunk_idx,
                        del_line_idx: None,
                        add_line_idx: Some(i),
                        old_lineno: None,
                        new_lineno: diff_line.new_lineno,
                    });

                    Self::push_comments(
                        annotations,
                        file_idx,
                        diff_line.new_lineno,
                        line_comments,
                        LineSide::New,
                        viewport_width,
                        commit_set,
                    );
                    if let Some(new_ln) = diff_line.new_lineno {
                        Self::push_remote_threads(
                            annotations,
                            remote_threads,
                            remote_index,
                            path,
                            new_ln,
                            LineSide::New,
                        );
                    }

                    i += 1;
                }
            }
        }
    }
}

struct PrLineCountJob {
    requests: Vec<ForgeFileLinesRequest>,
    reply: Sender<Vec<Option<u32>>>,
}

struct PrLineCountWorker {
    jobs: Sender<PrLineCountJob>,
}

impl PrLineCountWorker {
    fn spawn<Fetch>(make_fetcher: impl FnOnce() -> Fetch + Send + 'static) -> Self
    where
        Fetch: FnMut(Vec<ForgeFileLinesRequest>) -> Vec<Option<u32>>,
    {
        let (jobs, incoming) = mpsc::channel::<PrLineCountJob>();
        std::thread::spawn(move || {
            let mut fetch = make_fetcher();
            while let Ok(job) = incoming.recv() {
                if job.reply.send(fetch(job.requests)).is_err() {
                    break;
                }
            }
        });
        Self { jobs }
    }

    fn request(&self, revision: String, requests: Vec<ForgeFileLinesRequest>) -> PrLineCountBatch {
        let paths = requests
            .iter()
            .map(|request| request.path.clone())
            .collect();
        let (reply, rx) = mpsc::channel();
        let _ = self.jobs.send(PrLineCountJob { requests, reply });
        PrLineCountBatch {
            revision,
            paths,
            rx,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::tests::expand_gap_tests::{
        build_app_with_files, make_file_with_hunks, make_hunk,
    };

    fn pr_source(head: &str) -> PullRequestDiffSource {
        PullRequestDiffSource {
            key: PrSessionKey::new(
                ForgeRepository::github("github.com", "octo", "demo"),
                1,
                head,
            ),
            base_sha: "base".into(),
            title: "line counts".into(),
            url: String::new(),
            head_ref_name: String::new(),
            base_ref_name: String::new(),
            state: "OPEN".into(),
            closed: false,
            merged: false,
        }
    }

    #[test]
    fn pr_line_counts_add_eof_rows_when_worker_finishes() {
        let file = make_file_with_hunks("modified.rs", vec![make_hunk(1, 4)]);
        let path = file.display_path().clone();
        let mut app = build_app_with_files(vec![file], 4);
        let pr = pr_source("head");
        let request = ForgeFileLinesRequest::for_file(
            pr.key.repository.clone(),
            pr.base_sha.clone(),
            pr.key.head_sha.clone(),
            FileStatus::Modified,
            None,
            Some(&path),
            (0, 0),
        )
        .unwrap();
        app.diff_source = DiffSource::PullRequest(Box::new(pr));
        app.rebuild_annotations();

        let (release, gate) = mpsc::channel();
        let worker = PrLineCountWorker::spawn(move || {
            move |requests| {
                gate.recv_timeout(Duration::from_secs(5)).unwrap();
                assert_eq!(requests[0].sha(), "head");
                vec![Some(10)]
            }
        });
        app.line_counts.pending = Some(worker.request("head".into(), vec![request]));
        app.line_counts.worker = Some(worker);
        let eof = GapId {
            file_idx: 0,
            hunk_idx: 1,
        };
        assert!(!app.poll_pr_line_counts());
        assert!(app.file_line_count_cache.is_empty());

        release.send(()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !app.poll_pr_line_counts() {
            assert!(
                Instant::now() < deadline,
                "worker result never reached the diff"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(app.file_line_count_cache.get(&0), Some(&10));
        assert!(app.line_annotations.contains(&AnnotatedLine::Expander {
            gap_id: eof,
            direction: ExpandDirection::Down,
        }));
    }

    #[test]
    fn pr_line_counts_reuse_same_head_and_drop_work_on_head_change() {
        let file = make_file_with_hunks("modified.rs", vec![make_hunk(1, 4)]);
        let path = file.display_path().clone();
        let mut app = build_app_with_files(vec![file], 4);
        app.diff_source = DiffSource::PullRequest(Box::new(pr_source("old-head")));
        app.rebuild_annotations();
        app.line_counts.revisions.insert(
            Some("old-head".into()),
            HashMap::from([(path.clone(), Some(10))]),
        );
        let (tx, rx) = mpsc::channel();
        app.line_counts.pending = Some(PrLineCountBatch {
            revision: "old-head".into(),
            paths: vec![path],
            rx,
        });

        app.clear_expanded_gaps();
        app.sort_files_by_directory(true);
        app.rebuild_annotations();
        assert_eq!(app.file_line_count_cache.get(&0), Some(&10));

        app.diff_source = DiffSource::PullRequest(Box::new(pr_source("new-head")));
        app.rebuild_annotations();
        assert!(tx.send(vec![Some(99)]).is_err());
        assert!(!app.poll_pr_line_counts());
        assert!(app.file_line_count_cache.is_empty());
    }

    #[test]
    fn pr_line_count_above_the_viewport_keeps_scroll_anchored() {
        let above = make_file_with_hunks("a.rs", vec![make_hunk(1, 4)]);
        let path = above.display_path().clone();
        let visible = make_file_with_hunks("b.rs", vec![make_hunk(1, 8)]);
        let mut app = build_app_with_files(vec![above, visible], 8);
        app.diff_source = DiffSource::PullRequest(Box::new(pr_source("head")));
        app.rebuild_annotations();

        let top = app.hunk_header_line(1, 0).unwrap();
        let top_row = app.line_annotations[top].clone();
        let cursor_row = app.line_annotations[top + 2].clone();
        app.diff_state.viewport_height = 6;
        app.diff_state.scroll_offset = top;
        app.diff_state.cursor_line = top + 2;

        let (tx, rx) = mpsc::channel();
        app.line_counts.pending = Some(PrLineCountBatch {
            revision: "head".into(),
            paths: vec![path],
            rx,
        });
        tx.send(vec![Some(10)]).unwrap();
        assert!(app.poll_pr_line_counts());
        assert_eq!(app.line_annotations[app.diff_state.cursor_line], cursor_row);
        assert_eq!(
            app.line_annotations[app.diff_state.scroll_offset], top_row,
            "the top of the viewport must stay on the same row"
        );
    }

    #[test]
    fn same_head_pr_reload_retries_failed_line_counts_and_keeps_successes() {
        let files = vec![
            make_file_with_hunks("known.rs", vec![make_hunk(1, 4)]),
            make_file_with_hunks("missing.rs", vec![make_hunk(1, 4)]),
        ];
        let mut app = build_app_with_files(files.clone(), 4);
        let pr = pr_source("head");
        let details = crate::forge::traits::PullRequestDetails {
            repository: pr.key.repository.clone(),
            number: pr.key.number,
            title: pr.title.clone(),
            url: pr.url.clone(),
            state: pr.state.clone(),
            is_draft: false,
            author: None,
            head_ref_name: pr.head_ref_name.clone(),
            base_ref_name: pr.base_ref_name.clone(),
            head_sha: pr.key.head_sha.clone(),
            base_sha: pr.base_sha.clone(),
            body: String::new(),
            updated_at: None,
            closed: false,
            merged_at: None,
            diff_start_sha: None,
        };
        let key = pr.key.clone();
        app.diff_source = DiffSource::PullRequest(Box::new(pr));
        app.rebuild_annotations();
        for revision in ["head", "older"] {
            app.line_counts.revisions.insert(
                Some(revision.into()),
                HashMap::from([
                    (PathBuf::from("known.rs"), Some(10)),
                    (PathBuf::from("missing.rs"), None),
                ]),
            );
        }

        app.apply_same_head_pr_reload(crate::forge::pr_open::OpenedPullRequest {
            pr_info: crate::forge::traits::PullRequestInfo::from_details(details.clone()),
            details,
            diff_files: files,
            session: app.session.clone(),
            key,
            commits: Vec::new(),
            review_metadata: Default::default(),
        });

        assert_eq!(app.file_line_count_cache.get(&0), Some(&10));
        for revision in ["head", "older"] {
            assert_eq!(
                app.line_counts.revisions[&Some(revision.into())],
                HashMap::from([(PathBuf::from("known.rs"), Some(10))]),
                "same-head reload must evict failed EOF reads for {revision}"
            );
        }
    }
}
