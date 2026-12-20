use super::*;

impl App {
    /// Shared tail of every PR path that assigns `diff_files`: place (or drop)
    /// the commit-message pseudo-file, then sort, expand and re-annotate.
    ///
    /// `insert_message` is false only while a strict initial selection's range
    /// diff is still loading, so no message sits above the cumulative diff.
    pub(in crate::app) fn rebuild_pr_diff_view(&mut self, insert_message: bool) {
        if insert_message {
            self.insert_commit_message_if_single();
        } else {
            self.diff_files.retain(|f| !f.is_commit_message);
        }
        self.sort_files_by_directory(true);
        self.expand_all_dirs();
        self.rebuild_annotations();
    }

    /// Re-enter PR mode after we've already opened a PR via the selector.
    /// Used by the selector → PR open path and by `:reload` in PR mode.
    pub fn enter_pr_diff_mode(
        &mut self,
        backend: Box<dyn ForgeBackend>,
        opened: crate::forge::pr_open::OpenedPullRequest,
    ) -> Result<()> {
        let crate::forge::pr_open::OpenedPullRequest {
            details,
            diff_files,
            session,
            key,
            commits,
            review_metadata,
            pr_info,
        } = opened;

        // Save the current session before transitioning so local-mode work
        // isn't lost.
        self.save_current_session_merging_external()?;

        let pr_source = PullRequestDiffSource::from_details(&details);
        let read_only_reason = pr_source.read_only_reason();
        let virtual_root = session.repo_path.clone();

        let pr_vcs_info = PrNoopVcs::placeholder_info(
            virtual_root.clone(),
            details.head_sha.clone(),
            details.head_ref_name.clone(),
        );
        let local_info = std::mem::replace(&mut self.vcs_info, pr_vcs_info);
        let local_vcs = std::mem::replace(
            &mut self.vcs,
            Box::new(PrNoopVcs::new(self.vcs_info.clone())),
        );
        // Keep the checkout's backend for the Local tab; a PR opened from
        // another PR already has it parked (or reopens it on demand).
        if !matches!(self.diff_source, DiffSource::PullRequest(_)) {
            self.parked_vcs = Some((local_vcs, local_info));
        }
        self.session = session;
        self.diff_files = diff_files;
        self.reset_persisted_session_tracking()?;
        self.diff_source = DiffSource::PullRequest(Box::new(pr_source));
        self.forge_backend = Some(backend);
        self.forge_repository = Some(key.repository.clone());
        // Reset remote-comment state on every PR mode entry; the new PR's
        // threads will be fetched separately by spawn_pr_threads_fetch.
        self.forge_review_threads = Vec::new();
        self.forge_review_summaries = Vec::new();
        self.forge_review_threads_loading = false;
        self.pr_threads_rx = None;
        // Results fetched for the previous PR must not land in this one.
        self.pr_reload_state = None;
        self.pr_reload_rx = None;
        self.pr_range_reload_state = None;
        self.pr_range_reload_rx = None;
        // Latest known remote head — equal to the session head at open time;
        // refreshed by future `gh pr view` calls in PR 6.
        self.current_pr_head = Some(details.head_sha.clone());
        self.input_mode = InputMode::Normal;
        self.file_picker = FilePickerState::default();
        // A prompt raised on the selector (e.g. a Sessions-tab delete) while
        // the PR was loading belongs to a screen that is now gone.
        self.pending_confirm = None;
        self.focused_panel = FocusedPanel::Diff;
        self.clear_expanded_gaps();
        self.commit_list.clear();
        self.commit_selection_range = None;
        self.review_commits.clear();
        self.pr_commits.clear();
        self.pr_last_reviewed_commit_index = None;
        self.show_commit_selector = false;
        self.range_diff_files = None;
        self.saved_inline_selection = None;
        self.reset_diff_state();
        self.pr_info = Some(pr_info);

        // PR mode populates the inline selector with the PR's commits when
        // there are at least two. Single-commit PRs hide the selector to
        // match the local-mode UX. We mirror `commit_list` and
        // `review_commits` into shared App state so the existing
        // inline_commit_selector renderer Just Works.
        let since_last_review_message = self.apply_pr_commit_selector(commits, review_metadata);

        // Ensure session has all files registered after the swap. A strict
        // selector range is a filtered view, not a new review scope.
        let preserve_hunks =
            Self::is_strict_commit_selection(self.commit_selection_range, self.pr_commits.len());
        Self::register_diff_files(&mut self.session, &self.diff_files, preserve_hunks);
        self.rebuild_pr_diff_view(!preserve_hunks);

        if let Some(reason) = read_only_reason {
            self.set_warning(format!(
                "This PR is {reason} — only :submit comment is allowed"
            ));
        } else if let Some(message) = since_last_review_message {
            self.set_message(message);
        }

        // If the restored selection is a strict subset, fire an initial
        // range re-fetch so the diff matches the persisted scope.
        if matches!(&self.diff_source, DiffSource::PullRequest(_))
            && let Some(range) = self.commit_selection_range
            && !self.pr_commits.is_empty()
            && (range.0 > 0 || range.1 + 1 < self.pr_commits.len())
        {
            self.spawn_pr_range_reload();
        }

        Ok(())
    }

    /// The local checkout's VCS info, for UI that describes local targets.
    /// In PR mode `vcs_info` is the PR's virtual `file:` info, so this reads
    /// the parked checkout instead; `None` when no checkout is parked (e.g.
    /// `tuicr pr` before any local action reopened it).
    pub fn local_vcs_info(&self) -> Option<&VcsInfo> {
        if matches!(self.diff_source, DiffSource::PullRequest(_)) {
            self.parked_vcs.as_ref().map(|(_, info)| info)
        } else {
            Some(&self.vcs_info)
        }
    }

    /// While a PR is open, swap the checkout's backend in so a local target can
    /// be listed or loaded. Reopens it from the launch directory when tuicr
    /// started on `tuicr pr`. Returns whether it swapped; pair with
    /// `settle_local_vcs`.
    fn activate_local_vcs(&mut self) -> bool {
        if !matches!(self.diff_source, DiffSource::PullRequest(_)) {
            return false;
        }
        let local = self.parked_vcs.take().or_else(|| {
            let root = self.local_repo_root.as_deref()?;
            let options = &self.vcs_open_options;
            let vcs = crate::vcs::detect_vcs_in(
                root,
                options.git_backend_preference,
                options.diff_options(),
            )
            .ok()?;
            let info = vcs.info().clone();
            Some((vcs, info))
        });
        let Some((vcs, info)) = local else {
            return false;
        };
        let pr_info = std::mem::replace(&mut self.vcs_info, info);
        let pr_vcs = std::mem::replace(&mut self.vcs, vcs);
        self.parked_vcs = Some((pr_vcs, pr_info));
        true
    }

    /// Undo `activate_local_vcs`. If the local action replaced the PR with a
    /// local review, keep the local backend and drop the PR state; otherwise
    /// put the PR backend back.
    fn settle_local_vcs(&mut self) {
        if matches!(self.diff_source, DiffSource::PullRequest(_)) {
            if let Some((vcs, info)) = self.parked_vcs.take() {
                self.parked_vcs = Some((
                    std::mem::replace(&mut self.vcs, vcs),
                    std::mem::replace(&mut self.vcs_info, info),
                ));
            }
            return;
        }
        self.parked_vcs = None;
        self.pr_info = None;
        self.forge_review_threads = Vec::new();
        self.forge_review_summaries = Vec::new();
        self.forge_review_threads_loading = false;
        self.pr_threads_rx = None;
        self.pr_reload_state = None;
        self.pr_reload_rx = None;
        self.pr_range_reload_state = None;
        self.pr_range_reload_rx = None;
        self.current_pr_head = None;
        // Annotations were built while the PR state was still present.
        self.rebuild_annotations();
    }

    /// Run a local-target action with the checkout's backend active.
    pub(in crate::app) fn with_local_vcs<T>(
        &mut self,
        action: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        let swapped = self.activate_local_vcs();
        let result = action(self);
        if swapped {
            self.settle_local_vcs();
        }
        result
    }

    /// Reload the PR's head from the forge. If the head SHA changed, this
    /// switches sessions so old-head draft comments stay with the old
    /// session and the new session starts clean.
    /// Capture the cursor's current file + line numbers so we can try to
    /// land back here after `:e` rebuilds the diff. Returns `None` when
    /// the cursor isn't on a diff line (e.g., it's on a header / comment
    /// / hunk header / expander).
    fn capture_pr_cursor_anchor(&self) -> Option<PrCursorAnchor> {
        let annotation = self.line_annotations.get(self.diff_state.cursor_line)?;
        let (file_idx, old_lineno, new_lineno) = match annotation {
            AnnotatedLine::DiffLine {
                file_idx,
                old_lineno,
                new_lineno,
                ..
            } => (*file_idx, *old_lineno, *new_lineno),
            AnnotatedLine::SideBySideLine {
                file_idx,
                old_lineno,
                new_lineno,
                ..
            } => (*file_idx, *old_lineno, *new_lineno),
            AnnotatedLine::ExpandedContext { gap_id, .. } => {
                // Approximate: drop back to the file index from the gap.
                let file_idx = gap_id.file_idx;
                (file_idx, None, None)
            }
            _ => {
                let file_idx = annotation_file_idx(annotation)?;
                (file_idx, None, None)
            }
        };
        let path = self.diff_files.get(file_idx)?.display_path().clone();
        Some(PrCursorAnchor {
            path,
            new_lineno,
            old_lineno,
        })
    }

    /// Move the cursor to a sensible spot after a reload that may have
    /// shifted file ordering / hunk boundaries. Best-effort: match the
    /// exact `(path, new_lineno)` if it still exists, else the same
    /// `(path, old_lineno)` on the LEFT side, else the file's first
    /// annotation, else stay at line 0.
    fn restore_pr_cursor_to_anchor(&mut self, anchor: &PrCursorAnchor) {
        let mut best: Option<usize> = None;
        let mut file_first: Option<usize> = None;
        for (idx, ann) in self.line_annotations.iter().enumerate() {
            let file_idx = match ann {
                AnnotatedLine::DiffLine { file_idx, .. }
                | AnnotatedLine::SideBySideLine { file_idx, .. }
                | AnnotatedLine::HunkHeader { file_idx, .. }
                | AnnotatedLine::FileHeader { file_idx, .. } => *file_idx,
                _ => continue,
            };
            let Some(file) = self.diff_files.get(file_idx) else {
                continue;
            };
            if file.display_path() != &anchor.path {
                continue;
            }
            file_first.get_or_insert(idx);
            let (line_new, line_old) = match ann {
                AnnotatedLine::DiffLine {
                    old_lineno,
                    new_lineno,
                    ..
                }
                | AnnotatedLine::SideBySideLine {
                    old_lineno,
                    new_lineno,
                    ..
                } => (*new_lineno, *old_lineno),
                _ => (None, None),
            };
            if anchor.new_lineno.is_some() && line_new == anchor.new_lineno {
                best = Some(idx);
                break;
            }
            if anchor.old_lineno.is_some() && line_old == anchor.old_lineno {
                best = Some(idx);
                // Don't break — a later RIGHT-side match may still be better.
            }
        }
        let target = best.or(file_first).unwrap_or(0);
        // `move_cursor_to_annotation` updates cursor_line AND adjusts
        // `scroll_offset` so the cursor stays in the viewport. Without
        // it the viewport snaps back to the top of the diff after the
        // reload.
        self.move_cursor_to_annotation(target);
    }

    /// Persist the active inline selection on the session (PR mode only).
    /// `None` is written when the range covers all commits so re-open
    /// doesn't trigger an unnecessary subset re-fetch.
    pub fn persist_pr_commit_selection_range(&mut self) {
        if !matches!(self.diff_source, DiffSource::PullRequest(_)) {
            return;
        }
        let total = self.pr_commits.len();
        let value = match self.commit_selection_range {
            Some((s, e)) if total > 0 && (s > 0 || e + 1 < total) => Some((s, e)),
            _ => None,
        };
        self.session.commit_selection_range = value;
        self.session.updated_at = chrono::Utc::now();
        let _ = self.save_current_session_merging_external();
    }

    /// Resolve the active inline selection (PR mode) to (start_sha,
    /// end_sha). `start_sha` is the parent of the *oldest* selected
    /// commit; `end_sha` is the *newest*. Because `pr_commits` is stored
    /// newest-first, the oldest selected commit is at `range.1` and the
    /// newest at `range.0`.
    ///
    /// Returns `None` outside PR mode, when the selection is empty, or
    /// when the resolved parent isn't available — in that case the
    /// caller falls back to the cached cumulative PR diff.
    pub fn pr_range_sha_pair(&self) -> Option<(String, String)> {
        let DiffSource::PullRequest(ref pr) = self.diff_source else {
            return None;
        };
        let (start_idx, end_idx) = self.commit_selection_range?;
        if self.pr_commits.is_empty() || start_idx > end_idx || end_idx >= self.pr_commits.len() {
            return None;
        }
        // Newest-first: `end_idx` is the oldest, `start_idx` is the newest.
        let newest = self.pr_commits.get(start_idx)?;
        // Parent of the oldest selected commit. If the oldest selected commit
        // is the PR's first commit (oldest commit overall, at the bottom of
        // the list), its parent is the PR's base SHA.
        let parent_sha = if end_idx + 1 < self.pr_commits.len() {
            self.pr_commits[end_idx + 1].oid.clone()
        } else {
            pr.base_sha.clone()
        };
        Some((parent_sha, newest.oid.clone()))
    }

    /// Reload the PR diff for the currently selected inline commit
    /// subrange. Uses the cached cumulative diff when the selection
    /// covers all commits; spawns a background `compare` fetch otherwise.
    pub fn reload_pr_inline_selection(&mut self) {
        // No-op outside PR mode.
        if !matches!(self.diff_source, DiffSource::PullRequest(_)) {
            return;
        }
        let Some(range) = self.commit_selection_range else {
            return;
        };
        let total = self.pr_commits.len();
        if total == 0 {
            return;
        }

        // Full-range selection: restore the cached cumulative diff
        // without hitting the network.
        if range.0 == 0 && range.1 + 1 == total {
            self.apply_cached_full_pr_diff();
            return;
        }

        // Strict subset → range re-fetch on a background thread.
        self.spawn_pr_range_reload();
    }

    /// Whether an async result for `(repository, number, head)` belongs to the
    /// PR session on screen now, not the one it was spawned from.
    pub(in crate::app) fn pr_result_is_current(
        &self,
        repository: &crate::forge::traits::ForgeRepository,
        number: u64,
        head_sha: &str,
    ) -> bool {
        matches!(&self.diff_source, DiffSource::PullRequest(pr)
            if pr.key.repository == *repository
                && pr.key.number == number
                && pr.key.head_sha == head_sha)
    }

    /// Restore the cached cumulative PR diff into the diff view. Used when
    /// the user toggles the selector back to "all commits".
    pub(in crate::app) fn apply_cached_full_pr_diff(&mut self) {
        let Some(files) = self.range_diff_files.clone() else {
            return;
        };
        // A late subset result must not overwrite the all-commits view.
        self.pr_range_reload_state = None;
        self.pr_range_reload_rx = None;
        let anchor = self.capture_pr_cursor_anchor();
        self.diff_files = files;
        self.clear_expanded_gaps();
        Self::register_diff_files(&mut self.session, &self.diff_files, true);
        self.rebuild_pr_diff_view(true);
        if let Some(anchor) = anchor {
            self.restore_pr_cursor_to_anchor(&anchor);
        }
    }

    /// Kick off a background fetch of `compare/<start>...<end>` and apply
    /// it on the main thread. Cancels any in-flight range reload (a fresh
    /// toggle invalidates the previous request).
    pub fn spawn_pr_range_reload(&mut self) {
        let DiffSource::PullRequest(current) = self.diff_source.clone() else {
            return;
        };
        let Some((start_sha, end_sha)) = self.pr_range_sha_pair() else {
            return;
        };
        let Some(range) = self.commit_selection_range else {
            return;
        };

        let anchor = self.capture_pr_cursor_anchor();
        let request = PrRangeReloadRequest {
            repository: current.key.repository.clone(),
            pr_number: current.key.number,
            head_sha: current.key.head_sha.clone(),
            start_sha: start_sha.clone(),
            end_sha: end_sha.clone(),
            range,
            started_at: Instant::now(),
            anchor,
            collapsed_dirs: Vec::new(),
        };
        // A fresh toggle supersedes any in-flight fetch.
        self.pr_range_reload_state = Some(request.clone());

        let local_checkout = self
            .forge_backend
            .as_deref()
            .and_then(|backend| backend.local_checkout_path());

        let (tx, rx) = std::sync::mpsc::channel();
        self.pr_range_reload_rx = Some(rx);

        let repository = current.key.repository.clone();
        let pr_number = current.key.number;
        let head_sha = current.key.head_sha.clone();
        let base_sha = current.base_sha.clone();
        let forge_options = self.forge_backend_options;
        std::thread::spawn(move || {
            let backend =
                crate::forge::create_forge_backend(&repository, local_checkout, forge_options);
            let details = crate::forge::traits::PullRequestDetails {
                repository: repository.clone(),
                number: pr_number,
                title: String::new(),
                url: String::new(),
                state: "OPEN".to_string(),
                is_draft: false,
                author: None,
                head_ref_name: String::new(),
                base_ref_name: String::new(),
                head_sha,
                base_sha,
                body: String::new(),
                updated_at: None,
                closed: false,
                merged_at: None,
                diff_start_sha: None,
            };
            let outcome = backend
                .get_pull_request_commit_range_diff(&details, &start_sha, &end_sha)
                .map_err(|e| e.to_string());
            let _ = tx.send(PrRangeReloadEvent::Done {
                request,
                result: outcome,
            });
        });
    }

    /// Pump any pending range-reload result, parse on the main thread, and
    /// apply. Stale results (the user toggled again, or left PR mode) are
    /// silently dropped.
    pub fn poll_pr_range_reload_events(&mut self) {
        let Some(rx) = self.pr_range_reload_rx.as_ref() else {
            return;
        };
        let event = match rx.try_recv() {
            Ok(e) => e,
            Err(_) => return,
        };
        self.pr_range_reload_rx = None;

        let PrRangeReloadEvent::Done { request, result } = event;
        let in_flight = self.pr_range_reload_state.clone();
        // Only apply if this result still matches the active in-flight
        // request — toggling again, switching PRs, or reloading the head
        // before this lands invalidates it.
        let still_active =
            self.pr_result_is_current(&request.repository, request.pr_number, &request.head_sha)
                && self.commit_selection_range == Some(request.range)
                && in_flight.as_ref().is_some_and(|s| {
                    s.start_sha == request.start_sha
                        && s.end_sha == request.end_sha
                        && s.repository == request.repository
                        && s.pr_number == request.pr_number
                        && s.head_sha == request.head_sha
                        && s.range == request.range
                });
        if !still_active {
            return;
        }
        self.pr_range_reload_state = None;
        // The stored request also knows which folders to leave collapsed.
        let request = in_flight.unwrap_or(request);

        match result {
            Ok(patches) => {
                if let Err(e) = self.finish_pr_range_reload(&request, patches) {
                    self.set_error(format!("Range diff failed: {e}"));
                }
            }
            Err(e) => {
                self.set_error(format!("Range diff failed: {e}"));
            }
        }
    }

    pub(in crate::app) fn finish_pr_range_reload(
        &mut self,
        request: &PrRangeReloadRequest,
        patches: Vec<crate::model::FilePatch>,
    ) -> Result<()> {
        use crate::vcs::diff_parser::parse_file_patches;

        let local_checkout = self
            .forge_backend
            .as_deref()
            .and_then(|b| b.local_checkout_path());
        // Filter before parsing so an ignored large file is never
        // highlighted, exactly as in `prepare_open_pr`.
        let patches = match local_checkout.as_deref() {
            Some(root) => crate::tuicrignore::filter_file_patches(root, patches),
            None => patches,
        };
        let parsed = match parse_file_patches(patches) {
            Ok(files) => files,
            Err(TuicrError::NoChanges) => Vec::new(),
            Err(e) => return Err(e),
        };

        self.diff_files = parsed;
        self.clear_expanded_gaps();
        // Range diffs can hide hunks that are still reviewed in the broader
        // PR session, so registration must not prune them.
        Self::register_diff_files(&mut self.session, &self.diff_files, true);
        self.rebuild_pr_diff_view(true);
        self.collapse_dirs(&request.collapsed_dirs);

        if let Some(anchor) = &request.anchor {
            self.restore_pr_cursor_to_anchor(anchor);
        }
        Ok(())
    }

    /// Kick off `:e` asynchronously. Captures the cursor anchor, sets
    /// the reload state for the spinner, and spawns the network fetch
    /// on a background thread. Returns immediately. The result is
    /// applied later in `poll_pr_reload_events`.
    pub fn spawn_pr_reload(&mut self) -> Result<()> {
        use crate::forge::pr_open::fetch_pr_data;
        use crate::forge::traits::PullRequestTarget;

        let DiffSource::PullRequest(current) = self.diff_source.clone() else {
            return Err(TuicrError::UnsupportedOperation(
                "Not in PR mode".to_string(),
            ));
        };
        if self.pr_reload_state.is_some() {
            return Ok(()); // already in flight; the existing spinner is enough
        }

        let restore_overview_cursor = (self.diff_state.cursor_line
            < self.review_comments_render_height())
        .then_some(self.diff_state.cursor_line);
        let anchor = if restore_overview_cursor.is_some() {
            None
        } else {
            self.capture_pr_cursor_anchor()
        };
        let request = PrReloadRequest {
            repository: current.key.repository.clone(),
            pr_number: current.key.number,
            head_sha: current.key.head_sha.clone(),
            started_at: Instant::now(),
            anchor,
            restore_overview_cursor,
        };
        self.pr_reload_state = Some(request.clone());

        let local_checkout = self
            .forge_backend
            .as_deref()
            .and_then(|backend| backend.local_checkout_path());

        let (tx, rx) = std::sync::mpsc::channel();
        self.pr_reload_rx = Some(rx);

        let repository = current.key.repository.clone();
        let pr_number = current.key.number;
        let forge_options = self.forge_backend_options;
        std::thread::spawn(move || {
            let backend =
                crate::forge::create_forge_backend(&repository, local_checkout, forge_options);
            let target =
                PullRequestTarget::with_repository(repository, pr_number, pr_number.to_string());
            let outcome = fetch_pr_data(backend.as_ref(), target).map_err(|e| e.to_string());
            let _ = tx.send(PrReloadEvent::Done {
                request,
                result: outcome,
            });
        });
        Ok(())
    }

    /// Pump a pending reload result. Parses + applies on the main thread,
    /// then restores the cursor to the remembered anchor.
    pub fn poll_pr_reload_events(&mut self) {
        let Some(rx) = self.pr_reload_rx.as_ref() else {
            return;
        };
        let event = match rx.try_recv() {
            Ok(e) => e,
            Err(_) => return,
        };
        self.pr_reload_rx = None;
        let in_flight = self.pr_reload_state.clone();
        self.pr_reload_state = None;
        let PrReloadEvent::Done { request, result } = event;
        if !in_flight
            .as_ref()
            .is_some_and(|s| s.pr_number == request.pr_number && s.repository == request.repository)
            || !self.pr_result_is_current(&request.repository, request.pr_number, &request.head_sha)
        {
            return;
        }
        match result {
            Ok((details, patches, commits, review_metadata, pr_info)) => {
                if let Err(e) = self.finish_pr_reload(
                    details,
                    patches,
                    commits,
                    review_metadata,
                    pr_info,
                    &request,
                ) {
                    self.set_error(format!("Reload failed: {e}"));
                }
            }
            Err(e) => {
                self.set_error(format!("Reload failed: {e}"));
            }
        }
    }

    pub(in crate::app) fn finish_pr_reload(
        &mut self,
        details: crate::forge::traits::PullRequestDetails,
        patches: Vec<crate::model::FilePatch>,
        commits: Vec<crate::forge::traits::PullRequestCommit>,
        review_metadata: crate::forge::traits::PullRequestReviewMetadata,
        pr_info: crate::forge::traits::PullRequestInfo,
        request: &PrReloadRequest,
    ) -> Result<()> {
        use crate::forge::pr_open::prepare_open_pr;

        let local_checkout = self
            .forge_backend
            .as_deref()
            .and_then(|backend| backend.local_checkout_path());
        let opened = prepare_open_pr(
            details,
            patches,
            commits,
            review_metadata,
            pr_info,
            local_checkout.as_deref(),
        )?;

        let head_changed = opened.details.head_sha != request.head_sha;
        if head_changed {
            let details_for_threads = opened.details.clone();
            let opened = self.opened_pr_with_new_head_session(opened)?;
            let backend = crate::forge::create_forge_backend(
                &request.repository,
                local_checkout.clone(),
                self.forge_backend_options,
            );
            let previous_message = self.message.clone();
            self.enter_reloaded_pr_head(backend, opened)?;
            self.spawn_pr_threads_fetch(&details_for_threads, local_checkout);
            if self.message == previous_message {
                self.set_message("Reloaded PR at new head".to_string());
            }
        } else {
            self.apply_same_head_pr_reload(opened);
            self.refetch_pr_threads();
            self.set_message("Reloaded PR (no new commits)".to_string());
        }

        if let Some(line) = request.restore_overview_cursor {
            self.diff_state.cursor_line = line;
            self.ensure_cursor_visible();
            // The restored cursor wins over a deferred minimal-mode landing.
            self.pending_minimal_ui_start = false;
        } else if let Some(anchor) = &request.anchor {
            self.restore_pr_cursor_to_anchor(anchor);
            self.pending_minimal_ui_start = false;
        }
        // A reload can shrink the diff; a stale cursor left past the new end
        // (same-head branch, or a restored overview line captured from the
        // taller old diff) makes the next `cursor_down` clamp upward and
        // panic. Clamp into the current bounds.
        self.diff_state.cursor_line = self.diff_state.cursor_line.min(self.max_cursor_line());
        self.ensure_cursor_visible();
        Ok(())
    }

    /// The PR's diff base or known commit list changed under an unmoved head:
    /// any narrowed range, pending range fetch or persisted index now refers
    /// to commits that are gone. Show the new cumulative diff with every
    /// commit selected. Comments keep their `commit_id`; selecting all
    /// commits explicitly (not `None`) keeps removed commits' comments hidden.
    fn reset_pr_selection_to_cumulative(
        &mut self,
        diff_files: Vec<DiffFile>,
        commits: Vec<crate::forge::traits::PullRequestCommit>,
    ) {
        // A late result for the old base or membership must not land.
        self.pr_range_reload_state = None;
        self.pr_range_reload_rx = None;
        self.diff_files = diff_files;
        self.clear_expanded_gaps();
        Self::register_diff_files(&mut self.session, &self.diff_files, false);
        if !commits.is_empty() {
            self.review_commits = commits.iter().map(pr_commit_to_commit_info).collect();
            self.commit_list = self.review_commits.clone();
            self.pr_commits = commits;
        }
        self.commit_diff_cache.clear();
        self.saved_inline_selection = None;
        self.range_diff_files = (self.review_commits.len() > 1).then(|| self.diff_files.clone());
        self.visible_commit_count = self.review_commits.len();
        self.commit_list_cursor = 0;
        self.commit_list_scroll_offset = 0;
        self.has_more_commit = false;
        self.commit_selection_range = self
            .review_commits
            .len()
            .checked_sub(1)
            .map(|last| (0, last));
        if self.review_commits.len() < 2 {
            self.show_commit_selector = false;
            if self.focused_panel == FocusedPanel::CommitSelector {
                self.focused_panel = FocusedPanel::Diff;
            }
        }
        self.insert_commit_message_if_single();
        // All commits selected persists as `None`; write it so a reopen cannot
        // restore stale indices.
        self.persist_pr_commit_selection_range();
    }

    /// Take in a reload that found the PR's head unchanged: refresh the
    /// diff, the PR info and the reviewed-commit markers, and keep the
    /// session.
    pub(in crate::app) fn apply_same_head_pr_reload(
        &mut self,
        opened: crate::forge::pr_open::OpenedPullRequest,
    ) {
        self.reresolve_pr_session_path();
        // An empty incoming list means membership is unknown (a degraded fetch,
        // gotcha F7 in docs/FORGES.md), never "commits removed", so it only skips the membership
        // comparison; a changed base still counts.
        let identity_changed = matches!(
            &self.diff_source,
            DiffSource::PullRequest(pr) if pr.base_sha != opened.details.base_sha
        ) || (!opened.commits.is_empty()
            && !opened
                .commits
                .iter()
                .map(|c| &c.oid)
                .eq(self.pr_commits.iter().map(|c| &c.oid)));
        self.set_pr_last_reviewed_commit_from_metadata(&opened.commits, &opened.review_metadata);
        let collapsed = self.unchanged_collapsed_dirs(&opened.diff_files);
        // Keep the active base in sync even when the head has not changed.
        if let DiffSource::PullRequest(pr) = &mut self.diff_source {
            pr.base_sha = opened.details.base_sha.clone();
        }
        self.pr_info = Some(opened.pr_info);
        if identity_changed {
            self.reset_pr_selection_to_cumulative(opened.diff_files, opened.commits);
        } else if Self::is_strict_commit_selection(
            self.commit_selection_range,
            self.pr_commits.len(),
        ) {
            // The diff base and commit list are unchanged: the narrowed diff
            // on screen is still the diff of the selection. Only the
            // cumulative diff behind it is refreshed.
            self.range_diff_files = Some(opened.diff_files);
        } else {
            // The whole-range cache is what a later widening restores, so it
            // must not outlive the diff it was taken from.
            if self.range_diff_files.is_some() {
                self.range_diff_files = Some(opened.diff_files.clone());
            }
            self.diff_files = opened.diff_files;
            self.clear_expanded_gaps();
            for file in &self.diff_files {
                self.session.add_diff_file(file);
            }
            self.insert_commit_message_if_single();
        }
        self.sort_files_by_directory(true);
        self.expand_all_dirs();
        self.collapse_dirs(&collapsed);
        self.rebuild_annotations();
    }

    /// Switch to the new head found by a reload, leaving unchanged folders
    /// collapsed.
    fn enter_reloaded_pr_head(
        &mut self,
        backend: Box<dyn ForgeBackend>,
        opened: crate::forge::pr_open::OpenedPullRequest,
    ) -> Result<()> {
        let collapsed = self.unchanged_collapsed_dirs(&opened.diff_files);
        self.enter_pr_diff_mode(backend, opened)?;
        self.collapse_dirs(&collapsed);
        // A narrowed selection rebuilds the tree again once its diff lands.
        if let Some(request) = &mut self.pr_range_reload_state {
            request.collapsed_dirs = collapsed;
        }
        Ok(())
    }

    /// Synchronous reload. Production code uses `spawn_pr_reload` for the
    /// async path; kept as a seam for tests that need to drive a reload
    /// in one call without an mpsc round-trip.
    #[allow(dead_code)]
    pub fn reload_pull_request(&mut self) -> Result<bool> {
        let DiffSource::PullRequest(current) = self.diff_source.clone() else {
            return Err(TuicrError::UnsupportedOperation(
                "Not in PR mode".to_string(),
            ));
        };

        let local_checkout = self
            .forge_backend
            .as_deref()
            .and_then(|backend| backend.local_checkout_path());
        let backend = crate::forge::create_forge_backend(
            &current.key.repository,
            local_checkout.clone(),
            self.forge_backend_options,
        );
        self.reload_pull_request_with_backend(backend, local_checkout)
    }

    /// Inner reload path. Takes the forge backend as a parameter so tests
    /// can inject a fake without going through `gh`.
    #[allow(dead_code)]
    pub fn reload_pull_request_with_backend(
        &mut self,
        backend: Box<dyn ForgeBackend + Sync>,
        local_checkout: Option<std::path::PathBuf>,
    ) -> Result<bool> {
        use crate::forge::pr_open::open_pull_request;

        let DiffSource::PullRequest(current) = self.diff_source.clone() else {
            return Err(TuicrError::UnsupportedOperation(
                "Not in PR mode".to_string(),
            ));
        };

        let target = crate::forge::traits::PullRequestTarget::with_repository(
            current.key.repository.clone(),
            current.key.number,
            current.key.number.to_string(),
        );
        let opened = open_pull_request(backend.as_ref(), target, local_checkout.as_deref())?;

        let head_changed = opened.details.head_sha != current.key.head_sha;
        if head_changed {
            // Save the old-head session before switching so drafts persist.
            let details_for_threads = opened.details.clone();
            let opened = self.opened_pr_with_new_head_session(opened)?;
            self.enter_reloaded_pr_head(backend, opened)?;
            // Fetch threads against the new head; old-head threads stay
            // tied to the old session and are dropped here.
            self.spawn_pr_threads_fetch(&details_for_threads, local_checkout.clone());
        } else {
            // Same head: re-parse the diff to pick up any side-channel
            // changes (rare), but keep the session intact.
            self.apply_same_head_pr_reload(opened);
        }

        // Same-head reload keeps the old cursor; clamp it into the (possibly
        // shorter) new diff so a following `cursor_down` can't underflow.
        self.diff_state.cursor_line = self.diff_state.cursor_line.min(self.max_cursor_line());

        Ok(head_changed)
    }

    /// The list request for one page of the Pull Requests tab. The first
    /// page and every "load more" page carry the configured
    /// `forge.pr_search`; the backend decides whether its scope reads it.
    pub(in crate::app) fn pr_list_query(
        &self,
        repository: ForgeRepository,
        scope: crate::forge::traits::PullRequestListScope,
        already_loaded: usize,
    ) -> crate::forge::traits::PullRequestListQuery {
        crate::forge::traits::PullRequestListQuery {
            repository,
            already_loaded,
            page_size: crate::forge::selector::PR_PAGE_SIZE,
            scope,
            search: self.forge_config.pr_search.clone(),
        }
    }

    /// Name of a PR list scope as the selector shows it. The review scope
    /// reads `search` when a `forge.pr_search` query replaces
    /// `review-requested:@me`, which only GitHub applies.
    pub fn pr_scope_label(
        &self,
        scope: crate::forge::traits::PullRequestListScope,
    ) -> &'static str {
        use crate::forge::traits::PullRequestListScope;
        let custom_search = self.forge_config.pr_search.is_some()
            && self
                .pr_tab
                .repository()
                .is_some_and(|repo| repo.kind.supports_custom_pr_search());
        match scope {
            PullRequestListScope::ReviewRequested if custom_search => "search",
            other => other.label(),
        }
    }

    /// Spawn a background thread that fetches the initial PR list. The
    /// resulting `PrLoadEvent::Initial` is delivered through `pr_load_rx`
    /// and applied in the main loop via `poll_pr_load_events`.
    ///
    /// On the first PR-tab visit (`skip_resolution=false`) the thread first
    /// resolves the detected origin to its canonical repo
    /// (`forge::list_repository`), then lists PRs against that canonical.
    /// Subsequent visits reuse the already-resolved repo and skip the resolver.
    pub(in crate::app) fn spawn_pr_initial_load(
        &mut self,
        origin: ForgeRepository,
        override_repo: Option<ForgeRepository>,
        skip_resolution: bool,
        scope: crate::forge::traits::PullRequestListScope,
    ) {
        let (tx, rx) = std::sync::mpsc::channel();
        self.pr_load_rx = Some(rx);

        #[cfg(test)]
        if pr_bg_spawn_suppressed() {
            park_test_pr_load_tx(tx);
            return;
        }

        let forge_options = self.forge_backend_options;
        let mut query = self.pr_list_query(origin.clone(), scope, 0);
        std::thread::spawn(move || {
            let canonical = if skip_resolution {
                override_repo.unwrap_or(origin)
            } else {
                crate::forge::list_repository(origin, override_repo)
            };
            let backend = crate::forge::create_forge_backend(&canonical, None, forge_options);
            query.repository = canonical.clone();
            let result = backend
                .list_pull_requests(query)
                .map(|page| (page.pull_requests, page.has_more))
                .map_err(|err| err.to_string());
            let _ = tx.send(PrLoadEvent::Initial { canonical, result });
        });
    }

    /// Spawn a background thread that fetches the next page of PRs.
    fn spawn_pr_load_more(
        &mut self,
        repository: ForgeRepository,
        scope: crate::forge::traits::PullRequestListScope,
        already_loaded: usize,
    ) {
        let (tx, rx) = std::sync::mpsc::channel();
        self.pr_load_rx = Some(rx);

        let forge_options = self.forge_backend_options;
        let query = self.pr_list_query(repository, scope, already_loaded);
        std::thread::spawn(move || {
            let backend =
                crate::forge::create_forge_backend(&query.repository, None, forge_options);
            let result = backend
                .list_pull_requests(query)
                .map(|page| (page.pull_requests, page.has_more))
                .map_err(|err| err.to_string());
            let _ = tx.send(PrLoadEvent::LoadMore(result));
        });
    }

    /// Pump any pending PR fetch events into the tab state.
    /// Called from the main loop each tick; non-blocking.
    pub fn poll_pr_load_events(&mut self) {
        let Some(rx) = self.pr_load_rx.as_ref() else {
            return;
        };
        let mut events = Vec::new();
        while let Ok(event) = rx.try_recv() {
            events.push(event);
        }
        if events.is_empty() {
            return;
        }
        // The channel is single-use per fetch; drop the receiver once a
        // result has arrived so we don't keep checking it.
        self.pr_load_rx = None;
        for event in events {
            match event {
                PrLoadEvent::Initial { canonical, result } => {
                    // The background thread may have resolved a fork's origin
                    // to its upstream parent. Promote App state to the
                    // resolved repo so every PR-related call (open, threads,
                    // submit, load-more) targets the canonical from here on.
                    self.pr_tab.apply_canonical(canonical.clone());
                    self.forge_repository = Some(canonical);
                    self.canonical_resolved = true;
                    let error = result.as_ref().err().cloned();
                    self.pr_tab.apply_initial_load(result);
                    if let Some(error) = error {
                        self.set_error(error);
                    }
                }
                PrLoadEvent::LoadMore(result) => {
                    let error = result.as_ref().err().cloned();
                    self.pr_tab.apply_load_more(result);
                    if let Some(error) = error {
                        self.set_error(error);
                    }
                }
            }
        }
        self.pr_tab.clamp_cursor();
    }

    /// Whether the target selector is open on its Pull Requests tab.
    pub(crate) fn pr_tab_in_view(&self) -> bool {
        self.input_mode == InputMode::CommitSelect && self.target_tab == TargetTab::PullRequests
    }

    /// The URL of the pull request in view: the highlighted row on the
    /// selector's Pull Requests tab, otherwise the open PR. `None` outside PR
    /// mode, and on that tab when no PR is under the cursor.
    pub(crate) fn pr_url_in_view(&self) -> Option<&str> {
        if self.pr_tab_in_view() {
            return self.pr_tab.cursor_pr().map(|pr| pr.url.as_str());
        }
        match &self.diff_source {
            DiffSource::PullRequest(pr) => Some(&pr.url),
            _ => None,
        }
    }

    pub fn pr_tab_cursor_up(&mut self) {
        self.pr_tab.cursor_up();
        self.pr_tab
            .ensure_cursor_visible(self.pr_list_viewport_height);
    }

    pub fn pr_tab_cursor_down(&mut self) {
        self.pr_tab.cursor_down();
        self.pr_tab
            .ensure_cursor_visible(self.pr_list_viewport_height);
    }

    pub fn toggle_pr_review_requested_filter(&mut self) {
        let Some((repo, scope)) = self.pr_tab.toggle_scope_and_start_reload() else {
            return;
        };
        self.pr_filter_draft = None;
        let override_repo = self.repo_url_override.clone();
        let skip_resolution = self.canonical_resolved;
        self.spawn_pr_initial_load(repo, override_repo, skip_resolution, scope);
        self.set_message(format!("PR list: {}", scope.label()));
    }

    /// Handle Enter on the PR tab. Returns true when the action was handled
    /// (load more triggered, PR open kicked off, error surfaced, etc).
    pub fn pr_tab_select(&mut self) -> bool {
        // Block re-entry while a previous open is still resolving — the
        // spinner glyph on the row already tells the user something is in
        // flight.
        if self.pr_open_state.is_some() {
            return true;
        }
        if self.pr_tab.cursor_on_load_more() {
            if let Some((repo, scope, already)) = self.pr_tab.start_load_more() {
                self.spawn_pr_load_more(repo, scope, already);
            }
            return true;
        }
        // Clone the summary so we drop the immutable borrow before mutating
        // the app to enter PR mode.
        let Some(summary) = self.pr_tab.cursor_pr().cloned() else {
            return false;
        };
        self.spawn_pr_open(&summary.repository, summary.number);
        true
    }

    /// The local clone backing `repo`, when tuicr was launched inside one of
    /// its checkouts.
    ///
    /// Resolves against `local_repo_root`, not `vcs_info.root_path`: PR mode
    /// swaps the latter for the synthetic `forge:host/owner/repo` identity, so
    /// using it would find no checkout for every PR opened after the first
    /// (issue #591 — Azure DevOps then fails the open outright, since it has
    /// no unified-diff API and reads the diff from the clone).
    ///
    /// The repo match still gates the result, so a foreign checkout is never
    /// used to filter or expand another repository's PR.
    pub(in crate::app) fn local_checkout_for(
        &self,
        repo: &crate::forge::traits::ForgeRepository,
    ) -> Option<std::path::PathBuf> {
        let root = self.local_repo_root.as_deref()?;
        crate::forge::local_checkout_for_repo(root, repo)
    }

    /// Reopen a persisted PR review from the Sessions tab.
    ///
    /// Routes through the same background fetch as the Pull Requests tab: a PR
    /// diff comes from the forge, not the checkout, and re-fetching also picks
    /// up commits pushed since the review was saved. `load_pr_session` then
    /// reattaches the stored comments by head SHA.
    pub fn resume_pr_session(&mut self, key: &crate::forge::traits::PrSessionKey) {
        if self.pr_open_state.is_some() {
            return;
        }
        self.spawn_pr_open(&key.repository, key.number);
    }

    /// Kick off the background fetch for a PR open. The main thread keeps
    /// rendering and pumping events; the resulting `PrOpenEvent::Done` is
    /// drained in `poll_pr_open_events` where parsing happens and PR mode
    /// is entered.
    fn spawn_pr_open(&mut self, repository: &crate::forge::traits::ForgeRepository, number: u64) {
        use crate::forge::pr_open::fetch_pr_data;
        use crate::forge::traits::PullRequestTarget;

        let request = PrOpenRequest {
            repository: repository.clone(),
            pr_number: number,
            started_at: Instant::now(),
        };
        self.pr_open_state = Some(request.clone());

        let (tx, rx) = std::sync::mpsc::channel();
        self.pr_open_rx = Some(rx);

        #[cfg(test)]
        if pr_bg_spawn_suppressed() {
            park_test_pr_open_tx(tx);
            return;
        }

        let summary_repo = repository.clone();
        let pr_number = number;
        // Resolve the local checkout up front so Azure DevOps can source its
        // diff from the clone when opening a PR from the selector.
        let local_checkout = self.local_checkout_for(repository);
        let forge_options = self.forge_backend_options;
        std::thread::spawn(move || {
            let backend =
                crate::forge::create_forge_backend(&summary_repo, local_checkout, forge_options);
            let target =
                PullRequestTarget::with_repository(summary_repo, pr_number, pr_number.to_string());
            let outcome = fetch_pr_data(backend.as_ref(), target).map_err(|e| e.to_string());
            let _ = tx.send(PrOpenEvent::Done {
                request,
                result: outcome,
            });
        });
    }

    /// Drain any pending PR-open result and apply it. On success, parses
    /// the diff and enters PR diff mode; on failure, routes the error
    /// into the selector banner. Either way, clears `pr_open_state` and
    /// the receiver so the spinner stops animating.
    pub fn poll_pr_open_events(&mut self) {
        let Some(rx) = self.pr_open_rx.as_ref() else {
            return;
        };
        let event = match rx.try_recv() {
            Ok(e) => e,
            Err(_) => return,
        };
        self.pr_open_rx = None;
        let in_flight = self.pr_open_state.clone();
        self.pr_open_state = None;
        match event {
            PrOpenEvent::Done { request, result } => {
                // If the user cancelled (cleared pr_open_state) but the
                // background thread sent a result before being torn down,
                // ignore the result rather than entering PR mode.
                if !in_flight
                    .as_ref()
                    .map(|s| s.matches(&request.repository, request.pr_number))
                    .unwrap_or(false)
                {
                    return;
                }
                match result {
                    Ok((details, patches, commits, review_metadata, pr_info)) => {
                        if let Err(e) = self.finish_pr_open(
                            details,
                            patches,
                            commits,
                            review_metadata,
                            pr_info,
                            &request,
                        ) {
                            self.set_error(format!(
                                "Failed to open PR #{}: {}",
                                request.pr_number, e
                            ));
                        }
                    }
                    Err(e) => {
                        self.set_error(format!("Failed to open PR #{}: {}", request.pr_number, e));
                    }
                }
            }
        }
    }

    /// Main-thread half of the PR open: parse the structured patches, build the
    /// session, and enter PR diff mode. Mirrors what the previous synchronous
    /// `open_pr_with_backend` did, but the network fetch has already
    /// happened on the background thread.
    fn finish_pr_open(
        &mut self,
        details: crate::forge::traits::PullRequestDetails,
        patches: Vec<crate::model::FilePatch>,
        commits: Vec<crate::forge::traits::PullRequestCommit>,
        review_metadata: crate::forge::traits::PullRequestReviewMetadata,
        pr_info: crate::forge::traits::PullRequestInfo,
        request: &PrOpenRequest,
    ) -> Result<()> {
        use crate::forge::pr_open::prepare_open_pr;

        let local_checkout = self.local_checkout_for(&request.repository);
        let mut opened = prepare_open_pr(
            details.clone(),
            patches,
            commits,
            review_metadata,
            pr_info,
            local_checkout.as_deref(),
        )?;
        self.seed_configured_visibility(&mut opened.session);
        let opened = Self::opened_pr_with_persisted_session(opened)?;
        let backend = crate::forge::create_forge_backend(
            &request.repository,
            local_checkout.clone(),
            self.forge_backend_options,
        );
        let previous_message = self.message.clone();
        self.enter_pr_diff_mode(backend, opened)?;
        // Kick the remote-thread fetch off on a fresh background thread.
        // The diff view is already up; threads fade in once they land.
        self.spawn_pr_threads_fetch(&details, local_checkout);
        if self.message == previous_message {
            self.set_message(format!(
                "Opened PR {}#{}",
                request.repository.display_name(),
                request.pr_number,
            ));
        }
        Ok(())
    }

    /// Kick off a background fetch of remote review threads for `details`.
    /// Replaces any in-flight fetch — we don't try to merge results across
    /// concurrent fetches because the head SHA scopes everything.
    pub(in crate::app) fn spawn_pr_threads_fetch(
        &mut self,
        details: &crate::forge::traits::PullRequestDetails,
        local_checkout: Option<std::path::PathBuf>,
    ) {
        self.forge_review_threads.clear();
        self.forge_review_threads_loading = true;

        let (tx, rx) = std::sync::mpsc::channel();
        self.pr_threads_rx = Some(rx);

        let details_clone = details.clone();
        let repository = details.repository.clone();
        let pr_number = details.number;
        let head_sha = details.head_sha.clone();
        let forge_options = self.forge_backend_options;

        std::thread::spawn(move || {
            let backend =
                crate::forge::create_forge_backend(&repository, local_checkout, forge_options);
            let threads = backend
                .list_review_threads(&details_clone)
                .map_err(|e| e.to_string());
            let summaries = backend
                .list_review_summaries(&details_clone)
                .map_err(|e| e.to_string());
            let _ = tx.send(PrThreadsEvent::Done {
                repository,
                pr_number,
                head_sha,
                threads,
                summaries,
            });
        });
    }

    /// Drain any pending remote-thread fetch result and apply it. Stale
    /// results (a result that arrived after the user switched to a
    /// different PR) are discarded.
    pub fn poll_pr_threads_events(&mut self) {
        let Some(rx) = self.pr_threads_rx.as_ref() else {
            return;
        };
        let event = match rx.try_recv() {
            Ok(e) => e,
            Err(_) => return,
        };
        self.pr_threads_rx = None;
        self.forge_review_threads_loading = false;

        match event {
            PrThreadsEvent::Done {
                repository,
                pr_number,
                head_sha,
                threads,
                summaries,
            } => {
                // Validate against the currently open PR. If the user has
                // opened a different PR (or left PR mode) while the fetch
                // was in flight, drop the result silently.
                let current = match &self.diff_source {
                    DiffSource::PullRequest(pr) => Some((
                        pr.key.repository.clone(),
                        pr.key.number,
                        pr.key.head_sha.clone(),
                    )),
                    _ => None,
                };
                let still_relevant = current
                    .as_ref()
                    .map(|(r, n, sha)| *r == repository && *n == pr_number && *sha == head_sha)
                    .unwrap_or(false);
                if !still_relevant {
                    return;
                }
                let mut had_error = false;
                let mut threads_loaded = false;
                match threads {
                    Ok(t) => {
                        self.forge_review_threads =
                            crate::forge::remote_comments::dedupe_threads(t);
                        threads_loaded = true;
                    }
                    Err(e) => {
                        self.forge_review_threads = Vec::new();
                        self.set_warning(format!("Failed to load remote comments: {e}"));
                        had_error = true;
                    }
                }
                match summaries {
                    Ok(s) => {
                        self.forge_review_summaries = s;
                    }
                    Err(e) => {
                        self.forge_review_summaries = Vec::new();
                        had_error = true;
                        // Only surface the summary error if the threads call
                        // succeeded — otherwise the user already got a
                        // warning for the broader failure.
                        if threads_loaded {
                            self.set_warning(format!("Failed to load remote reviews: {e}"));
                        }
                    }
                }
                if !had_error {
                    self.prune_locked_comments();
                    let _ = self.save_current_session_merging_external();
                }
                self.rebuild_annotations();
                if threads_loaded {
                    self.notice_outdated_drafts();
                }
            }
        }
    }

    /// Point at the viewer's drafts left on a superseded patch set. The
    /// default view hides them like any outdated thread, since their lines
    /// belong to the older patch set, and once a draft submit has pruned the
    /// local copies nothing else would say they exist.
    fn notice_outdated_drafts(&mut self) {
        use crate::forge::remote_comments::PrCommentsVisibility;

        if self.session.remote_comments_visibility != PrCommentsVisibility::Unresolved {
            return;
        }
        let count = self
            .forge_review_threads
            .iter()
            .filter(|thread| thread.is_outdated)
            .flat_map(|thread| &thread.comments)
            .filter(|comment| comment.is_draft)
            .count();
        match count {
            0 => {}
            1 => self.set_message("1 of your drafts is on an older patch set"),
            n => self.set_message(format!("{n} of your drafts are on an older patch set")),
        }
    }

    /// Update the per-session remote comments visibility and repaint.
    /// Returns `true` if the visibility actually changed.
    pub fn set_remote_comments_visibility(
        &mut self,
        visibility: crate::forge::remote_comments::PrCommentsVisibility,
    ) -> bool {
        if self.session.remote_comments_visibility == visibility {
            return false;
        }
        self.session.remote_comments_visibility = visibility;
        self.rebuild_annotations();
        true
    }

    /// Seed a fresh PR session with the configured `pr_comments_visibility`
    /// default. Callers seed before the persisted-session restore, which
    /// replaces the fresh session wholesale, so a saved visibility wins.
    pub(in crate::app) fn seed_configured_visibility(
        &self,
        session: &mut crate::model::ReviewSession,
    ) {
        if let Some(visibility) = self.initial_comments_visibility {
            session.remote_comments_visibility = visibility;
        }
    }

    /// Abort an in-flight PR open. Drops the receiver so the eventual
    /// thread send becomes a no-op; clears the spinner state.
    pub fn cancel_pr_open(&mut self) -> bool {
        if self.pr_open_state.is_none() {
            return false;
        }
        self.pr_open_state = None;
        self.pr_open_rx = None;
        self.set_message("PR open cancelled".to_string());
        true
    }

    /// Re-fetch remote review threads for the currently open PR. Called
    /// from `:e` so users can pull the latest discussions without
    /// reopening the PR. No-op outside PR mode.
    pub fn refetch_pr_threads(&mut self) {
        let local_checkout = self
            .forge_backend
            .as_deref()
            .and_then(|b| b.local_checkout_path());
        let Some(details) = self.open_pr_details() else {
            return;
        };
        self.spawn_pr_threads_fetch(&details, local_checkout);
    }

    /// The open PR's details as far as a backend call needs them, rebuilt from
    /// the diff source. `None` outside PR mode.
    fn open_pr_details(&self) -> Option<crate::forge::traits::PullRequestDetails> {
        match &self.diff_source {
            DiffSource::PullRequest(pr) => Some(crate::forge::traits::PullRequestDetails {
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
                closed: pr.closed,
                merged_at: None,
                diff_start_sha: None,
            }),
            _ => None,
        }
    }

    /// The draft comment under the cursor that the open forge lets its author
    /// delete: the comment's id, when the cursor is on a remote draft and the
    /// backend can remove it.
    pub fn deletable_remote_draft_at_cursor(&self) -> Option<String> {
        if !self.forge_backend.as_deref()?.can_delete_draft_comments() {
            return None;
        }
        let Some(AnnotatedLine::RemoteThreadLine {
            thread_idx,
            comment_idx,
        }) = self.line_annotations.get(self.diff_state.cursor_line)
        else {
            return None;
        };
        self.forge_review_threads
            .get(*thread_idx)?
            .comments
            .get(*comment_idx)
            .filter(|comment| comment.is_draft)
            .map(|comment| comment.id.clone())
    }

    /// `dd` on a remote draft: ask before deleting it, since the forge keeps
    /// no copy. Returns false when the cursor is not on a deletable draft.
    pub fn begin_remote_draft_delete(&mut self) -> bool {
        if self.pr_draft_delete_rx.is_some() {
            self.set_message("A draft deletion is already in progress");
            return true;
        }
        let Some(comment_id) = self.deletable_remote_draft_at_cursor() else {
            return false;
        };
        self.pending_draft_delete = Some(comment_id);
        self.enter_confirm_mode(ConfirmAction::DeleteRemoteDraft);
        true
    }

    /// Answer to the confirmation: delete the draft on the forge in the
    /// background. The local copy is never edited; the threads are fetched
    /// again once the forge has answered.
    pub fn spawn_remote_draft_delete(&mut self) {
        let Some(comment_id) = self.pending_draft_delete.take() else {
            return;
        };
        let Some(details) = self.open_pr_details() else {
            return;
        };
        let local_checkout = self
            .forge_backend
            .as_deref()
            .and_then(|b| b.local_checkout_path());
        let (tx, rx) = std::sync::mpsc::channel();
        self.pr_draft_delete_rx = Some(rx);
        self.set_message("Deleting draft comment…");

        let forge_options = self.forge_backend_options;
        std::thread::spawn(move || {
            let backend = crate::forge::create_forge_backend(
                &details.repository,
                local_checkout,
                forge_options,
            );
            let result = backend
                .delete_draft_comment(&details, &comment_id)
                .map_err(|e| e.to_string());
            let _ = tx.send(PrDraftDeleteEvent::Done {
                repository: details.repository,
                pr_number: details.number,
                head_sha: details.head_sha,
                result,
            });
        });
    }

    /// Apply the result of a background draft deletion. A result for a PR the
    /// user has since left is dropped.
    pub fn poll_pr_draft_delete_events(&mut self) {
        let Some(rx) = self.pr_draft_delete_rx.as_ref() else {
            return;
        };
        let PrDraftDeleteEvent::Done {
            repository,
            pr_number,
            head_sha,
            result,
        } = match rx.try_recv() {
            Ok(event) => event,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.pr_draft_delete_rx = None;
                return;
            }
        };
        self.pr_draft_delete_rx = None;
        let still_open = matches!(
            &self.diff_source,
            DiffSource::PullRequest(pr)
                if pr.key.repository == repository
                    && pr.key.number == pr_number
                    && pr.key.head_sha == head_sha
        );
        if !still_open {
            return;
        }
        match result {
            Ok(()) => {
                self.set_message("Draft comment deleted");
                self.refetch_pr_threads();
            }
            Err(e) => self.set_warning(format!("Failed to delete draft comment: {e}")),
        }
    }

    /// `:ready` (`draft == false`) or `:draft` (`draft == true`): ask before
    /// changing the open PR's draft state, since marking ready notifies
    /// reviewers.
    pub fn begin_set_draft_state(&mut self, draft: bool) {
        let command = if draft { ":draft" } else { ":ready" };
        let DiffSource::PullRequest(pr) = &self.diff_source else {
            self.set_warning(format!("{command} only applies in PR mode"));
            return;
        };
        if let Some(reason) = pr.read_only_reason() {
            self.set_warning(format!("Cannot change draft state: PR is {reason}"));
            return;
        }
        if self.pr_draft_state_rx.is_some() {
            self.set_message("A draft-state change is already in progress");
            return;
        }
        let supported = self
            .forge_backend
            .as_deref()
            .is_some_and(|b| b.can_set_draft_state());
        if !supported {
            self.set_warning(format!(
                "{command} is not supported for {}",
                self.forge_display_name()
            ));
            return;
        }
        if self
            .pr_info
            .as_ref()
            .is_some_and(|info| info.details.is_draft == draft)
        {
            self.set_message(if draft {
                "PR is already a draft"
            } else {
                "PR is already ready for review"
            });
            return;
        }
        self.pending_draft_state = Some(draft);
        self.enter_confirm_mode(if draft {
            ConfirmAction::MarkDraft
        } else {
            ConfirmAction::MarkReady
        });
    }

    /// Answer to the `:ready` / `:draft` confirmation: change the draft state
    /// on the forge in the background.
    pub fn spawn_set_draft_state(&mut self) {
        let Some(draft) = self.pending_draft_state.take() else {
            return;
        };
        let Some(details) = self.open_pr_details() else {
            return;
        };
        let local_checkout = self
            .forge_backend
            .as_deref()
            .and_then(|b| b.local_checkout_path());
        let (tx, rx) = std::sync::mpsc::channel();
        self.pr_draft_state_rx = Some(rx);
        self.set_message(if draft {
            "Converting PR to draft…"
        } else {
            "Marking PR ready for review…"
        });

        let forge_options = self.forge_backend_options;
        std::thread::spawn(move || {
            let backend = crate::forge::create_forge_backend(
                &details.repository,
                local_checkout,
                forge_options,
            );
            let result = backend
                .set_draft_state(&details, draft)
                .map_err(|e| e.to_string());
            let _ = tx.send(PrDraftStateEvent::Done {
                repository: details.repository,
                pr_number: details.number,
                draft,
                result,
            });
        });
    }

    /// Apply the result of a background draft-state change. The PR list row
    /// is updated even when the user has since left the PR; the open PR's
    /// metadata and status message only when it is still on screen.
    pub fn poll_pr_draft_state_events(&mut self) {
        let Some(rx) = self.pr_draft_state_rx.as_ref() else {
            return;
        };
        let PrDraftStateEvent::Done {
            repository,
            pr_number,
            draft,
            result,
        } = match rx.try_recv() {
            Ok(event) => event,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.pr_draft_state_rx = None;
                return;
            }
        };
        self.pr_draft_state_rx = None;
        // Draft state belongs to the PR, not a head, so a reload to a new
        // head in the meantime still gets the result.
        let still_open = matches!(
            &self.diff_source,
            DiffSource::PullRequest(pr)
                if pr.key.repository == repository && pr.key.number == pr_number
        );
        match result {
            Ok(new_title) => {
                if let crate::forge::selector::PullRequestsTab::Loaded { rows, .. } =
                    &mut self.pr_tab
                {
                    for row in rows
                        .iter_mut()
                        .filter(|row| row.repository == repository && row.number == pr_number)
                    {
                        row.is_draft = draft;
                        if let Some(title) = &new_title {
                            row.title.clone_from(title);
                        }
                    }
                }
                if !still_open {
                    return;
                }
                if let Some(info) = self.pr_info.as_mut() {
                    info.details.is_draft = draft;
                    if let Some(title) = &new_title {
                        info.details.title.clone_from(title);
                    }
                }
                if let (DiffSource::PullRequest(pr), Some(title)) =
                    (&mut self.diff_source, new_title)
                {
                    pr.title = title;
                }
                self.rebuild_annotations();
                self.set_message(if draft {
                    format!("PR #{pr_number} converted to draft")
                } else {
                    format!("PR #{pr_number} marked ready for review")
                });
            }
            Err(e) if still_open => {
                let action = if draft {
                    "convert PR to draft"
                } else {
                    "mark PR ready for review"
                };
                self.set_error(format!("Failed to {action}: {e}"));
            }
            Err(_) => {}
        }
    }

    /// `:merge` (`force == false`) or `:merge force`: ask before merging the
    /// open PR, since a merge cannot be undone from tuicr.
    pub fn begin_merge(&mut self, force: bool) {
        let DiffSource::PullRequest(pr) = &self.diff_source else {
            self.set_warning(":merge only applies in PR mode");
            return;
        };
        if let Some(reason) = pr.read_only_reason() {
            self.set_message(format!("PR is {reason}"));
            return;
        }
        if self.pr_merge_rx.is_some() {
            self.set_message("A merge is already in progress");
            return;
        }
        let supported = self
            .forge_backend
            .as_deref()
            .is_some_and(|b| b.can_merge_pull_request());
        if !supported {
            self.set_warning(format!(
                ":merge is not supported for {}",
                self.forge_display_name()
            ));
            return;
        }
        self.enter_confirm_mode(if force {
            ConfirmAction::MergePrForce
        } else {
            ConfirmAction::MergePr
        });
    }

    /// Answer to the `:merge` confirmation: merge on the forge in the
    /// background. The forge refuses when the head moved since it was loaded.
    pub fn spawn_merge(&mut self, force: bool) {
        let Some(details) = self.open_pr_details() else {
            return;
        };
        let local_checkout = self
            .forge_backend
            .as_deref()
            .and_then(|b| b.local_checkout_path());
        let (tx, rx) = std::sync::mpsc::channel();
        self.pr_merge_rx = Some(rx);
        self.set_message("Merging PR…");

        let forge_options = self.forge_backend_options;
        std::thread::spawn(move || {
            let backend = crate::forge::create_forge_backend(
                &details.repository,
                local_checkout,
                forge_options,
            );
            let result = backend
                .merge_pull_request(&details, force)
                .map_err(|e| e.to_string());
            let _ = tx.send(PrMergeEvent::Done {
                repository: details.repository,
                pr_number: details.number,
                head_sha: details.head_sha,
                result,
            });
        });
    }

    /// Apply the result of a background merge. Only a result for the PR (and
    /// head) still on screen touches it; the PR list drops a merged row
    /// regardless.
    pub fn poll_pr_merge_events(&mut self) {
        let Some(rx) = self.pr_merge_rx.as_ref() else {
            return;
        };
        let PrMergeEvent::Done {
            repository,
            pr_number,
            head_sha,
            result,
        } = match rx.try_recv() {
            Ok(event) => event,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.pr_merge_rx = None;
                return;
            }
        };
        self.pr_merge_rx = None;
        if result.is_ok()
            && let crate::forge::selector::PullRequestsTab::Loaded { rows, .. } = &mut self.pr_tab
        {
            rows.retain(|row| !(row.repository == repository && row.number == pr_number));
        }
        let still_open = matches!(
            &self.diff_source,
            DiffSource::PullRequest(pr)
                if pr.key.repository == repository
                    && pr.key.number == pr_number
                    && pr.key.head_sha == head_sha
        );
        if !still_open {
            return;
        }
        match result {
            Ok(()) => {
                if let Some(info) = self.pr_info.as_mut() {
                    info.details.state = "MERGED".to_string();
                    info.details.merged_at = Some(chrono::Utc::now());
                }
                if let DiffSource::PullRequest(pr) = &mut self.diff_source {
                    pr.state = "MERGED".to_string();
                    pr.merged = true;
                }
                self.rebuild_annotations();
                self.set_message(format!("PR #{pr_number} merged"));
            }
            Err(e) => self.set_error(format!("Failed to merge PR: {e}")),
        }
    }

    /// Open a PR using the provided forge backend, synchronously. Exists
    /// as a seam for tests that want to drive the open without spinning
    /// up a background thread + mpsc round-trip. Production paths go
    /// through `spawn_pr_open` (selector) or `new_from_pr_target` (CLI).
    ///
    /// Synchronously fetches `list_review_threads` from the same backend
    /// and applies it before returning. This is the convenient seam for
    /// integration tests; the production async path uses
    /// `spawn_pr_threads_fetch` instead.
    #[allow(dead_code)]
    pub fn open_pr_with_backend(
        &mut self,
        summary: &crate::forge::traits::PullRequestSummary,
        backend: Box<dyn ForgeBackend + Sync>,
        local_checkout: Option<std::path::PathBuf>,
    ) -> Result<()> {
        use crate::forge::pr_open::open_pull_request;
        use crate::forge::traits::PullRequestTarget;

        let target = PullRequestTarget::with_repository(
            summary.repository.clone(),
            summary.number,
            summary.number.to_string(),
        );
        let mut opened = open_pull_request(backend.as_ref(), target, local_checkout.as_deref())?;
        self.seed_configured_visibility(&mut opened.session);
        let opened = Self::opened_pr_with_persisted_session(opened)?;
        // Sync thread + summary fetch — tests assert on
        // `app.forge_review_threads`/`forge_review_summaries` immediately
        // after this returns.
        let threads = backend.list_review_threads(&opened.details);
        let summaries = backend.list_review_summaries(&opened.details);
        self.enter_pr_diff_mode(backend, opened)?;
        // Match the async path: a failed fetch leaves the remote lists empty
        // and must not prune locked comments, whose remote copies were not
        // loaded.
        let mut fetched = true;
        match threads {
            Ok(t) => self.forge_review_threads = crate::forge::remote_comments::dedupe_threads(t),
            Err(e) => {
                self.forge_review_threads = Vec::new();
                self.set_warning(format!("Failed to load remote comments: {e}"));
                fetched = false;
            }
        }
        match summaries {
            Ok(s) => self.forge_review_summaries = s,
            Err(e) => {
                self.forge_review_summaries = Vec::new();
                if fetched {
                    self.set_warning(format!("Failed to load remote reviews: {e}"));
                }
                fetched = false;
            }
        }
        if fetched {
            self.prune_locked_comments();
        }
        self.rebuild_annotations();
        Ok(())
    }

    pub fn begin_pr_filter(&mut self) {
        if !self.pr_tab.is_loaded() {
            return;
        }
        // Seed the draft from the current applied filter so the user can
        // refine it. Starting from empty is also reasonable; preserving the
        // current filter feels less surprising when re-opening.
        let current = match &self.pr_tab {
            PullRequestsTab::Loaded { filter, .. } => filter.clone(),
            _ => String::new(),
        };
        self.pr_filter_draft = Some(current);
    }

    pub fn commit_pr_filter(&mut self) {
        if let Some(draft) = self.pr_filter_draft.take() {
            self.pr_tab.set_filter(draft);
        }
    }

    pub fn cancel_pr_filter(&mut self) {
        self.pr_filter_draft = None;
    }

    pub fn pr_filter_insert_char(&mut self, ch: char) {
        if let Some(draft) = self.pr_filter_draft.as_mut() {
            draft.push(ch);
        }
    }

    pub fn pr_filter_delete_char(&mut self) {
        if let Some(draft) = self.pr_filter_draft.as_mut() {
            draft.pop();
        }
    }

    pub fn pr_filter_clear(&mut self) {
        if let Some(draft) = self.pr_filter_draft.as_mut() {
            draft.clear();
        }
    }

    pub fn pr_filter_editing(&self) -> bool {
        self.pr_filter_draft.is_some()
    }
}

#[cfg(test)]
thread_local! {
    static SUPPRESS_PR_BG_SPAWNS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static PARKED_PR_LOAD_TX: std::cell::RefCell<Vec<std::sync::mpsc::Sender<PrLoadEvent>>> =
        const { std::cell::RefCell::new(Vec::new()) };
    static PARKED_PR_OPEN_TX: std::cell::RefCell<Vec<std::sync::mpsc::Sender<PrOpenEvent>>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

#[cfg(test)]
fn pr_bg_spawn_suppressed() -> bool {
    SUPPRESS_PR_BG_SPAWNS.with(std::cell::Cell::get)
}

#[cfg(test)]
fn park_test_pr_load_tx(tx: std::sync::mpsc::Sender<PrLoadEvent>) {
    PARKED_PR_LOAD_TX.with(|v| v.borrow_mut().push(tx));
}

#[cfg(test)]
fn park_test_pr_open_tx(tx: std::sync::mpsc::Sender<PrOpenEvent>) {
    PARKED_PR_OPEN_TX.with(|v| v.borrow_mut().push(tx));
}

#[cfg(test)]
pub(in crate::app) struct SuppressPrBackgroundSpawns {
    prev: bool,
}

#[cfg(test)]
impl SuppressPrBackgroundSpawns {
    pub(in crate::app) fn new() -> Self {
        let prev = SUPPRESS_PR_BG_SPAWNS.with(|c| c.replace(true));
        Self { prev }
    }
}

#[cfg(test)]
impl Drop for SuppressPrBackgroundSpawns {
    fn drop(&mut self) {
        SUPPRESS_PR_BG_SPAWNS.with(|c| c.set(self.prev));
        if !self.prev {
            PARKED_PR_LOAD_TX.with(|v| v.borrow_mut().clear());
            PARKED_PR_OPEN_TX.with(|v| v.borrow_mut().clear());
        }
    }
}
