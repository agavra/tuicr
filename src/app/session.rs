use super::*;
use crate::model::review_marks::FileCompletion;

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

    pub(in crate::app) fn reset_persisted_session_tracking(&mut self) -> Result<()> {
        // The session now tracked is the one on disk; the previous one's
        // unsaved state must not make this one look dirty.
        self.dirty = false;
        let path = crate::persistence::storage::session_path(&self.session).ok();
        let state = path
            .as_deref()
            .filter(|path| path.exists())
            .and_then(|path| SessionFileState::from_path(path).ok());
        // Track the new file before the load below can fail.
        self.session_path = path.clone();
        self.session_file_state = state;
        self.persisted_session_snapshot = match path.filter(|path| path.exists()) {
            Some(path) => crate::persistence::storage::load_session(&path)?,
            None => self.session.clone(),
        };
        if let Err(e) = self.ensure_ephemeral_session_file() {
            self.set_warning(format!("Failed to initialize review session file: {e}"));
        }
        Ok(())
    }

    /// After a failed save (`SessionTargetChanged`) the cached path is stale:
    /// re-resolve it so the next autosave targets the file this identity now
    /// names. The snapshot and `dirty` are kept, so the next save merges the new
    /// file's contents in as external changes.
    pub(in crate::app) fn reresolve_pr_session_path(&mut self) {
        if self.session.pr_session_key.is_none() {
            return;
        }
        let Some(cached) = self.session_path.clone() else {
            return;
        };
        let Ok(resolved) = crate::persistence::storage::session_path(&self.session) else {
            return;
        };
        if resolved == cached {
            return;
        }
        // Keep the old snapshot as the merge base: the new file's contents are
        // then external changes to merge, not local deletions.
        self.session_file_state = None;
        // Move the active registration with the path (one entry per pid), so
        // `review delete` still sees the open review as active before the
        // next save.
        self.mark_current_session_active_at(&resolved);
        self.session_path = Some(resolved);
    }

    fn mark_session_saved(&mut self, path: PathBuf, saved: ReviewSession) {
        self.session = saved.clone();
        let state = SessionFileState::from_path(&path).ok();
        self.observe_persisted_session(path, state, saved);
        self.dirty = false;
    }

    fn observe_persisted_session(
        &mut self,
        path: PathBuf,
        state: Option<SessionFileState>,
        snapshot: ReviewSession,
    ) {
        self.session_path = Some(path);
        self.session_file_state = state;
        self.persisted_session_snapshot = snapshot;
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
        let path = self.session_path_or_resolve()?;

        if path.exists() {
            if self.session.pr_session_key.is_some() {
                crate::persistence::storage::reindex_session(&self.session, &path)?;
            }
            if self.ephemeral_session_paths.contains(&path) {
                let saved_path = self.save_current_session_merging_external()?;
                return Ok(Some(saved_path));
            }
            self.session_file_state = SessionFileState::from_path(&path).ok();
            self.mark_current_session_active_at(&path);
            return Ok(None);
        }

        let saved_path = self.save_current_session_merging_external()?;
        self.ephemeral_session_paths.insert(saved_path.clone());
        Ok(Some(saved_path))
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
        self.session.clear_for_deleted_review();
        self.session_path = None;
        self.session_file_state = None;
        self.persisted_session_snapshot = self.session.clone();
        self.ephemeral_session_paths.insert(path.to_path_buf());
        self.dirty = false;
        self.rebuild_annotations();
    }

    /// Save the reviewed marks just changed. A file left without marks or
    /// comments is removed by [`Self::cleanup_empty_ephemeral_sessions`].
    /// A failed save reports the error and leaves the session dirty, so the
    /// next save or quit retries. Marks stay unsaved while
    /// [`Self::save_would_drop_comments`].
    pub(in crate::app) fn autosave_marks(&mut self) {
        if !self.dirty || self.save_would_drop_comments() {
            return;
        }
        match self.save_current_session_merging_external() {
            Ok(path) => {
                self.ephemeral_session_paths.insert(path);
            }
            Err(e) => self.set_error(format!("Reviewed mark not saved: {e}")),
        }
    }

    /// True while the session file holds a comment that is gone from this
    /// review, as after `:clear`.
    pub fn save_would_drop_comments(&self) -> bool {
        let current = Self::collect_stored_comments(&self.session);
        Self::collect_stored_comments(&self.persisted_session_snapshot)
            .keys()
            .any(|id| !current.contains_key(id))
    }

    /// Save unsaved changes and quit. Comments another process wrote to the
    /// file since the last poll are merged in. A file left without marks or
    /// comments is removed by [`Self::cleanup_empty_ephemeral_sessions`].
    /// A failed save reports the error and stays open.
    pub fn save_and_quit(&mut self) {
        match self.save_current_session_merging_external() {
            Ok(path) => {
                self.ephemeral_session_paths.insert(path);
                self.should_quit = true;
            }
            Err(e) => self.set_error(format!("Save failed: {e} (:q! to quit without saving)")),
        }
    }

    pub fn save_current_session_merging_external(&mut self) -> Result<PathBuf> {
        let base = &self.persisted_session_snapshot;
        let (path, saved, _changed) = crate::persistence::storage::save_session_by_identity(
            &self.session,
            self.session_path.as_deref(),
            |persisted| {
                let mut merged = self.session.clone();
                if let Some(latest) = persisted.as_ref() {
                    Self::merge_external_session_changes(&mut merged, base, latest);
                }
                merged.updated_at = Utc::now();
                Ok((merged, ()))
            },
        )?;
        self.mark_session_saved(path.clone(), saved);
        self.mark_current_session_active_at(&path);
        self.rebuild_annotations();
        Ok(path)
    }

    /// Compute against the latest persisted destination under the write lock,
    /// publishing neither the imported marks nor external changes on failure.
    pub(in crate::app) fn persist_applied_review_marks(
        &mut self,
        source: &ReviewSession,
    ) -> Result<crate::model::review_marks::AppliedReviewMarks> {
        let completion = if self.complete_file_on_hunks {
            FileCompletion::AllHunksReviewed
        } else {
            FileCompletion::ExplicitOnly
        };
        let (path, saved, applied) = crate::persistence::storage::save_session_by_identity(
            &self.session,
            self.session_path.as_deref(),
            |persisted| {
                let mut merged = self.session.clone();
                if let Some(latest) = persisted.as_ref() {
                    Self::merge_external_session_changes(
                        &mut merged,
                        &self.persisted_session_snapshot,
                        latest,
                    );
                }
                let applied = crate::model::review_marks::apply_review_marks(
                    source,
                    &mut merged,
                    &self.diff_files,
                    completion,
                );
                if applied.files + applied.hunks > 0 {
                    merged.updated_at = Utc::now();
                }
                Ok((merged, applied))
            },
        )?;
        self.mark_session_saved(path.clone(), saved);
        self.mark_current_session_active_at(&path);
        self.ephemeral_session_paths.insert(path);
        Ok(applied)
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
        Self::merge_external_session_changes(&mut self.session, &base, &saved);
        let state = SessionFileState::from_path(&path).ok();
        self.observe_persisted_session(path.clone(), state, saved);
        self.mark_current_session_active_at(&path);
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
        self.mark_session_saved(path.clone(), saved);
        self.mark_current_session_active_at(&path);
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

    fn mark_current_session_active_at(&mut self, path: &Path) {
        if let Err(e) = crate::persistence::storage::mark_session_active(&self.session, path) {
            self.set_warning(format!("Failed to mark active review session: {e}"));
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
        self.observe_persisted_session(path, Some(state), latest);
        if changed > 0 {
            self.rebuild_annotations();
        }
        let after_count = Self::comment_count(&self.session);
        Ok(PersistedReload {
            added: after_count.saturating_sub(before_count),
            changed,
        })
    }

    fn merge_external_marks<T: Ord + Clone>(
        current: &mut std::collections::BTreeSet<T>,
        base: Option<&std::collections::BTreeSet<T>>,
        latest: &std::collections::BTreeSet<T>,
    ) -> usize {
        let empty = std::collections::BTreeSet::new();
        let base = base.unwrap_or(&empty);
        let removed = base
            .difference(latest)
            .filter(|key| current.remove(*key))
            .count();
        let added = latest
            .difference(base)
            .filter(|key| current.insert((*key).clone()))
            .count();
        removed + added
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

            // Files saved before content hashes have no hash to derive the flag from below.
            let base_reviewed = base.files.get(path).map(|review| review.reviewed);
            if let Some(current_review) = current.files.get_mut(path)
                && current_review.content_hash.is_none()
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
                && current_review.content_hash.is_none()
                && !current_review.reviewed
                && latest_review.reviewed
            {
                current_review.reviewed = true;
                changed += 1;
            }

            if let Some(current_review) = current.files.get_mut(path) {
                let base_review = base.files.get(path);
                changed += Self::merge_external_marks(
                    &mut current_review.reviewed_hunks,
                    base_review.map(|review| &review.reviewed_hunks),
                    &latest_review.reviewed_hunks,
                );
                changed += Self::merge_external_marks(
                    &mut current_review.reviewed_diffs,
                    base_review.map(|review| &review.reviewed_diffs),
                    &latest_review.reviewed_diffs,
                );
                // Coverage is immutable evidence for an active diff mark.
                // Merge additions only after marks, so an external unmark or
                // a local unmark against stale disk also removes its evidence.
                current_review
                    .reviewed_diff_hunks
                    .retain(|hash, _| current_review.reviewed_diffs.contains(hash));
                for (hash, keys) in &latest_review.reviewed_diff_hunks {
                    if current_review.is_diff_reviewed(*hash) {
                        let coverage = current_review.reviewed_diff_hunks.entry(*hash).or_default();
                        let before = coverage.len();
                        coverage.extend(keys.iter().cloned());
                        changed += coverage.len() - before;
                    }
                }
                current_review.derive_reviewed_from_diffs();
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
    pub(in crate::app) fn load_or_create_commit_range_session(
        vcs_info: &VcsInfo,
        commit_ids: &[String],
    ) -> ReviewSession {
        Self::load_or_create_range_session(vcs_info, commit_ids, SessionDiffSource::CommitRange)
    }

    /// Session for a `-r` review: the one saved for these exact commits, else
    /// the latest one opened with the same expression, carried over to these
    /// commits. `App::build` then resets the marks of files whose diff changed.
    pub(in crate::app) fn load_or_create_revision_session(
        vcs_info: &VcsInfo,
        commit_ids: &[String],
        revision_spec: &str,
    ) -> ReviewSession {
        let newest_commit_id = commit_ids.last().unwrap().clone();
        let branch_name = vcs_info.branch_name.as_deref();
        let exact = load_latest_session_for_context(
            &vcs_info.root_path,
            branch_name,
            &newest_commit_id,
            SessionDiffSource::CommitRange,
            Some(commit_ids),
        )
        .ok()
        .flatten();
        let earlier = || {
            crate::persistence::load_latest_session_for_revision_spec(
                &vcs_info.root_path,
                branch_name,
                SessionDiffSource::CommitRange,
                revision_spec,
            )
            .ok()
            .flatten()
        };
        let mut session = if let Some((_, session)) = exact {
            session
        } else if let Some((_, earlier)) = earlier() {
            ReviewSession {
                id: uuid::Uuid::new_v4().to_string(),
                base_commit: newest_commit_id,
                commit_range: Some(commit_ids.to_vec()),
                updated_at: Utc::now(),
                ..earlier
            }
        } else {
            Self::load_or_create_commit_range_session(vcs_info, commit_ids)
        };
        session.revision_spec = Some(revision_spec.to_string());
        session
    }

    pub(in crate::app) fn load_or_create_staged_unstaged_and_commits_session(
        vcs_info: &VcsInfo,
        commit_ids: &[String],
    ) -> ReviewSession {
        Self::load_or_create_range_session(
            vcs_info,
            commit_ids,
            SessionDiffSource::StagedUnstagedAndCommits,
        )
    }

    fn load_or_create_range_session(
        vcs_info: &VcsInfo,
        commit_ids: &[String],
        diff_source: SessionDiffSource,
    ) -> ReviewSession {
        let newest_commit_id = commit_ids.last().unwrap().clone();
        let loaded = load_latest_session_for_context(
            &vcs_info.root_path,
            vcs_info.branch_name.as_deref(),
            &newest_commit_id,
            diff_source,
            Some(commit_ids),
        )
        .ok()
        .and_then(|found| found.map(|(_path, session)| session));

        let mut session = loaded.unwrap_or_else(|| {
            let mut s = ReviewSession::new(
                vcs_info.root_path.clone(),
                newest_commit_id,
                vcs_info.branch_name.clone(),
                diff_source,
            );
            s.commit_range = Some(commit_ids.to_vec());
            s
        });

        if session.commit_range.is_none() {
            session.commit_range = Some(commit_ids.to_vec());
            session.updated_at = chrono::Utc::now();
        }
        session
    }

    pub(in crate::app) fn load_or_create_session(
        vcs_info: &VcsInfo,
        diff_source: SessionDiffSource,
    ) -> ReviewSession {
        let new_session = || {
            ReviewSession::new(
                vcs_info.root_path.clone(),
                vcs_info.head_commit.clone(),
                vcs_info.branch_name.clone(),
                diff_source,
            )
        };

        let Ok(found) = load_latest_session_for_context(
            &vcs_info.root_path,
            vcs_info.branch_name.as_deref(),
            &vcs_info.head_commit,
            diff_source,
            None,
        ) else {
            return new_session();
        };

        let Some((_path, mut session)) = found else {
            return new_session();
        };

        let mut updated = false;
        if session.branch_name.is_none() && vcs_info.branch_name.is_some() {
            session.branch_name = vcs_info.branch_name.clone();
            updated = true;
        }

        if vcs_info.branch_name.is_some() && session.base_commit != vcs_info.head_commit {
            session.base_commit = vcs_info.head_commit.clone();
            updated = true;
        }

        if updated {
            session.updated_at = chrono::Utc::now();
        }

        session
    }

    /// Same PR (host spelling-insensitive) at the same head.
    fn persisted_key_matches(
        persisted: &ReviewSession,
        key: &crate::forge::traits::PrSessionKey,
    ) -> bool {
        persisted.pr_session_key.as_ref().is_some_and(|found| {
            crate::slug::same_pr_identity(found, key) && found.head_sha == key.head_sha
        })
    }

    /// Materialize a PR session from an already-opened PR. Reattaches the
    /// most recent persisted session for the same head SHA when present so
    /// reviewed markers and local comments survive a reopen.
    fn load_pr_session_for_opened(
        opened: &crate::forge::pr_open::OpenedPullRequest,
    ) -> Result<Option<ReviewSession>> {
        let key = opened.key.clone();
        let mut persisted = match crate::persistence::load_pr_session(&key)? {
            Some((_path, persisted)) if Self::persisted_key_matches(&persisted, &key) => persisted,
            _ => {
                let path = crate::persistence::storage::session_path(&opened.session)?;
                if !path.exists() {
                    return Ok(None);
                }
                let persisted = crate::persistence::storage::load_session(&path).map_err(|e| {
                    TuicrError::CorruptedSession(format!(
                        "failed to load PR session {}: {e}",
                        path.display()
                    ))
                })?;
                if !Self::persisted_key_matches(&persisted, &key) {
                    return Ok(None);
                }
                persisted
            }
        };

        // Re-register diff files against the loaded session so any new files
        // in the PR appear with content_hash tracking, and any deleted files
        // simply stop appearing in the file list.
        // Strict subset sessions are reloaded through a full PR diff first, so
        // pruning here would discard hunk keys hidden by the active selector.
        let preserve_hunks = Self::is_strict_commit_selection(
            persisted.commit_selection_range,
            opened.commits.len(),
        );
        Self::register_diff_files(&mut persisted, &opened.diff_files, preserve_hunks);
        Ok(Some(ReviewSession {
            pr_session_key: Some(key),
            diff_source: SessionDiffSource::PullRequest,
            updated_at: chrono::Utc::now(),
            ..persisted
        }))
    }

    pub(in crate::app) fn opened_pr_with_persisted_session(
        opened: crate::forge::pr_open::OpenedPullRequest,
    ) -> Result<crate::forge::pr_open::OpenedPullRequest> {
        if let Some(session) = Self::load_pr_session_for_opened(&opened)? {
            return Ok(crate::forge::pr_open::OpenedPullRequest { session, ..opened });
        }
        // First open since the head moved: carry the old head's review forward,
        // as an in-app reload at a new head does. Best-effort: an unreadable
        // old-head session must not block the PR, so it opens fresh instead.
        match crate::persistence::load_previous_head_pr_session(&opened.key) {
            Ok(Some(previous)) => {
                let session = Self::reviewed_state_carried_forward(
                    &previous,
                    opened.session.clone(),
                    &opened.diff_files,
                    &opened.commits,
                );
                Ok(crate::forge::pr_open::OpenedPullRequest { session, ..opened })
            }
            Ok(None) | Err(_) => Ok(opened),
        }
    }

    pub(in crate::app) fn opened_pr_with_new_head_session(
        &mut self,
        opened: crate::forge::pr_open::OpenedPullRequest,
    ) -> Result<crate::forge::pr_open::OpenedPullRequest> {
        self.save_current_session_merging_external()?;
        let previous_session = self.session.clone();
        let mut fresh_session = opened.session.clone();
        self.seed_configured_visibility(&mut fresh_session);
        let session = match Self::load_pr_session_for_opened(&opened)? {
            Some(session) => session,
            None => Self::reviewed_state_carried_forward(
                &previous_session,
                fresh_session,
                &opened.diff_files,
                &opened.commits,
            ),
        };
        Ok(crate::forge::pr_open::OpenedPullRequest { session, ..opened })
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
        let mut reviewed_hunks = previous_review.reviewed_hunks.clone();
        // No marks means nothing to carry, so skip hashing the file's hunks.
        if !reviewed_hunks.is_empty() {
            let valid_hunks: HashSet<_> = file.hunk_review_keys().into_iter().collect();
            reviewed_hunks.retain(|key| valid_hunks.contains(key));
        }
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
                reviewed: previous_review.is_diff_reviewed(file.content_hash),
                reviewed_diffs: previous_review.reviewed_diffs.clone(),
                reviewed_diff_hunks: previous_review.reviewed_diff_hunks.clone(),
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
