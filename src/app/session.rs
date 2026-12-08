use super::*;

impl App {
    /// Slug for the currently active session, derived from the session's
    /// embedded fields. Returns `None` if derivation fails (e.g., a local
    /// session pointing at a non-existent path). The slug is cheap to derive
    /// from PR sessions (no I/O) and a few stat calls for local sessions.
    pub fn session_slug(&self) -> Option<String> {
        crate::persistence::storage::session_marker_slug(&self.session).ok()
    }

    pub fn set_review_watch_interval_ms(&mut self, interval_ms: u64) {
        if interval_ms == 0 {
            self.review_watch_interval = None;
        } else {
            let interval = Duration::from_millis(interval_ms);
            self.review_watch_interval = Some(interval);
            self.next_review_watch_at = Instant::now() + interval;
        }
    }

    /// Save the session about to be replaced by a local target switch, so its
    /// unsaved marks and comments survive. A failure aborts the switch.
    pub(in crate::app) fn save_outgoing_session(&mut self) -> Result<()> {
        if self.dirty {
            self.save_current_session_merging_external()?;
        }
        Ok(())
    }

    /// Resolve the configured copy order and return platform-support warnings.
    /// Absent, empty or invalid lists retain automatic detection.
    pub fn apply_clipboard_config(&mut self, names: Option<&[String]>) -> Vec<String> {
        self.clipboard_override = crate::output::markdown::resolve_clipboard_override(names);
        let is_macos = cfg!(target_os = "macos");
        self.clipboard_override
            .as_deref()
            .unwrap_or(&[])
            .iter()
            .filter(|method| crate::output::markdown::mechanism_unsupported(**method, is_macos))
            .map(|method| {
                format!(
                    "Warning: clipboard mechanism \"{}\" is not available on this platform; falling back to another method",
                    method.config_name()
                )
            })
            .collect()
    }

    /// Install only after durable registration. Leave the fingerprint unknown:
    /// a write after the locked read must be noticed by the next watch poll.
    pub(in crate::app) fn adopt_active_session(
        &mut self,
        active: crate::persistence::storage::ActiveSession,
    ) {
        if active.created {
            self.ephemeral_session_paths.insert(active.path.clone());
        }
        self.session_path = Some(active.path);
        self.session_file_state = None;
        self.persisted_session_snapshot = active.session.clone();
        self.session = active.session;
        self.dirty = false;
    }

    pub(in crate::app) fn activate_local_session(
        &mut self,
        mut fresh: ReviewSession,
        selected: Option<(&Path, &ReviewSession)>,
        diff_files: &[DiffFile],
    ) -> Result<()> {
        // Seed the prepared full-scope file map before creation so a freshly
        // persisted switch immediately accepts CLI file/line comments.
        Self::register_diff_files(&mut fresh, diff_files, false);
        let (identity, path) = selected
            .map(|(path, session)| (session, Some(path)))
            .unwrap_or((&fresh, None));
        let active = crate::persistence::storage::activate_session(
            identity,
            path,
            None,
            crate::persistence::storage::ActivationMode::Open,
            |_| fresh.clone(),
        )?;
        self.adopt_active_session(active);
        Self::register_diff_files(&mut self.session, diff_files, false);
        Ok(())
    }

    /// Re-resolve and register under the same lock as the authoritative read.
    /// Preserve local edits against the previous snapshot when a new-hash file
    /// has taken over from a legacy PR file.
    pub(in crate::app) fn reresolve_pr_session_path(&mut self) -> Result<()> {
        if self.session.pr_session_key.is_none() {
            return Ok(());
        }
        let active = crate::persistence::storage::activate_session(
            &self.session,
            None,
            None,
            crate::persistence::storage::ActivationMode::Refresh,
            |_| self.session.clone(),
        )?;
        let mut current = self.session.clone();
        Self::merge_external_session_changes(
            &mut current,
            &self.persisted_session_snapshot,
            &active.session,
        );
        let dirty = self.dirty;
        self.adopt_active_session(active);
        self.session = current;
        self.dirty = dirty;
        Ok(())
    }

    fn mark_session_saved(&mut self, path: PathBuf, saved: ReviewSession) -> Result<()> {
        self.session = saved.clone();
        let state = SessionFileState::from_path(&path).ok();
        self.observe_persisted_session(Some(path), state, || Ok(saved))?;
        self.dirty = false;
        Ok(())
    }

    fn observe_persisted_session(
        &mut self,
        path: Option<PathBuf>,
        state: Option<SessionFileState>,
        load: impl FnOnce() -> Result<ReviewSession>,
    ) -> Result<()> {
        self.session_path = path;
        self.session_file_state = state;
        self.persisted_session_snapshot = load()?;
        Ok(())
    }

    fn session_path_or_resolve(&mut self) -> Result<PathBuf> {
        match self.session_path.clone() {
            Some(path) => Ok(path),
            None => {
                let path = crate::persistence::storage::session_path(&self.session)?;
                self.session_path = Some(path.clone());
                Ok(path)
            }
        }
    }

    pub fn ensure_ephemeral_session_file(&mut self) -> Result<Option<PathBuf>> {
        if let Some(path) = self.session_path.as_ref()
            && self.ephemeral_session_paths.contains(path)
            && path.exists()
        {
            return self.save_current_session_merging_external().map(Some);
        }
        let active = crate::persistence::storage::activate_session(
            &self.session,
            None,
            None,
            crate::persistence::storage::ActivationMode::Open,
            |previous| match previous {
                Some(previous) if self.session.pr_session_key.is_some() => {
                    Self::reviewed_state_carried_forward(
                        previous,
                        self.session.clone(),
                        &self.diff_files,
                        &self.pr_commits,
                    )
                }
                Some(previous) => ReviewSession {
                    id: uuid::Uuid::new_v4().to_string(),
                    base_commit: self.session.base_commit.clone(),
                    commit_range: self.session.commit_range.clone(),
                    revision_spec: self.session.revision_spec.clone(),
                    updated_at: Utc::now(),
                    ..previous.clone()
                },
                None => self.session.clone(),
            },
        )?;
        let created = active.created.then(|| active.path.clone());
        let preserve_hunks = Self::is_strict_commit_selection(
            self.commit_selection_range,
            self.review_commits.len(),
        ) || (self.session.pr_session_key.is_some()
            && active.session.commit_selection_range.is_some());
        self.adopt_active_session(active);
        // Local startup may already show the initial subset. Reconcile the
        // authoritative session against its full prepared scope first.
        if self.session.pr_session_key.is_none()
            && let Some(full_diff) = self.range_diff_files.as_ref()
        {
            Self::register_diff_files(&mut self.session, full_diff, false);
        }
        Self::register_diff_files(&mut self.session, &self.diff_files, preserve_hunks);
        self.rebuild_annotations();
        Ok(created)
    }

    pub fn cleanup_empty_ephemeral_sessions(&mut self) -> Result<usize> {
        let mut deleted = 0;
        for path in self.ephemeral_session_paths.clone() {
            if crate::persistence::storage::delete_session_if_empty(&path)? {
                deleted += 1;
                if self.session_path.as_ref() == Some(&path) {
                    self.session_file_state = None;
                }
            }
            self.ephemeral_session_paths.remove(&path);
        }
        Ok(deleted)
    }

    pub fn clear_active_session_marker(&mut self) -> Result<()> {
        crate::persistence::storage::clear_active_session_for_pid()
    }

    /// Drop the review this TUI has open after its session file was deleted
    /// from the Sessions tab. The delete ignores this process's own "open"
    /// registration, so the in-memory copy has to go too: autosave and the
    /// post-edit diff reconciliation would otherwise write the deleted
    /// comments straight back. The path stays tracked as ephemeral so an
    /// empty file a later full reload re-creates is cleaned up on quit.
    pub(in crate::app) fn forget_deleted_session(&mut self, path: &Path) {
        self.session.clear_comments(ClearScope::CommentsAndReviewed);
        self.session.session_notes = None;
        self.session_path = None;
        self.session_file_state = None;
        self.persisted_session_snapshot = self.session.clone();
        self.ephemeral_session_paths.insert(path.to_path_buf());
        self.dirty = false;
        self.rebuild_annotations();
    }

    /// Discard this session's persisted state and quit.
    ///
    /// Used when the only unsaved change is reviewed-file markers (no
    /// comments in memory): rather than forcing `:q!`, we drop the persisted
    /// session so reopening starts clean, then quit. A file holding comments on
    /// disk (added by `tuicr review add` since the last poll, or saved earlier
    /// and deleted here) is kept: its external changes are merged and the quit
    /// is refused, so `:w` or `:q!` stays an explicit choice.
    pub fn discard_session_and_quit(&mut self) {
        let path = self
            .session_path
            .clone()
            .or_else(|| crate::persistence::storage::session_path(&self.session).ok());
        if let Some(path) = path {
            match crate::persistence::storage::delete_session_unless_commented(&path) {
                Ok(false) if path.exists() => {
                    if let Err(e) = self.reload_persisted_session(true) {
                        self.set_warning(format!("Review reload failed: {e}"));
                    }
                    self.set_error(
                        "Saved session has comments (:w to save, add ! to discard)".to_string(),
                    );
                    return;
                }
                Err(e) => {
                    self.set_error(format!("Failed to discard review: {e}"));
                    return;
                }
                _ => {}
            }
            self.ephemeral_session_paths.remove(&path);
            if self.session_path.as_ref() == Some(&path) {
                self.session_file_state = None;
            }
        }
        self.dirty = false;
        self.should_quit = true;
    }

    pub fn save_current_session_merging_external(&mut self) -> Result<PathBuf> {
        let identity = self.session.clone();
        let cached = self.session_path.clone();
        let current = self.session.clone();
        let base = self.persisted_session_snapshot.clone();
        let (path, saved, _changed) = crate::persistence::storage::save_session_by_identity(
            &identity,
            cached.as_deref(),
            |persisted| {
                let mut merged = current.clone();
                if let Some(latest) = persisted.as_ref() {
                    Self::merge_external_session_changes(&mut merged, &base, latest);
                }
                merged.updated_at = Utc::now();
                Ok((merged, ()))
            },
        )?;
        crate::persistence::storage::mark_session_active(&saved, &path)?;
        self.mark_session_saved(path.clone(), saved)?;
        self.rebuild_annotations();
        Ok(path)
    }

    pub(in crate::app) fn persist_diff_reconciliation(
        &mut self,
        diff_files: &[DiffFile],
    ) -> Result<()> {
        let identity = self.session.clone();
        let cached = self.session_path.clone();
        let base = self.persisted_session_snapshot.clone();
        let (path, saved, ()) = crate::persistence::storage::save_session_by_identity(
            &identity,
            cached.as_deref(),
            |persisted| {
                let mut saved = persisted.unwrap_or_else(|| base.clone());
                saved.reconcile_diff_files(diff_files);
                saved.updated_at = Utc::now();
                Ok((saved, ()))
            },
        )?;
        crate::persistence::storage::mark_session_active(&saved, &path)?;
        Self::merge_external_session_changes(&mut self.session, &base, &saved);
        let state = SessionFileState::from_path(&path).ok();
        self.observe_persisted_session(Some(path.clone()), state, || Ok(saved))?;
        Ok(())
    }

    /// Persist a session whose identity just changed (a refreshed revision
    /// range: new slug, new path) before the refreshed state becomes live.
    ///
    /// A file already at the new identity belongs to an earlier review of the
    /// same range. Its comments and marks are merged in as additions; its
    /// silence about a comment the live session holds is not a deletion.
    pub(in crate::app) fn persist_refreshed_session(
        &mut self,
        refreshed: &ReviewSession,
        diff_files: &[DiffFile],
    ) -> Result<PathBuf> {
        let previous_path = self.session_path.clone();
        let new_was_missing =
            crate::persistence::storage::session_path(refreshed).is_ok_and(|path| !path.exists());
        // Fold in an external write that landed since the last poll: the
        // transition stops polling the old file, so it must not drop one.
        let mut refreshed = refreshed.clone();
        if let Some(previous) = previous_path.as_deref()
            && let Ok(latest) = crate::persistence::storage::load_session(previous)
        {
            Self::merge_external_session_changes(
                &mut refreshed,
                &self.persisted_session_snapshot,
                &latest,
            );
        }
        let (path, saved, ()) =
            crate::persistence::storage::save_session_by_identity(&refreshed, None, |existing| {
                let mut merged = refreshed.clone();
                if let Some(existing) = existing.as_ref() {
                    let empty = ReviewSession::new(
                        refreshed.repo_path.clone(),
                        refreshed.base_commit.clone(),
                        refreshed.branch_name.clone(),
                        refreshed.diff_source,
                    );
                    Self::merge_external_session_changes(&mut merged, &empty, existing);
                }
                merged.reconcile_diff_files(diff_files);
                merged.updated_at = Utc::now();
                Ok((merged, ()))
            })?;
        crate::persistence::storage::mark_session_active(&saved, &path)?;
        self.mark_session_saved(path.clone(), saved)?;
        // Move the "created by this process" marker with the file, so an
        // empty refreshed session is still cleaned up on quit. A file that
        // already existed belongs to someone else and is not ours to drop.
        if let Some(previous) = previous_path.as_deref()
            && self.ephemeral_session_paths.remove(previous)
            && new_was_missing
        {
            self.ephemeral_session_paths.insert(path.clone());
        }
        self.retire_previous_session_file(previous_path.as_deref(), &path);
        Ok(path)
    }

    /// Drop the file the session lived in before its slug changed. The
    /// refreshed state was just written under the new slug; a file another
    /// live tuicr still has open is left in place.
    ///
    /// Known race: an external write to the old file between the fold load
    /// above and this delete is lost.
    fn retire_previous_session_file(&mut self, previous: Option<&Path>, current: &Path) {
        let Some(previous) = previous.filter(|path| *path != current) else {
            return;
        };
        let Ok(reviews_dir) = crate::persistence::storage::get_reviews_dir() else {
            return;
        };
        if let Err(e) = crate::persistence::storage::delete_inactive_session_except_own_pid_in_dir(
            previous,
            &reviews_dir,
        ) {
            self.set_warning(format!("Failed to remove the previous review session: {e}"));
        }
    }

    /// Re-register the open session so its `active_sessions.json` entry does
    /// not expire while the TUI is running. Scheduled on wall-clock time, so a
    /// refresh is due as soon as a suspended machine wakes. Returns `true` if a
    /// warning was raised.
    pub fn poll_active_session_heartbeat(&mut self) -> bool {
        let now = SystemTime::now();
        if now < self.next_active_heartbeat_at {
            return false;
        }
        self.next_active_heartbeat_at = now + ACTIVE_SESSION_HEARTBEAT;

        let Some(path) = self.session_path.clone().filter(|path| path.exists()) else {
            return false;
        };
        match crate::persistence::storage::mark_session_active(&self.session, &path) {
            Ok(()) => false,
            Err(e) => {
                self.set_warning(format!("Failed to mark active review session: {e}"));
                true
            }
        }
    }
    /// Returns `true` if visible state changed (external comments merged or a
    /// warning was raised) so the main loop can schedule a redraw without an
    /// input event.
    pub fn poll_persisted_session_changes(&mut self) -> bool {
        let Some(interval) = self.review_watch_interval else {
            return false;
        };
        let now = Instant::now();
        if now < self.next_review_watch_at {
            return false;
        }
        self.next_review_watch_at = now + interval;

        // Do not mutate the session while the user is composing or editing a
        // comment. The next poll after the editor closes will merge changes.
        if self.input_mode == InputMode::Comment {
            return false;
        }

        match self.reload_persisted_session(false) {
            Ok(reload) => reload.changed > 0,
            Err(err) => {
                self.set_warning(format!("Review reload failed: {err}"));
                true
            }
        }
    }

    /// True while any forge background fetch (PR list/open/reload/threads/
    /// submit) is in flight. Used by the main loop to keep redrawing so
    /// spinners animate and results land without waiting for input.
    pub fn has_pending_pr_work(&self) -> bool {
        self.pr_load_rx.is_some()
            || self.pr_open_rx.is_some()
            || self.pr_reload_rx.is_some()
            || self.pr_range_reload_rx.is_some()
            || self.pr_threads_rx.is_some()
            || self.pr_submit_rx.is_some()
            || self.pr_draft_delete_rx.is_some()
            || self.pr_draft_state_rx.is_some()
    }

    /// Merge external edits to the persisted session. Returns how many
    /// comments were added.
    pub fn reload_persisted_session_if_changed(&mut self, force: bool) -> Result<usize> {
        Ok(self.reload_persisted_session(force)?.added)
    }

    fn reload_persisted_session(&mut self, force: bool) -> Result<PersistedReload> {
        let path = match self.session_path_or_resolve() {
            Ok(path) => path,
            Err(_) => return Ok(PersistedReload::default()),
        };

        if !path.exists() {
            self.session_file_state = None;
            return Ok(PersistedReload::default());
        }

        let state = SessionFileState::from_path(&path)?;
        if !force && self.session_file_state == Some(state) {
            return Ok(PersistedReload::default());
        }

        let latest = crate::persistence::storage::load_session(&path)?;
        let before_count = Self::comment_count(&self.session);
        let changed = Self::merge_external_session_changes(
            &mut self.session,
            &self.persisted_session_snapshot,
            &latest,
        );
        self.observe_persisted_session(Some(path), Some(state), || Ok(latest))?;
        if changed > 0 {
            self.rebuild_annotations();
        }
        let after_count = Self::comment_count(&self.session);
        Ok(PersistedReload {
            added: after_count.saturating_sub(before_count),
            changed,
        })
    }

    pub(in crate::app) fn merge_external_session_changes(
        current: &mut ReviewSession,
        base: &ReviewSession,
        latest: &ReviewSession,
    ) -> usize {
        let mut changed = 0;

        for (path, latest_review) in &latest.files {
            if !current.files.contains_key(path) {
                current.files.insert(path.clone(), latest_review.clone());
                changed += latest_review.comment_count();
                continue;
            }

            let base_reviewed = base.files.get(path).map(|review| review.reviewed);
            if let Some(current_review) = current.files.get_mut(path)
                && Some(current_review.reviewed) == base_reviewed
                && current_review.reviewed != latest_review.reviewed
            {
                current_review.reviewed = latest_review.reviewed;
                changed += 1;
            }
            // The base does not know this file: an additive merge adopts the
            // other session's mark instead of comparing against a missing one.
            if base_reviewed.is_none()
                && let Some(current_review) = current.files.get_mut(path)
                && !current_review.reviewed
                && latest_review.reviewed
            {
                current_review.reviewed = true;
                changed += 1;
            }

            if let Some(current_review) = current.files.get_mut(path) {
                let empty = std::collections::BTreeSet::new();
                let base_hunks = base
                    .files
                    .get(path)
                    .map_or(&empty, |review| &review.reviewed_hunks);
                for key in base_hunks.difference(&latest_review.reviewed_hunks) {
                    if current_review.reviewed_hunks.remove(key) {
                        changed += 1;
                    }
                }
                for key in latest_review.reviewed_hunks.difference(base_hunks) {
                    if current_review.reviewed_hunks.insert(key.clone()) {
                        changed += 1;
                    }
                }
            }
        }

        if current.pr_description_reviewed == base.pr_description_reviewed
            && current.pr_description_reviewed != latest.pr_description_reviewed
        {
            current.pr_description_reviewed = latest.pr_description_reviewed;
            changed += 1;
        }

        let base_comments = Self::collect_stored_comments(base);
        let current_comments = Self::collect_stored_comments(current);
        let latest_comments = Self::collect_stored_comments(latest);

        for (id, latest_comment) in &latest_comments {
            match base_comments.get(id) {
                None => {
                    if !current_comments.contains_key(id) {
                        Self::upsert_stored_comment(current, latest_comment.clone());
                        changed += 1;
                    }
                }
                Some(base_comment) if latest_comment != base_comment => {
                    match current_comments.get(id) {
                        Some(current_comment) if current_comment == base_comment => {
                            Self::upsert_stored_comment(current, latest_comment.clone());
                            changed += 1;
                        }
                        None => {
                            // Local deletion wins over an external edit.
                        }
                        Some(_) => {
                            // Local edit wins over an external edit of the same comment.
                        }
                    }
                }
                Some(_) => {}
            }
        }

        for (id, base_comment) in &base_comments {
            if !latest_comments.contains_key(id)
                && current_comments
                    .get(id)
                    .is_some_and(|current_comment| current_comment == base_comment)
                && Self::remove_stored_comment(current, id)
            {
                changed += 1;
            }
        }

        changed
    }

    fn comment_count(session: &ReviewSession) -> usize {
        session.review_comments.len()
            + session
                .files
                .values()
                .map(|review| review.comment_count())
                .sum::<usize>()
    }

    fn collect_stored_comments(session: &ReviewSession) -> HashMap<String, StoredComment> {
        let mut comments = HashMap::new();
        for comment in &session.review_comments {
            comments.insert(
                comment.id.clone(),
                StoredComment {
                    location: StoredCommentLocation::Review,
                    comment: comment.clone(),
                },
            );
        }

        for (path, review) in &session.files {
            for comment in &review.file_comments {
                comments.insert(
                    comment.id.clone(),
                    StoredComment {
                        location: StoredCommentLocation::File { path: path.clone() },
                        comment: comment.clone(),
                    },
                );
            }

            for (line, line_comments) in &review.line_comments {
                for comment in line_comments {
                    comments.insert(
                        comment.id.clone(),
                        StoredComment {
                            location: StoredCommentLocation::Line {
                                path: path.clone(),
                                line: *line,
                            },
                            comment: comment.clone(),
                        },
                    );
                }
            }
        }

        comments
    }

    fn upsert_stored_comment(session: &mut ReviewSession, stored: StoredComment) {
        Self::remove_stored_comment(session, &stored.comment.id);
        match stored.location {
            StoredCommentLocation::Review => {
                session.review_comments.push(stored.comment);
            }
            StoredCommentLocation::File { path } => {
                if let Some(review) = session.files.get_mut(&path) {
                    review.file_comments.push(stored.comment);
                }
            }
            StoredCommentLocation::Line { path, line } => {
                if let Some(review) = session.files.get_mut(&path) {
                    review
                        .line_comments
                        .entry(line)
                        .or_default()
                        .push(stored.comment);
                }
            }
        }
    }

    fn remove_stored_comment(session: &mut ReviewSession, id: &str) -> bool {
        if let Some(index) = session
            .review_comments
            .iter()
            .position(|comment| comment.id == id)
        {
            session.review_comments.remove(index);
            return true;
        }

        for review in session.files.values_mut() {
            if let Some(index) = review
                .file_comments
                .iter()
                .position(|comment| comment.id == id)
            {
                review.file_comments.remove(index);
                return true;
            }

            let mut removed_from_line = None;
            for (line, comments) in &mut review.line_comments {
                if let Some(index) = comments.iter().position(|comment| comment.id == id) {
                    comments.remove(index);
                    removed_from_line = Some((*line, comments.is_empty()));
                    break;
                }
            }
            if let Some((line, emptied)) = removed_from_line {
                if emptied {
                    review.line_comments.remove(&line);
                }
                return true;
            }
        }

        false
    }

    /// Load or create a session for a commit range (used by revisions and commit selection).
    pub(in crate::app) fn new_commit_range_session(
        vcs_info: &VcsInfo,
        commit_ids: &[String],
    ) -> ReviewSession {
        Self::new_range_session(vcs_info, commit_ids, SessionDiffSource::CommitRange)
    }

    pub(in crate::app) fn new_revision_session(
        vcs_info: &VcsInfo,
        commit_ids: &[String],
        revision_spec: &str,
    ) -> ReviewSession {
        let mut session = Self::new_commit_range_session(vcs_info, commit_ids);
        session.revision_spec = Some(revision_spec.to_string());
        session
    }

    pub(in crate::app) fn new_staged_unstaged_and_commits_session(
        vcs_info: &VcsInfo,
        commit_ids: &[String],
    ) -> ReviewSession {
        Self::new_range_session(
            vcs_info,
            commit_ids,
            SessionDiffSource::StagedUnstagedAndCommits,
        )
    }

    fn new_range_session(
        vcs_info: &VcsInfo,
        commit_ids: &[String],
        diff_source: SessionDiffSource,
    ) -> ReviewSession {
        let mut session = ReviewSession::new(
            vcs_info.root_path.clone(),
            commit_ids.last().expect("non-empty commit range").clone(),
            vcs_info.branch_name.clone(),
            diff_source,
        );
        session.commit_range = Some(commit_ids.to_vec());
        session
    }

    pub(in crate::app) fn new_local_session(
        vcs_info: &VcsInfo,
        diff_source: SessionDiffSource,
    ) -> ReviewSession {
        ReviewSession::new(
            vcs_info.root_path.clone(),
            vcs_info.head_commit.clone(),
            vcs_info.branch_name.clone(),
            diff_source,
        )
    }

    pub(in crate::app) fn activate_pr_session(
        opened: &crate::forge::pr_open::OpenedPullRequest,
        preferred_previous: Option<crate::persistence::storage::PreferredPreviousPr<'_>>,
    ) -> Result<crate::persistence::storage::ActiveSession> {
        crate::persistence::storage::activate_session(
            &opened.session,
            None,
            preferred_previous,
            crate::persistence::storage::ActivationMode::Open,
            |previous| {
                previous
                    .map(|previous| {
                        Self::reviewed_state_carried_forward(
                            previous,
                            opened.session.clone(),
                            &opened.diff_files,
                            &opened.commits,
                        )
                    })
                    .unwrap_or_else(|| opened.session.clone())
            },
        )
    }

    pub(in crate::app) fn reviewed_state_carried_forward(
        previous: &ReviewSession,
        next: ReviewSession,
        diff_files: &[DiffFile],
        commits: &[crate::forge::traits::PullRequestCommit],
    ) -> ReviewSession {
        let file_by_path: HashMap<_, _> = diff_files
            .iter()
            .map(|file| (file.display_path().clone(), file))
            .collect();
        let mut files: HashMap<PathBuf, FileReview> = next
            .files
            .into_iter()
            .map(|(path, review)| {
                Self::file_review_carried_forward(path, review, previous, &file_by_path)
            })
            .collect();
        // Commit messages are not forge diff files, so the loop above never
        // sees them. A commit that is still in the PR has the same message
        // (same oid), so its pseudo-file's review carries over unchanged;
        // entries of removed commits are dropped.
        for commit in commits {
            let path = DiffFile::commit_message_path(&commit.short_oid);
            if let Some(review) = previous.files.get(&path) {
                let mut carried = review.clone();
                carried.file_comments.retain(|comment| !comment.is_locked());
                carried.line_comments = Self::line_draft_comments_carried_forward(review);
                files.insert(path, carried);
            }
        }
        let review_comments = previous
            .review_comments
            .iter()
            .filter(|comment| !comment.is_locked())
            .cloned()
            .collect();

        // The description is PR metadata, not part of the head's diff, so its
        // reviewed mark carries over to the new head unconditionally.
        ReviewSession {
            files,
            review_comments,
            pr_description_reviewed: previous.pr_description_reviewed,
            ..next
        }
    }

    fn file_review_carried_forward(
        path: PathBuf,
        review: FileReview,
        previous: &ReviewSession,
        file_by_path: &HashMap<PathBuf, &DiffFile>,
    ) -> (PathBuf, FileReview) {
        let Some(file) = file_by_path.get(&path) else {
            return (path, review);
        };
        let Some(previous_review) = previous.files.get(&path) else {
            return (path, review);
        };

        let unchanged_file = previous_review.content_hash == Some(file.content_hash);
        let valid_hunks: HashSet<_> = file.hunk_review_keys().into_iter().collect();
        let reviewed_hunks = previous_review
            .reviewed_hunks
            .iter()
            .filter(|key| valid_hunks.contains(*key))
            .cloned()
            .collect();
        let (file_comments, line_comments) = if unchanged_file {
            (
                previous_review
                    .file_comments
                    .iter()
                    .filter(|comment| !comment.is_locked())
                    .cloned()
                    .collect(),
                Self::line_draft_comments_carried_forward(previous_review),
            )
        } else {
            (review.file_comments, review.line_comments)
        };

        (
            path,
            FileReview {
                reviewed: unchanged_file && previous_review.reviewed,
                reviewed_hunks,
                file_comments,
                line_comments,
                ..review
            },
        )
    }

    fn line_draft_comments_carried_forward(
        previous_review: &FileReview,
    ) -> HashMap<u32, Vec<Comment>> {
        previous_review
            .line_comments
            .iter()
            .filter_map(|(line, comments)| {
                let drafts: Vec<_> = comments
                    .iter()
                    .filter(|comment| !comment.is_locked())
                    .cloned()
                    .collect();
                (!drafts.is_empty()).then_some((*line, drafts))
            })
            .collect()
    }
}

/// What [`App::reload_persisted_session`] merged from disk.
#[derive(Debug, Default, Clone, Copy)]
struct PersistedReload {
    /// Comments added by another writer.
    added: usize,
    /// Every merged change, including external deletions and edits, which
    /// need a redraw even though they add nothing.
    changed: usize,
}
