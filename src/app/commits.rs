use super::*;
use crate::review_store::DeleteOutcome;

impl App {
    /// The commit-selection range a fresh multi-commit review opens with,
    /// honoring the `initial_commit_selection` config. `review_commits` is stored
    /// newest-first, so the oldest commit is the last index — that stays true
    /// regardless of the `commit_order` display setting (which is presentation
    /// only). Returns `None` for an empty list.
    pub(in crate::app) fn initial_commit_range(
        start: CommitSelectionStart,
        n: usize,
    ) -> Option<(usize, usize)> {
        match (start, n) {
            (_, 0) => None,
            (CommitSelectionStart::Oldest, n) => Some((n - 1, n - 1)),
            (CommitSelectionStart::All, n) => Some((0, n - 1)),
        }
    }

    pub(in crate::app) fn is_strict_commit_selection(
        range: Option<(usize, usize)>,
        total: usize,
    ) -> bool {
        range.is_some_and(|(start, end)| {
            total > 0 && start <= end && end < total && (start > 0 || end + 1 < total)
        })
    }

    pub(in crate::app) fn apply_pr_commit_selector(
        &mut self,
        commits: Vec<crate::forge::traits::PullRequestCommit>,
        review_metadata: crate::forge::traits::PullRequestReviewMetadata,
    ) -> Option<String> {
        self.pr_last_reviewed_commit_index = None;
        if commits.len() <= 1 {
            // A lone commit gets no selector, but it stays on the review so
            // the diff can open with its message, as a local single-commit
            // review does.
            self.review_commits = commits.iter().map(pr_commit_to_commit_info).collect();
            self.pr_commits = commits;
            return None;
        }

        let since_last_review = commits_since_last_review_selection(&commits, &review_metadata);
        self.set_pr_last_reviewed_commit_from_metadata(&commits, &review_metadata);

        self.pr_commits = commits.clone();
        let mapped: Vec<CommitInfo> = commits.iter().map(pr_commit_to_commit_info).collect();
        self.range_diff_files = Some(self.diff_files.clone());
        self.commit_list = mapped.clone();
        self.commit_list_cursor = 0;
        self.commit_list_scroll_offset = 0;
        self.visible_commit_count = mapped.len();
        self.has_more_commit = false;
        self.show_commit_selector = self.show_commits_on_open;
        if !self.show_commit_selector && self.focused_panel == FocusedPanel::CommitSelector {
            self.focused_panel = FocusedPanel::Diff;
        }

        let mut range = (0, mapped.len() - 1);
        let mut auto_scoped_since_last_review = false;
        let mut since_last_review_message = None;
        // Restore any persisted range scoped to this head SHA. If the
        // restored range exceeds the current commit count (e.g., the PR
        // was rebased), fall back to "all". A valid persisted range wins over
        // both the `initial_commit_selection = oldest` opt-in and the
        // since-last-review auto-scoping; `oldest` in turn takes precedence
        // over since-last-review.
        if let Some(persisted) = self.session.commit_selection_range
            && persisted.1 < mapped.len()
            && persisted.0 <= persisted.1
        {
            range = persisted;
        } else if self.commit_selection_start == CommitSelectionStart::Oldest {
            if let Some(oldest) =
                Self::initial_commit_range(CommitSelectionStart::Oldest, mapped.len())
            {
                range = oldest;
            }
        } else if self.session.commit_selection_range.is_none()
            && let Some(selection) = since_last_review.as_ref()
        {
            if let Some(selected_range) = selection.range {
                range = selected_range;
                auto_scoped_since_last_review = true;
            }
            since_last_review_message = Some(selection.message.clone());
        }

        self.commit_selection_range = Some(range);
        self.review_commits = mapped;

        if let Some(mut message) = since_last_review_message {
            if auto_scoped_since_last_review {
                if Self::is_strict_commit_selection(Some(range), self.pr_commits.len()) {
                    self.focused_panel = FocusedPanel::CommitSelector;
                    self.commit_list_cursor = self.pr_commits.len().saturating_sub(1);
                    self.commit_list_scroll_offset = self.commit_list_cursor.saturating_sub(5);
                }
                let select = self.keymap.try_label(
                    crate::input::KeyContext::Commits,
                    &[crate::input::Action::Select],
                    self.leader_key,
                );
                if let Some(key) = select {
                    message.push_str(&format!(" — press {key} to see all"));
                }
            }
            return Some(message);
        }
        None
    }

    pub fn commit_list_idx_at_screen_row(&self, screen_row: u16) -> Option<usize> {
        let inner = self.commit_list_inner_area?;
        if screen_row < inner.y || screen_row >= inner.y + inner.height {
            return None;
        }
        let rel = (screen_row - inner.y) as usize;
        // Display row: the scroll offset is kept in display space for the
        // inline pane (see the renderer), so this is the on-screen row index.
        let display_idx = self.commit_list_scroll_offset + rel;
        match self.input_mode {
            InputMode::CommitSelect => {
                let total = self.visible_commit_count + usize::from(self.can_show_more_commits());
                (display_idx < total).then_some(display_idx)
            }
            // Inline commit selector: map the display row back to a data index
            // into `review_commits` (newest-first storage) for ascending order.
            _ => {
                let total = self.review_commits.len();
                (display_idx < total).then_some(self.commit_data_index(display_idx))
            }
        }
    }

    /// Whether the inline commit selector renders oldest-first. Presentation
    /// only — `review_commits` is always stored newest-first.
    pub fn commits_ascending(&self) -> bool {
        matches!(self.commit_order, CommitOrder::Ascending)
    }

    /// Convert between a data index into `review_commits` and its on-screen
    /// display row (and back — the mapping is its own inverse). Identity in
    /// descending order; mirrored (`n-1-i`) in ascending order.
    pub fn commit_data_index(&self, index: usize) -> usize {
        let n = self.review_commits.len();
        if self.commits_ascending() && n > 0 {
            n - 1 - index.min(n - 1)
        } else {
            index
        }
    }

    /// Status-bar description of the current inline commit selection, or `None`
    /// when the whole range is selected (the caller shows the plain total).
    /// A single selected commit reports its 1-based display position — so the
    /// value changes as `(` / `)` cycle — while a multi-commit subrange reports
    /// the selected count.
    pub fn commit_selection_summary(&self) -> Option<String> {
        let total = self.review_commits.len();
        let (start, end) = self.commit_selection_range?;
        let selected = end.saturating_sub(start) + 1;
        if total <= 1 || selected >= total {
            return None;
        }
        if start == end {
            Some(format!(
                "commit {}/{}",
                self.commit_data_index(start) + 1,
                total
            ))
        } else {
            Some(format!("{selected} of {total} commits"))
        }
    }

    /// Open the review target selector on a specific tab.
    ///
    /// `Local` loads the recent-commits list (same as the historical commit
    /// selector). `PullRequests` switches the tab; the actual fetch is
    /// triggered lazily through `on_target_tab_entered`.
    pub fn enter_target_selector(&mut self, initial_tab: TargetTab) -> Result<()> {
        self.with_local_vcs(|app| app.enter_target_selector_inner(initial_tab))
    }

    fn enter_target_selector_inner(&mut self, initial_tab: TargetTab) -> Result<()> {
        let opened_from_selector = self.input_mode == InputMode::CommitSelect
            || (self.input_mode == InputMode::Command
                && self.command_return_mode == InputMode::CommitSelect);
        if !opened_from_selector {
            self.selector_opened_from_review = true;
        }

        // Save inline selection state if we have review commits
        if !self.review_commits.is_empty() {
            self.saved_inline_selection = self.commit_selection_range;
        }

        let highlighter = self.theme.syntax_highlighter();
        let change_status = Self::get_change_status_with_ignore(
            self.vcs.as_ref(),
            self.ignore_repo_root(),
            highlighter,
            self.path_filter.as_deref(),
        )?;
        let has_staged_changes = change_status.staged;
        let has_unstaged_changes = change_status.unstaged;

        let commits = self.vcs.get_recent_commits(0, VISIBLE_COMMIT_COUNT)?;
        let no_local_targets = commits.is_empty() && !has_staged_changes && !has_unstaged_changes;
        // Allow opening the selector on the Pull Requests or Sessions tab even
        // when there are no local commits or changes — that tab is the user's
        // reason for being here.
        if no_local_targets && initial_tab == TargetTab::Local {
            self.set_message("No commits or staged/unstaged changes found");
            return Ok(());
        }

        // Check if there might be more commits
        self.has_more_commit = commits.len() >= VISIBLE_COMMIT_COUNT;
        self.commit_list = commits;
        let rows = Self::worktree_row_status(self.vcs.working_copy_model(), change_status);
        if rows.staged {
            self.commit_list.insert(0, Self::staged_commit_entry());
        }
        if rows.unstaged {
            self.commit_list.insert(0, Self::unstaged_commit_entry());
        }
        self.commit_list_cursor = Self::initial_selector_cursor(&self.commit_list, change_status);
        self.worktree_status = Some(change_status);
        self.commit_list_scroll_offset = 0;
        self.commit_selection_range = None;
        self.visible_commit_count = self.commit_list.len();
        self.input_mode = InputMode::CommitSelect;

        // Reset the PR tab to Idle each time the selector is opened so the
        // fetch happens lazily on first visit.
        self.pr_tab = PullRequestsTab::new(self.forge_repository.clone());
        self.pr_filter_draft = None;
        self.pr_load_rx = None;

        // Reset the Sessions tab too, so a resumed review's own session shows
        // up in the listing rather than a stale snapshot.
        self.sessions_tab = crate::app::sessions_tab::SessionsTab::default();

        self.target_tab = initial_tab;
        match initial_tab {
            TargetTab::PullRequests => self.on_target_tab_entered(),
            TargetTab::Sessions => self.load_sessions_tab(),
            TargetTab::Local => {}
        }
        Ok(())
    }

    pub fn exit_commit_select_mode(&mut self) -> Result<()> {
        self.input_mode = InputMode::Normal;
        self.selector_opened_from_review = false;

        // If we have review commits, restore the inline selector state
        if !self.review_commits.is_empty() {
            self.commit_list = self.review_commits.clone();
            self.commit_selection_range = self.saved_inline_selection;
            self.commit_list_cursor = 0;
            self.commit_list_scroll_offset = 0;
            self.visible_commit_count = self.review_commits.len();
            self.has_more_commit = false;
            self.saved_inline_selection = None;

            // Reload diff for the restored selection
            if self.commit_selection_range.is_some() {
                self.reload_inline_selection_for_source()?;
            }
            return Ok(());
        }

        // If we were viewing commits, try to go back to working tree
        if matches!(
            self.diff_source,
            DiffSource::CommitRange(_) | DiffSource::StagedUnstagedAndCommits(_)
        ) {
            let highlighter = self.theme.syntax_highlighter();
            match Self::get_working_tree_diff_with_ignore(
                self.vcs.as_ref(),
                self.ignore_repo_root(),
                highlighter,
                self.diff_load_options(),
            ) {
                Ok(diff_files) => {
                    self.diff_files = diff_files;
                    self.diff_source = DiffSource::StagedAndUnstaged;
                    self.revision_review = None;

                    // Update session for new files
                    for file in &self.diff_files {
                        self.session.add_diff_file(file);
                    }

                    self.sort_files_by_directory(true);
                    self.expand_all_dirs();
                    self.rebuild_annotations();
                }
                Err(_) => {
                    self.set_message("No staged or unstaged changes");
                }
            }
        }

        Ok(())
    }

    /// Switch to the next/previous tab in the review target selector.
    /// Triggers the lazy PR fetch the first time the PR tab is entered, and
    /// lists persisted sessions on entry to the Sessions tab.
    pub fn cycle_target_tab(&mut self, forward: bool) {
        let next = match (self.target_tab, forward) {
            (TargetTab::Local, true) => TargetTab::PullRequests,
            (TargetTab::PullRequests, true) => TargetTab::Sessions,
            (TargetTab::Sessions, true) => TargetTab::Local,
            (TargetTab::Local, false) => TargetTab::Sessions,
            (TargetTab::Sessions, false) => TargetTab::PullRequests,
            (TargetTab::PullRequests, false) => TargetTab::Local,
        };
        self.target_tab = next;
        match next {
            TargetTab::PullRequests => self.on_target_tab_entered(),
            TargetTab::Sessions => {
                // Leaving the PR tab: drop any half-typed filter draft.
                self.pr_filter_draft = None;
                self.load_sessions_tab();
            }
            TargetTab::Local => {
                // Returning to Local: clear any half-typed PR filter draft.
                self.pr_filter_draft = None;
            }
        }
    }

    /// Entry-point hook called when the PR tab becomes visible.
    /// Triggers the first network call lazily.
    fn on_target_tab_entered(&mut self) {
        if let Some((repo, scope)) = self.pr_tab.start_initial_load() {
            let override_repo = self.repo_url_override.clone();
            let skip_resolution = self.canonical_resolved;
            self.spawn_pr_initial_load(repo, override_repo, skip_resolution, scope);
        }
    }

    /// Resolve a session's stored commit ids to [`CommitInfo`] rows in the
    /// same order, which the range loaders require to be oldest-first.
    ///
    /// `ReviewSession::commit_range` is written oldest-first by
    /// `confirm_commit_selection_inner` (it reverses the newest-first display
    /// list), and `commit_list_range_trees` reads `[0]` as the oldest and
    /// `last()` as the newest. So the stored order is already the order the
    /// loaders want and must be passed through unchanged — reversing it here
    /// inverts the diff, turning added lines into deletions.
    ///
    /// Resolution is by direct id lookup, not a history walk: a saved range can
    /// sit on another branch or far past any page of recent commits, and those
    /// commits are still addressable. `None` means at least one id no longer
    /// resolves — amended or rebased since the session was written — which the
    /// caller reports rather than loading a partial range.
    fn resolve_session_commits(&self, ids: &[String]) -> Result<Option<Vec<CommitInfo>>> {
        let resolved = match self.vcs.get_commits_info(ids) {
            Ok(resolved) => resolved,
            // Backends report an unknown id as a command error; that is the
            // "no longer reachable" case, not a failure to surface.
            Err(TuicrError::VcsCommand(_)) => return Ok(None),
            Err(e) => return Err(e),
        };
        if resolved.len() != ids.len() {
            return Ok(None);
        }
        Ok(Some(resolved))
    }

    /// List persisted sessions for this checkout. Synchronous: this reads the
    /// review manifest, so there is no network call to defer.
    ///
    /// Sessions with neither comments nor reviewed state are hidden because
    /// they hold no review progress to resume. A clean quit removes them
    /// (`delete_session_if_empty`); a crash can leave one behind. `a` on the
    /// tab unhides them so they can be cleaned up with `dd`.
    pub fn load_sessions_tab(&mut self) {
        // PR mode swaps `vcs_info` for a synthetic `forge:` root; the checkout
        // is what scopes local sessions.
        let root = self
            .local_repo_root
            .clone()
            .unwrap_or_else(|| self.vcs_info.root_path.clone());
        let store = crate::review_store::ReviewStore::new();
        let show_empty = self.sessions_tab.show_empty();
        let mut result = store
            .list_sessions_for_repo(&root)
            .map(|sessions| {
                sessions
                    .into_iter()
                    .filter(|s| show_empty || Self::is_resumable(s))
                    .collect::<Vec<_>>()
            })
            .map_err(|e| e.to_string());

        // A fork's `origin` coordinate does not match PR sessions saved against
        // the upstream repo, so listing by checkout alone hides them. Add the
        // sessions for the forge repository this checkout reviews against: the
        // canonical parent, or whatever `--repo-url` named.
        if let (Ok(sessions), Some(forge)) = (&mut result, self.forge_repository.clone()) {
            let coordinate = format!("{}/{}", forge.owner, forge.name);
            if let Ok(forge_sessions) = store.list_sessions_for_repo(Path::new(&coordinate)) {
                for session in forge_sessions {
                    let listed = sessions
                        .iter()
                        .any(|s| s.session_ref.path() == session.session_ref.path());
                    if !listed && (show_empty || Self::is_resumable(&session)) {
                        sessions.push(session);
                    }
                }
                sessions.sort_by_key(|s| std::cmp::Reverse(s.updated_at));
            }
        }

        self.sessions_tab
            .set_scope(Self::checkout_display_name(&root));
        self.sessions_tab.apply_load(result);
    }

    /// Whether a listed session holds review progress worth resuming.
    pub(in crate::app) fn is_resumable(summary: &crate::review_store::SessionSummary) -> bool {
        summary.comment_count > 0 || summary.reviewed_count > 0 || summary.has_review_marks
    }

    /// `owner/repo` for a checkout, falling back to the directory name when it
    /// has no origin remote. Resolved once per listing: it reaches git2
    /// repository discovery, so it must stay out of the render path.
    fn checkout_display_name(root: &Path) -> String {
        crate::slug::RepoCoordinate::from_repo_path(root)
            .map(|coordinate| match coordinate.owner {
                Some(owner) => format!("{owner}/{}", coordinate.repo),
                None => coordinate.repo,
            })
            .or_else(|| {
                root.file_name()
                    .map(|name| name.to_string_lossy().into_owned())
            })
            .unwrap_or_else(|| root.display().to_string())
    }

    /// Toggle whether empty sessions are listed, then reload.
    ///
    /// The filter is applied while rows are gathered rather than at render
    /// time, so revealing them needs a fresh listing.
    pub fn sessions_tab_toggle_show_empty(&mut self) {
        self.sessions_tab.toggle_show_empty();
        self.load_sessions_tab();
    }

    /// Delete the session under the cursor. Called after the confirm dialog,
    /// never straight from the keypress.
    pub fn sessions_tab_delete_selected(&mut self) {
        let index = self.sessions_tab.cursor();
        let Some(summary) = self.sessions_tab.cursor_session() else {
            return;
        };
        let session_ref = summary.session_ref.clone();
        let slug = summary.slug.clone();
        // The store re-checks whether another tuicr has the session open at
        // delete time; the row's `active` flag dates from the listing. This
        // process may hold the session itself, so ask for a delete that
        // ignores its own registration, then drop the in-memory review.
        let deleting_current = self.session_path.as_deref().is_some_and(|tracked| {
            crate::persistence::storage::normalize_path_for_comparison(tracked)
                == crate::persistence::storage::normalize_path_for_comparison(session_ref.path())
        });
        let outcome = match crate::review_store::ReviewStore::new().delete_open_review(&session_ref)
        {
            Ok(outcome) => outcome,
            Err(e) => {
                self.set_error(format!("Failed to delete review: {e}"));
                return;
            }
        };
        match outcome {
            // An open session would be rewritten by the TUI holding it, so
            // the file would come back moments after being deleted.
            DeleteOutcome::Active => {
                self.set_message("That review is open in another tuicr — close it first");
                return;
            }
            DeleteOutcome::Deleted => {
                if deleting_current {
                    self.forget_deleted_session(session_ref.path());
                }
                self.set_message(format!("Deleted review {slug}"));
            }
            // Already gone on disk: the store pruned its manifest entry, so
            // just drop the stale row rather than report an error.
            DeleteOutcome::Missing => {
                if deleting_current {
                    self.forget_deleted_session(session_ref.path());
                }
            }
        }
        self.sessions_tab.remove_row(index);
        self.sessions_tab
            .ensure_cursor_visible(self.sessions_list_viewport_height);
    }

    pub fn sessions_tab_cursor_up(&mut self) {
        self.sessions_tab.cursor_up();
        let height = self.sessions_list_viewport_height;
        self.sessions_tab.ensure_cursor_visible(height);
    }

    pub fn sessions_tab_cursor_down(&mut self) {
        self.sessions_tab.cursor_down();
        let height = self.sessions_list_viewport_height;
        self.sessions_tab.ensure_cursor_visible(height);
    }

    /// Open the session under the cursor with its stored `diff_source` and
    /// `commit_range`, which is what the user would otherwise have to retype as
    /// `-r` / `-w` flags.
    pub fn sessions_tab_select(&mut self) -> Result<()> {
        self.with_local_vcs(Self::sessions_tab_select_inner)
    }

    fn sessions_tab_select_inner(&mut self) -> Result<()> {
        let Some(summary) = self.sessions_tab.cursor_session().cloned() else {
            return Ok(());
        };

        // The loaders save the outgoing session only once the switch is going
        // ahead, so a failed or empty resume leaves the review on screen alone.
        let session = match crate::persistence::storage::load_session(summary.session_ref.path()) {
            Ok(session) => session,
            Err(e) => {
                self.set_error(format!("Failed to load session: {e}"));
                return Ok(());
            }
        };

        let loaded = match session.diff_source {
            SessionDiffSource::CommitRange => {
                let Some(commits) = self.session_range_commits(&session)? else {
                    return Ok(());
                };
                let ordered_ids = commits.iter().map(|c| c.id.clone()).collect();
                self.load_commit_range_selection(ordered_ids, commits)
            }
            SessionDiffSource::WorkingTree => self.load_working_tree_selection(),
            SessionDiffSource::Unstaged => self.load_unstaged_selection(false),
            SessionDiffSource::Staged => self.load_staged_selection(false),
            SessionDiffSource::StagedAndUnstaged => self.load_staged_and_unstaged_selection(false),
            SessionDiffSource::WorkingTreeAndCommits
            | SessionDiffSource::StagedUnstagedAndCommits => {
                let Some(commits) = self.session_range_commits(&session)? else {
                    return Ok(());
                };
                let ordered_ids = commits.iter().map(|c| c.id.clone()).collect();
                // The selector rows are not part of the stored range. Restore
                // them, oldest-first like the commits, so they end up on top.
                let mut commits = commits;
                let highlighter = self.theme.syntax_highlighter();
                let change_status = Self::get_change_status_with_ignore(
                    self.vcs.as_ref(),
                    self.ignore_repo_root(),
                    highlighter,
                    self.path_filter.as_deref(),
                )?;
                self.worktree_status = Some(change_status);
                let rows = Self::worktree_row_status(self.vcs.working_copy_model(), change_status);
                if rows.staged {
                    commits.push(Self::staged_commit_entry());
                }
                if rows.unstaged {
                    commits.push(Self::unstaged_commit_entry());
                }
                self.load_staged_unstaged_and_commits_selection(ordered_ids, commits)
            }
            SessionDiffSource::Pristine => {
                self.set_message("Restart tuicr with --all-files to open this review.");
                return Ok(());
            }
            SessionDiffSource::File => {
                self.set_message("Restart tuicr with --file <path> to open this review.");
                return Ok(());
            }
            // A PR review is fetched, not read from the checkout. The session
            // records the forge repository and number, so resume can reuse the
            // Pull Requests tab's open path instead of sending the user there.
            SessionDiffSource::PullRequest => {
                let Some(key) = session.pr_session_key.clone() else {
                    self.set_error(
                        "Can't restore this review: it has no saved pull request.".to_string(),
                    );
                    return Ok(());
                };
                self.resume_pr_session(&key);
                return Ok(());
            }
        };
        if !loaded? {
            return Ok(());
        }

        // The loaders resolve a session from the *current* branch and HEAD, so
        // they can hand back a different session than the row that was picked
        // — a range saved on another branch, or an older working-tree session.
        // Install the selected one and keep its comments and reviewed state.
        // Read it again: the loaders just saved the outgoing session, and the
        // row may be that very session, so the earlier read can be stale.
        let session = match crate::persistence::storage::load_session(summary.session_ref.path()) {
            Ok(session) => session,
            Err(e) => {
                self.set_error(format!("Failed to load session: {e}"));
                return Ok(());
            }
        };
        self.install_resumed_session(session)?;
        Ok(())
    }

    /// Commits for a session's stored range, or `None` after reporting why the
    /// range cannot be restored.
    fn session_range_commits(
        &mut self,
        session: &ReviewSession,
    ) -> Result<Option<Vec<CommitInfo>>> {
        let Some(ids) = session.commit_range.clone().filter(|ids| !ids.is_empty()) else {
            self.set_error("Can't restore this review: it has no saved commit range.".to_string());
            return Ok(None);
        };
        let Some(commits) = self.resolve_session_commits(&ids)? else {
            self.set_error(
                "Can't restore this review: one or more saved commits aren't in the current \
                 history. Switch to the review's branch and try again."
                    .to_string(),
            );
            return Ok(None);
        };
        Ok(Some(commits))
    }

    /// Adopt the session the user selected, carrying over the diff files the
    /// loader just resolved so reviewed state and comments still line up.
    fn install_resumed_session(&mut self, session: ReviewSession) -> Result<()> {
        self.session = session;
        let diff_files = std::mem::take(&mut self.diff_files);
        for file in &diff_files {
            self.session.add_diff_file(file);
        }
        self.diff_files = diff_files;
        self.reset_persisted_session_tracking()?;
        self.rebuild_annotations();
        Ok(())
    }

    /// Whether the inline commit selector panel should be displayed.
    pub fn has_inline_commit_selector(&self) -> bool {
        self.show_commit_selector && self.has_review_commits()
    }

    /// Whether the current review has a multi-commit selection that `(` / `)`
    /// can cycle through. Unlike [`has_inline_commit_selector`], this ignores
    /// pane visibility so cycling still works while the pane is hidden (the
    /// status bar shows the `{n}/{total} commits` count as feedback).
    pub fn has_review_commits(&self) -> bool {
        self.review_commits.len() > 1 && !matches!(&self.diff_source, DiffSource::WorkingTree)
    }

    /// Apply config `show_commits`: remember it for every review opened later
    /// and hide the pane of the review already loaded at startup.
    pub fn apply_show_commits_config(&mut self, show: bool) {
        self.show_commits_on_open = show;
        if !show {
            self.show_commit_selector = false;
            if self.focused_panel == FocusedPanel::CommitSelector {
                self.focused_panel = FocusedPanel::Diff;
            }
        }
    }

    /// Toggle the inline commit selector's visibility. When hiding it while it
    /// is focused, move focus back to the diff so input keeps flowing.
    pub fn toggle_commit_selector(&mut self) {
        self.set_commit_selector_visible(!self.show_commit_selector);
    }

    pub fn set_commit_selector_visible(&mut self, visible: bool) {
        self.show_commit_selector = visible;
        if !visible && self.focused_panel == FocusedPanel::CommitSelector {
            self.focused_panel = FocusedPanel::Diff;
        }
        let status = if visible { "visible" } else { "hidden" };
        self.set_message(format!("Commit selector: {status}"));
    }

    /// Whether the diff is the only visible pane — no file list (which also
    /// carries the comment navigator) and no inline commit selector. Used to
    /// drop the diff's frame for a cleaner full-width view.
    pub fn is_diff_sole_pane(&self) -> bool {
        !self.show_file_list && !self.has_inline_commit_selector()
    }

    // Commit selection methods

    pub fn commit_select_up(&mut self) {
        if self.commit_list_cursor > 0 {
            self.commit_list_cursor -= 1;
            // Scroll up if cursor goes above visible area
            if self.commit_list_cursor < self.commit_list_scroll_offset {
                self.commit_list_scroll_offset = self.commit_list_cursor;
            }
        }
    }

    pub fn commit_select_down(&mut self) {
        let max_cursor = if self.can_show_more_commits() {
            self.visible_commit_count
        } else {
            self.visible_commit_count.saturating_sub(1)
        };

        if self.commit_list_cursor < max_cursor {
            self.commit_list_cursor += 1;
            // Scroll down if cursor goes below visible area
            if self.commit_list_viewport_height > 0
                && self.commit_list_cursor
                    >= self.commit_list_scroll_offset + self.commit_list_viewport_height
            {
                self.commit_list_scroll_offset =
                    self.commit_list_cursor - self.commit_list_viewport_height + 1;
            }
        }
    }

    /// Toggle the cursor commit's membership in the selection range, then
    /// (only if the cursor commit was newly added to the selection) move the
    /// cursor past the end of the range. Lets the user press Enter/Space
    /// repeatedly to sweep a contiguous run of commits.
    ///
    /// Other toggle outcomes leave the cursor in place: edge presses
    /// (deselect the cursor commit), middle presses (truncate the range
    /// without unselecting the cursor commit), and clearing the last
    /// selection. Those aren't "sweep" actions, so advancing would surprise.
    pub fn toggle_commit_selection_and_advance(&mut self) {
        let cursor = self.commit_list_cursor;
        let was_selected = self.is_commit_selected(cursor);
        self.toggle_commit_selection();
        let now_selected = self.is_commit_selected(cursor);
        if was_selected || !now_selected {
            return;
        }
        if let Some((_, end)) = self.commit_selection_range {
            while self.commit_list_cursor <= end {
                let before = self.commit_list_cursor;
                self.commit_select_down();
                if self.commit_list_cursor == before {
                    return;
                }
            }
        }
    }

    /// Select only the cursor commit, dropping the rest of the range.
    /// Unlike `toggle_commit_selection`, pressing it on the sole selected
    /// commit keeps that commit selected. No-op on the "show more" row.
    pub fn select_only_cursor_commit(&mut self) {
        let cursor = self.commit_list_cursor;
        if cursor >= self.commit_list.len() {
            return;
        }
        self.commit_selection_range = Some((cursor, cursor));
    }

    // Check if cursor is on the commit expand row
    pub fn is_on_expand_row(&self) -> bool {
        self.can_show_more_commits() && self.commit_list_cursor == self.visible_commit_count
    }

    pub fn can_show_more_commits(&self) -> bool {
        self.visible_commit_count < self.commit_list.len() || self.has_more_commit
    }

    // Expand the commit list to show more commits
    pub fn expand_commit(&mut self) -> Result<()> {
        if self.visible_commit_count < self.commit_list.len() {
            self.visible_commit_count =
                (self.visible_commit_count + self.commit_page_size).min(self.commit_list.len());
            return Ok(());
        }

        if !self.has_more_commit {
            self.set_message("No more commits");
            return Ok(());
        }

        let offset = self.loaded_history_commit_count();
        let limit = self.commit_page_size;

        // A PR on screen parks the checkout's backend; history lives there.
        let new_commits = self.with_local_vcs(|app| app.vcs.get_recent_commits(offset, limit))?;

        if new_commits.is_empty() {
            self.has_more_commit = false;
            self.set_message("No more commits");
            return Ok(());
        }

        if new_commits.len() < limit {
            self.has_more_commit = false;
            self.set_message("No more commits");
        }

        self.commit_list.extend(new_commits);
        self.visible_commit_count = self.commit_list.len();

        Ok(())
    }

    pub fn toggle_commit_selection(&mut self) {
        let cursor = self.commit_list_cursor;
        if cursor >= self.commit_list.len() {
            return;
        }

        match self.commit_selection_range {
            None => {
                // No selection yet - select just this commit
                self.commit_selection_range = Some((cursor, cursor));
            }
            Some((start, end)) => {
                let all_commits_selected =
                    self.commit_list.len() > 1 && start == 0 && end == self.commit_list.len() - 1;
                if all_commits_selected {
                    self.commit_selection_range = Some((cursor, cursor));
                    return;
                }

                if cursor >= start && cursor <= end {
                    // Cursor is within the range - shrink or deselect
                    if start == end {
                        // Only one commit selected, deselect all
                        self.commit_selection_range = None;
                    } else if cursor == start {
                        // At start edge - shrink from start
                        self.commit_selection_range = Some((start + 1, end));
                    } else if cursor == end {
                        // At end edge - shrink from end
                        self.commit_selection_range = Some((start, end - 1));
                    } else {
                        // In the middle - deselect cursor and everything after it
                        self.commit_selection_range = Some((start, cursor - 1));
                    }
                } else {
                    // Cursor is outside the range - extend to include it
                    let new_start = start.min(cursor);
                    let new_end = end.max(cursor);
                    self.commit_selection_range = Some((new_start, new_end));
                }
            }
        }
    }

    /// Check if a commit at the given index is selected
    pub fn is_commit_selected(&self, index: usize) -> bool {
        match self.commit_selection_range {
            Some((start, end)) => index >= start && index <= end,
            None => false,
        }
    }

    /// The set of commit SHAs currently selected in the inline commit
    /// selector. `None` when there is no selector / no selection (working
    /// tree, staged, etc.) — in that case every comment is visible. When
    /// the full range is selected the set contains every commit SHA, so
    /// all comments (including single-commit-scoped ones) show. When a
    /// strict subset is selected, only comments whose `commit_id` is in
    /// the set (or `None`) are visible.
    pub(in crate::app) fn selected_commit_set(&self) -> Option<std::collections::HashSet<String>> {
        let (start, end) = self.commit_selection_range?;
        if start > end || self.review_commits.is_empty() {
            return Some(std::collections::HashSet::new());
        }
        let end = end.min(self.review_commits.len().saturating_sub(1));
        let set: std::collections::HashSet<String> = (start..=end)
            .filter_map(|i| self.review_commits.get(i))
            .filter(|c| !Self::is_special_commit(c))
            .map(|c| c.id.clone())
            .collect();
        Some(set)
    }

    /// The loaded diff and the commit scope it shows, for
    /// `[export] code_context`.
    pub fn export_diff(&self) -> crate::output::ExportDiff<'_> {
        crate::output::ExportDiff {
            files: &self.diff_files,
            subset_loaded: Self::is_strict_commit_selection(
                self.commit_selection_range,
                self.review_commits.len(),
            ),
            single_commit: self.commit_id_for_new_comment(),
        }
    }

    /// Whether a comment should be visible given the current commit
    /// selection. A comment with `commit_id == None` (legacy or made
    /// against the full cumulative diff) is always visible. Otherwise it
    /// is visible only when its commit is in the selected set.
    ///
    /// Allocates the commit set on every call. Callers in hot paths
    /// (per-comment-per-frame renderers, height calculation) should
    /// compute [`selected_commit_set`] once and use
    /// [`comment_visible_with`] instead.
    pub fn comment_visible(&self, comment: &crate::model::Comment) -> bool {
        Self::comment_visible_with(comment, self.selected_commit_set().as_ref())
    }

    /// Pure visibility check against a precomputed commit set — no
    /// allocation. `set == None` means "no selector", so every comment
    /// is visible. This is the shared predicate all filtering sites
    /// should converge on so height math and rendering never drift.
    pub fn comment_visible_with(
        comment: &crate::model::Comment,
        commit_set: Option<&std::collections::HashSet<String>>,
    ) -> bool {
        match (&comment.commit_id, commit_set) {
            (None, _) => true,
            (Some(_), None) => true,
            (Some(sha), Some(set)) => set.contains(sha),
        }
    }

    /// The single commit SHA to stamp on a *new* comment, when the inline
    /// selector shows exactly one commit. `None` otherwise (full range,
    /// multi-commit subset, or no selector) — those comments get
    /// `commit_id = None` so they stay visible across selections.
    pub(in crate::app) fn commit_id_for_new_comment(&self) -> Option<String> {
        let (start, end) = self.commit_selection_range?;
        if start != end {
            return None;
        }
        self.review_commits
            .get(start)
            .filter(|c| !Self::is_special_commit(c))
            .map(|c| c.id.clone())
    }

    /// Commit to stamp on a new comment anchored to `path`.
    ///
    /// Draft files stay visible across every commit selection, so their
    /// comments must not be scoped to the commit narrowed at the time.
    pub(in crate::app) fn commit_id_for_new_comment_on(&self, path: &Path) -> Option<String> {
        if self
            .revision_draft_paths()
            .iter()
            .any(|draft| draft == path)
        {
            return None;
        }
        self.commit_id_for_new_comment()
    }

    pub(in crate::app) fn set_pr_last_reviewed_commit_from_metadata(
        &mut self,
        commits: &[crate::forge::traits::PullRequestCommit],
        review_metadata: &crate::forge::traits::PullRequestReviewMetadata,
    ) {
        self.pr_last_reviewed_commit_index = if commits.len() > 1 {
            commits_since_last_review_selection(commits, review_metadata)
                .map(|selection| selection.reviewed_index)
        } else {
            None
        };
    }

    pub(in crate::app) fn mark_pr_commits_reviewed_through(&mut self, commit_id: &str) {
        if !matches!(&self.diff_source, DiffSource::PullRequest(_)) {
            return;
        }
        if let Some(index) = self
            .pr_commits
            .iter()
            .position(|commit| commit.oid == commit_id)
        {
            self.pr_last_reviewed_commit_index = Some(index);
        }
    }

    /// Check if a PR commit is covered by the viewer's latest submitted review.
    pub fn is_commit_reviewed_by_viewer(&self, index: usize) -> bool {
        matches!(&self.diff_source, DiffSource::PullRequest(_))
            && index < self.review_commits.len()
            && self
                .pr_last_reviewed_commit_index
                .is_some_and(|reviewed_index| index >= reviewed_index)
    }

    /// Cycle inline commit selector to the next individual commit (`)` key).
    /// all → last, i → i+1, last → all
    pub fn cycle_commit_next(&mut self) {
        if self.review_commits.is_empty() {
            return;
        }
        let n = self.review_commits.len();
        let all_selected = Some((0, n - 1));

        if self.commit_selection_range == all_selected {
            // all → last
            self.commit_selection_range = Some((n - 1, n - 1));
            self.commit_list_cursor = n - 1;
        } else if let Some((i, j)) = self.commit_selection_range {
            if i == j {
                // Single commit selected
                if i == n - 1 {
                    // last → all
                    self.commit_selection_range = all_selected;
                } else {
                    // i → i+1
                    self.commit_selection_range = Some((i + 1, i + 1));
                    self.commit_list_cursor = i + 1;
                }
            } else {
                // Multi-commit subrange → select last of that range
                self.commit_selection_range = Some((j, j));
                self.commit_list_cursor = j;
            }
        } else {
            // None selected → select all
            self.commit_selection_range = all_selected;
        }
    }

    /// Cycle inline commit selector to the previous individual commit (`(` key).
    /// all → first, i → i-1, first → all
    pub fn cycle_commit_prev(&mut self) {
        if self.review_commits.is_empty() {
            return;
        }
        let n = self.review_commits.len();
        let all_selected = Some((0, n - 1));

        if self.commit_selection_range == all_selected {
            // all → first
            self.commit_selection_range = Some((0, 0));
            self.commit_list_cursor = 0;
        } else if let Some((i, j)) = self.commit_selection_range {
            if i == j {
                // Single commit selected
                if i == 0 {
                    // first → all
                    self.commit_selection_range = all_selected;
                } else {
                    // i → i-1
                    self.commit_selection_range = Some((i - 1, i - 1));
                    self.commit_list_cursor = i - 1;
                }
            } else {
                // Multi-commit subrange → select first of that range
                self.commit_selection_range = Some((i, i));
                self.commit_list_cursor = i;
            }
        } else {
            // None selected → select all
            self.commit_selection_range = all_selected;
        }
    }

    pub fn confirm_commit_selection(&mut self) -> Result<()> {
        let selection = match self.commit_selection_range {
            Some((start, end)) => format!(
                "range={start}..={end}, rows={}",
                end.saturating_sub(start) + 1
            ),
            None => "range=none, rows=0".to_string(),
        };
        crate::profile::time_with(
            "commit_select.confirm_selection",
            || self.with_local_vcs(Self::confirm_commit_selection_inner),
            |result| format!("{selection}, {}", profile_unit_result(result)),
        )
    }

    fn confirm_commit_selection_inner(&mut self) -> Result<()> {
        let (start, end) = match self.commit_selection_range {
            Some(range) => range,
            None => {
                let cursor = self.commit_list_cursor;
                (cursor, cursor)
            }
        };

        // Collect selected entries in order from oldest to newest (end..start).
        let selected_commits: Vec<CommitInfo> = (start..=end)
            .rev()
            .filter_map(|i| self.commit_list.get(i))
            .cloned()
            .collect();

        if selected_commits.is_empty() {
            self.set_message("Select at least one commit");
            return Ok(());
        }

        let selected_staged = selected_commits.iter().any(Self::is_staged_commit);
        let selected_unstaged = selected_commits.iter().any(Self::is_unstaged_commit);
        let selected_ids: Vec<String> = selected_commits
            .iter()
            .filter(|c| !Self::is_special_commit(c))
            .map(|c| c.id.clone())
            .collect();

        if (selected_staged || selected_unstaged) && !selected_ids.is_empty() {
            return self
                .load_staged_unstaged_and_commits_selection(selected_ids, selected_commits)
                .map(|_| ());
        }

        if selected_staged && selected_unstaged {
            return self.load_staged_and_unstaged_selection(true).map(|_| ());
        }

        if selected_staged {
            return self.load_staged_selection(true).map(|_| ());
        }

        if selected_unstaged {
            return self.load_unstaged_selection(true).map(|_| ());
        }

        self.load_commit_range_selection(selected_ids, selected_commits)
            .map(|_| ())
    }

    /// Load a commit-range review from ids ordered oldest-to-newest, together
    /// with the commit rows that produced them. Installs the matching persisted
    /// session and resets the commit selector and navigation state.
    fn load_commit_range_selection(
        &mut self,
        selected_ids: Vec<String>,
        selected_commits: Vec<CommitInfo>,
    ) -> Result<bool> {
        // Get the diff for the selected commits
        let highlighter = self.theme.syntax_highlighter();
        let diff_files = match Self::get_commit_range_diff_with_ignore(
            self.vcs.as_ref(),
            self.ignore_repo_root(),
            &ResolvedRevisionRange::from_commit_ids(&selected_ids, RevisionDiffTarget::CommitList),
            highlighter,
            self.path_filter.as_deref(),
        ) {
            Ok(diff_files) => diff_files,
            Err(TuicrError::NoChanges) => {
                self.set_message("No changes in selected commits");
                return Ok(false);
            }
            Err(e) => return Err(e),
        };

        self.save_outgoing_session()?;
        self.session = Self::load_or_create_commit_range_session(&self.vcs_info, &selected_ids);

        // Add files to session
        for file in &diff_files {
            self.session.add_diff_file(file);
        }
        self.reset_persisted_session_tracking()?;

        // Update app state
        self.diff_files = diff_files;
        if !self.revision_draft_paths().is_empty() {
            self.diff_watch_reload = None;
        }
        self.diff_source = DiffSource::CommitRange(selected_ids);
        self.invalidate_local_line_counts();
        self.revision_review = None;
        self.input_mode = InputMode::Normal;

        // Reset navigation state
        self.reset_diff_state();
        self.file_list_state = FileListState::default();

        // Newest-first display order
        let review_commits = selected_commits.into_iter().rev().collect();
        self.install_review_commits(review_commits, self.commit_selection_start)?;
        Ok(true)
    }

    /// The diff for commit rows `start..=end`, when it is already in memory.
    /// `None` means it has to be fetched.
    ///
    /// There are two caches. `range_diff_files` holds the every-row selection,
    /// loaded once when the review opened, so it is checked first.
    /// `commit_diff_cache` fills up with narrower selections as the user
    /// cycles through them.
    fn cached_selection_diff(&self, start: usize, end: usize) -> Option<Vec<DiffFile>> {
        // `end + 1 == len`, not `end == len - 1`: an empty list underflows.
        let whole_range = start == 0 && end + 1 == self.review_commits.len();
        if whole_range && let Some(files) = &self.range_diff_files {
            return Some(files.clone());
        }
        self.commit_diff_cache.get(&(start, end)).cloned()
    }

    /// Load each row's own diff into `commit_diff_cache`, so a file's marks
    /// can be checked commit by commit. Local reviews only: a forge would take
    /// one request per commit. Only missing rows are fetched: the staged and
    /// unstaged rows are kept to what a view showed (`refresh_working_tree_rows`).
    pub(in crate::app) fn load_single_commit_diffs(&mut self) {
        if matches!(self.diff_source, DiffSource::PullRequest(_)) || self.review_commits.len() < 2 {
            return;
        }
        for row in 0..self.review_commits.len() {
            if !self.commit_diff_cache.contains_key(&(row, row)) {
                self.load_row_diff(row);
            }
        }
    }

    /// Fetch row `row`'s own diff into `commit_diff_cache`. A failed fetch
    /// leaves the row unloaded, which no mark is derived from.
    fn load_row_diff(&mut self, row: usize) {
        let source = Self::source_for_commit_subrange(&self.review_commits, row, row);
        let files = match Self::fetch_diff_files_for_source(
            self.vcs.as_ref(),
            &self.vcs_info.root_path,
            &source,
            self.revision_review.as_ref().map(|review| &review.range),
            self.theme.syntax_highlighter(),
            self.diff_load_options(),
        ) {
            Ok(files) => files,
            Err(TuicrError::NoChanges) => Vec::new(),
            Err(_) => return,
        };
        self.commit_diff_cache.insert((row, row), files);
    }

    /// The working tree changes under the staged and unstaged rows, so their
    /// cached diffs are kept to what the last load showing them showed: a mark
    /// made on a view is a mark on what it showed, never on an edit made since.
    /// A load only touches the rows its view shows: it keeps `shown`, the
    /// view's own diff, when the view is that row alone, and otherwise drops
    /// them, fetching them again (`refetch`) once some commit holds a mark they
    /// could be read against, so `◩` survives `:e`. A diff-watch tick passes
    /// no `refetch`: its worker read them already, off the UI thread, and
    /// `apply_diff_files` installs those (`WorkingTreeRows::Read`). Rows the
    /// view leaves out keep what the last view showing them showed, unless no
    /// commit is selected: that load installs a new whole diff, so it drops
    /// them all.
    pub(in crate::app) fn refresh_working_tree_rows(&mut self, shown: &[DiffFile], refetch: bool) {
        let Some((start, end)) = self.commit_selection_range else {
            // No commit selected: this load is a full one, with a new whole
            // diff that no older copy of these rows may outlive.
            for row in 0..self.review_commits.len() {
                if Self::is_special_commit(&self.review_commits[row]) {
                    self.commit_diff_cache.remove(&(row, row));
                }
            }
            return;
        };
        let rows: Vec<usize> = (start..=end.min(self.review_commits.len().saturating_sub(1)))
            .filter(|&row| {
                self.review_commits
                    .get(row)
                    .is_some_and(Self::is_special_commit)
            })
            .collect();
        if rows.is_empty() {
            return;
        }
        let refetch = refetch
            && start != end
            && !matches!(self.diff_source, DiffSource::PullRequest(_))
            && self.review_commits.len() >= 2
            && self.has_commit_marks();
        for row in rows {
            if start == end {
                self.commit_diff_cache.insert((row, row), shown.to_vec());
            } else {
                self.commit_diff_cache.remove(&(row, row));
                if refetch {
                    self.load_row_diff(row);
                }
            }
        }
    }

    /// The staged and unstaged rows a diff-watch worker should read for the
    /// current view: those `refresh_working_tree_rows` would refetch.
    pub(in crate::app) fn working_tree_rows_for_watch(&self) -> Vec<usize> {
        let Some((start, end)) = self.commit_selection_range else {
            return Vec::new();
        };
        if start == end
            || matches!(self.diff_source, DiffSource::PullRequest(_))
            || self.review_commits.len() < 2
            || !self.has_commit_marks()
        {
            return Vec::new();
        }
        (start..=end)
            .filter(|&row| {
                self.review_commits
                    .get(row)
                    .is_some_and(Self::is_special_commit)
            })
            .collect()
    }

    /// Some file holds a mark that is not its whole-review one: a commit's or
    /// a selection's.
    pub(in crate::app) fn has_commit_marks(&self) -> bool {
        self.session.files.values().any(|review| {
            review
                .reviewed_diffs
                .iter()
                .any(|hash| Some(*hash) != review.content_hash)
        })
    }

    /// Partial marks need every commit's own diff. Until some commit holds a
    /// mark of its own there is nothing to show, so skip the requests. Once
    /// loaded, a file every commit reviews is reviewed in total
    /// (`promote_whole_review_marks`).
    pub(in crate::app) fn load_single_commit_diffs_for_partial_marks(&mut self) {
        if self.has_commit_marks() {
            self.load_single_commit_diffs();
            self.promote_whole_review_marks();
        }
    }

    /// Each of rows `start..=end`'s own diff of `path`, skipping the rows that
    /// leave it alone. The staged and unstaged rows count like commits: their
    /// edits are part of the whole review's diff. `path` is the file's name in
    /// row `start`; rows run newest first, so a rename switches to the old name
    /// for the rows after it. `None` for a row whose diff is unloaded.
    pub(in crate::app) fn row_diffs_of<'a>(
        &'a self,
        path: &'a Path,
        start: usize,
        end: usize,
    ) -> Vec<Option<&'a DiffFile>> {
        Self::row_diffs_in(&self.row_indexes(start, end), path)
    }

    /// Rows `start..=end`'s own diffs keyed by display path, so many files
    /// can walk them (`row_diffs_in`) without a scan per file. `None` for a
    /// row whose diff is unloaded.
    pub(in crate::app) fn row_indexes(
        &self,
        start: usize,
        end: usize,
    ) -> Vec<Option<HashMap<&Path, &DiffFile>>> {
        (start..=end)
            .map(|row| {
                self.commit_diff_cache.get(&(row, row)).map(|files| {
                    files
                        .iter()
                        .map(|file| (file.display_path().as_path(), file))
                        .collect()
                })
            })
            .collect()
    }

    /// `row_diffs_of` over rows already indexed by `row_indexes`.
    pub(in crate::app) fn row_diffs_in<'a>(
        rows: &[Option<HashMap<&'a Path, &'a DiffFile>>],
        mut path: &'a Path,
    ) -> Vec<Option<&'a DiffFile>> {
        let mut diffs = Vec::new();
        for row in rows {
            let Some(files) = row else {
                diffs.push(None);
                continue;
            };
            let Some(file) = files.get(path).copied() else {
                continue;
            };
            if file.status == FileStatus::Renamed
                && let Some(old_path) = &file.old_path
            {
                path = old_path;
            }
            diffs.push(Some(file));
        }
        diffs
    }

    /// Every one of rows `start..=end` that changes `path` has its own diff of
    /// it marked, and one at least does. Each mark is looked up under the
    /// file's name in its row, where that row's own view shows and toggles
    /// it. False while a row's diff is unloaded.
    pub(in crate::app) fn is_reviewed_in_each_row(
        &self,
        path: &Path,
        start: usize,
        end: usize,
    ) -> bool {
        let diffs = self.row_diffs_of(path, start, end);
        !diffs.is_empty()
            && diffs
                .into_iter()
                .all(|file| file.is_some_and(|file| self.session.is_diff_reviewed(file)))
    }

    /// The name `path`, as row `row` has it, takes in the newest row, after
    /// the renames of the rows above it.
    pub(in crate::app) fn newest_name_of(&self, path: &Path, row: usize) -> PathBuf {
        let mut path = path.to_path_buf();
        for newer in (0..row).rev() {
            let renamed = self
                .commit_diff_cache
                .get(&(newer, newer))
                .and_then(|files| {
                    files.iter().find(|file| {
                        file.status == FileStatus::Renamed && file.old_path.as_ref() == Some(&path)
                    })
                });
            if let Some(file) = renamed {
                path = file.display_path().clone();
            }
        }
        path
    }

    /// Reload the diff for the currently selected inline commit subrange.
    pub fn reload_inline_selection(&mut self) -> Result<()> {
        let Some((start, end)) = self.commit_selection_range else {
            self.set_message("Select at least one commit");
            self.rebuild_annotations();
            return Ok(());
        };

        let fetch_source = Self::source_for_commit_subrange(&self.review_commits, start, end);
        // Only pure commit ranges are immutable; selections touching staged or
        // unstaged rows can change externally without altering the row list.
        let cacheable = matches!(fetch_source, DiffSource::CommitRange(_));

        // Each branch decides only where the files come from. The install runs
        // once, below, so no branch can forget a step of it. Session
        // registration went missing that way.
        let diff_files = match cacheable
            .then(|| self.cached_selection_diff(start, end))
            .flatten()
        {
            Some(files) => files,
            // Load diff for selected subrange. `source_for_commit_subrange`
            // holds the one copy of "which diff does this selection mean",
            // shared with `narrowed_fetch_source` so a reload and the selector
            // can never disagree about it. An empty result is not an error
            // here: a subrange can legitimately contain no changes.
            None => {
                let highlighter = self.theme.syntax_highlighter();
                let fetched = match Self::fetch_diff_files_for_source(
                    self.vcs.as_ref(),
                    self.ignore_repo_root(),
                    &fetch_source,
                    self.revision_review.as_ref().map(|review| &review.range),
                    highlighter,
                    self.diff_load_options(),
                ) {
                    Ok(files) => files,
                    Err(TuicrError::NoChanges) => Vec::new(),
                    Err(e) => return Err(e),
                };
                // A revision ID can still refer to the same change after an amend.
                self.invalidate_local_line_counts();
                if cacheable {
                    self.commit_diff_cache.insert((start, end), fetched.clone());
                }
                fetched
            }
        };

        // As in `apply_diff_files`: an in-flight watch tick predates this view.
        self.supersede_diff_watch_tick();
        self.refresh_working_tree_rows(&diff_files, true);
        self.diff_files = Self::append_revision_drafts(
            Ok(diff_files),
            self.vcs.as_ref(),
            self.revision_draft_paths(),
            self.theme.syntax_highlighter(),
        )?;

        // Register the files in the session. `r`, `R` and the comment path all
        // look a file up here, so a file reachable only through a narrowed
        // commit selection could not be marked reviewed or commented on.
        //
        // Hunk marks are preserved rather than pruned, for the same reason
        // `reload_pr_inline_selection` preserves them: a narrowed selection is
        // a partial view of a wider review, and hunks it does not show are
        // still reviewed in that wider scope. Drafts are the exception: they
        // are the same on-disk file in every selection and still reconcile.
        let draft_paths = self.revision_draft_paths().to_vec();
        for file in &self.diff_files {
            Self::register_diff_file(&mut self.session, &draft_paths, file, true);
        }

        // Reset navigation, rebuild file tree + annotations
        self.reset_diff_state();
        self.file_list_state = FileListState::default();
        self.clear_expanded_gaps();
        self.load_single_commit_diffs_for_partial_marks();
        self.insert_commit_message_if_single();
        self.sort_files_by_directory(true);
        self.expand_all_dirs();
        self.rebuild_annotations();

        Ok(())
    }

    /// Reload the inline commit subrange diff via the backend appropriate for
    /// the current review. PR reviews route through the forge `compare` API
    /// (persisting the narrowed range so it survives a restart); local reviews
    /// reload straight from the VCS. Callers that adjust the selection (toggle,
    /// `(`/`)` cycling, restore-on-exit) must go through here so PR reviews
    /// don't fall into the VCS path — the forge backend has no commit-range
    /// diff support and would error with "Commit range diff not supported".
    pub fn reload_inline_selection_for_source(&mut self) -> Result<()> {
        if matches!(self.diff_source, DiffSource::PullRequest(_)) {
            self.persist_pr_commit_selection_range();
            self.reload_pr_inline_selection();
            Ok(())
        } else {
            // A failed reload leaves the old diff on screen with the new
            // selection's comment visibility.
            self.reload_inline_selection()
                .inspect_err(|_| self.rebuild_annotations())
        }
    }
}
