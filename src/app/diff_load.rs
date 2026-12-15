use super::*;

/// Normalize a `--path` filter to a repo-relative pathspec.
/// `.`/`./` match the whole working tree; strip leading `./` segments and
/// trailing `/` so shell-style relative paths match display paths.
fn normalize_path_filter(path: &str) -> Option<String> {
    let mut path = path.trim_end_matches('/');
    while let Some(stripped) = path.strip_prefix("./") {
        path = stripped.trim_end_matches('/');
    }
    if path == "." {
        return None;
    }
    Some(path.to_string())
}

impl App {
    pub(in crate::app) fn staged_commit_entry() -> CommitInfo {
        CommitInfo {
            id: STAGED_SELECTION_ID.to_string(),
            short_id: "STAGED".to_string(),
            branch_name: None,
            summary: "Staged changes".to_string(),
            body: None,
            author: String::new(),
            time: Utc::now(),
        }
    }

    pub(in crate::app) fn unstaged_commit_entry() -> CommitInfo {
        CommitInfo {
            id: UNSTAGED_SELECTION_ID.to_string(),
            short_id: "UNSTAGED".to_string(),
            branch_name: None,
            summary: "Unstaged changes".to_string(),
            body: None,
            author: String::new(),
            time: Utc::now(),
        }
    }

    /// If we are viewing a single commit, insert a "Commit Message" DiffFile at index 0.
    ///
    /// The synthetic path embeds the commit's short id (`Commit Message (<sha>)`)
    /// so that comments on different commits' messages get distinct session keys
    /// (the session indexes comments by path) and the exported review records
    /// which commit each commit-message comment belongs to.
    pub(in crate::app) fn insert_commit_message_if_single(&mut self) {
        self.diff_files.retain(|f| !f.is_commit_message);

        let commit = if let Some((start, end)) = self.commit_selection_range {
            if start == end {
                self.review_commits.get(start)
            } else {
                None
            }
        } else if self.review_commits.len() == 1 {
            self.review_commits.first()
        } else {
            None
        };

        let Some(commit) = commit else { return };
        if Self::is_special_commit(commit) {
            return;
        }

        let mut full_message = commit.summary.clone();
        if let Some(ref body) = commit.body {
            full_message.push('\n');
            full_message.push('\n');
            full_message.push_str(body);
        }

        let diff_lines: Vec<DiffLine> = full_message
            .lines()
            .enumerate()
            .map(|(i, line)| DiffLine {
                origin: LineOrigin::Context,
                content: line.to_string(),
                old_lineno: None,
                new_lineno: Some(i as u32 + 1),
                raw_content: None,
                highlighted_spans: None,
                stage: None,
            })
            .collect();
        let line_count = diff_lines.len() as u32;
        let hunks = vec![DiffHunk {
            header: String::new(),
            lines: diff_lines,
            old_start: 0,
            old_count: 0,
            new_start: 1,
            new_count: line_count,
        }];
        let content_hash = DiffFile::compute_content_hash(&hunks);
        let commit_msg_file = DiffFile {
            old_path: None,
            new_path: Some(DiffFile::commit_message_path(&commit.short_id)),
            status: FileStatus::Added,
            hunks,
            is_binary: false,
            is_too_large: false,
            is_commit_message: true,
            content_hash,
        };
        self.diff_files.insert(0, commit_msg_file);
        self.session.add_diff_file(&self.diff_files[0]);
    }

    /// Which of the "Staged changes" and "Unstaged changes" rows a commit
    /// list should carry, given the tree's real `status`.
    ///
    /// Git always carries both, so the two rows sit at fixed offsets whatever
    /// the tree holds: a side emptying never shifts the commits below it, and
    /// picking an empty side opens an empty review that says so. Other
    /// backends keep a row only while its side has changes. Jujutsu has no
    /// staging index, and Mercurial has nothing to stage.
    ///
    /// This decides rows only. Callers that pick a default diff source or
    /// report "nothing to review" read the real status instead.
    pub(in crate::app) fn worktree_row_status(
        vcs_type: VcsType,
        status: VcsChangeStatus,
    ) -> VcsChangeStatus {
        match vcs_type {
            VcsType::Git => VcsChangeStatus {
                staged: true,
                unstaged: true,
            },
            _ => status,
        }
    }

    /// Where the selector cursor starts: on the first row that has something
    /// to review. Git keeps both working-tree rows even when they are empty
    /// (`worktree_row_status`), so row 0 can be an empty side, and `Enter`
    /// there would open an empty review rather than the newest commit.
    ///
    /// `status` is the tree's real status. Preference follows the row order:
    /// unstaged, then staged, then the first commit.
    pub(in crate::app) fn initial_selector_cursor(
        rows: &[CommitInfo],
        status: VcsChangeStatus,
    ) -> usize {
        let unstaged = status
            .unstaged
            .then(|| rows.iter().position(Self::is_unstaged_commit))
            .flatten();
        let staged = || {
            status
                .staged
                .then(|| rows.iter().position(Self::is_staged_commit))
                .flatten()
        };
        let first_commit = || rows.iter().position(|row| !Self::is_special_commit(row));
        unstaged.or_else(staged).or_else(first_commit).unwrap_or(0)
    }

    pub(in crate::app) fn is_staged_commit(commit: &CommitInfo) -> bool {
        commit.id == STAGED_SELECTION_ID
    }

    pub(in crate::app) fn is_unstaged_commit(commit: &CommitInfo) -> bool {
        commit.id == UNSTAGED_SELECTION_ID
    }

    pub(in crate::app) fn is_special_commit(commit: &CommitInfo) -> bool {
        Self::is_staged_commit(commit) || Self::is_unstaged_commit(commit)
    }

    pub(in crate::app) fn special_commit_count(&self) -> usize {
        self.commit_list
            .iter()
            .take_while(|commit| Self::is_special_commit(commit))
            .count()
    }

    pub(in crate::app) fn loaded_history_commit_count(&self) -> usize {
        self.commit_list
            .len()
            .saturating_sub(self.special_commit_count())
    }

    pub(in crate::app) fn filter_ignored_diff_files(
        repo_root: &Path,
        diff_files: Vec<DiffFile>,
    ) -> Vec<DiffFile> {
        crate::tuicrignore::filter_diff_files(repo_root, diff_files)
    }

    fn filter_by_path(diff_files: Vec<DiffFile>, path: &str) -> Vec<DiffFile> {
        let Some(path) = normalize_path_filter(path) else {
            return diff_files;
        };
        diff_files
            .into_iter()
            .filter(|f| {
                let display = f.display_path().to_string_lossy();
                display == path.as_str() || display.starts_with(&format!("{path}/"))
            })
            .collect()
    }

    fn require_non_empty_diff_files(diff_files: Vec<DiffFile>) -> Result<Vec<DiffFile>> {
        if diff_files.is_empty() {
            return Err(TuicrError::NoChanges);
        }
        Ok(diff_files)
    }

    pub(in crate::app) fn get_working_tree_diff_with_ignore(
        vcs: &dyn VcsBackend,
        repo_root: &Path,
        highlighter: &SyntaxHighlighter,
        options: DiffLoadOptions<'_>,
    ) -> Result<Vec<DiffFile>> {
        let diff_files = crate::profile::time_with(
            "diff.load_working_tree",
            || vcs.get_working_tree_diff(highlighter),
            profile_diff_result,
        )?;
        let diff_files = Self::filter_ignored_diff_files(repo_root, diff_files);
        let diff_files = if let Some(path) = options.path_filter {
            Self::filter_by_path(diff_files, path)
        } else {
            diff_files
        };
        let mut diff_files = Self::require_non_empty_diff_files(diff_files)?;
        if options.staged_markers
            && let Some((staged, unstaged)) =
                Self::stage_mark_side_diffs(vcs, repo_root, options.path_filter)
        {
            crate::vcs::stage_marks::apply_stage_marks(&mut diff_files, &staged, &unstaged);
        }
        Ok(diff_files)
    }

    /// The staged and unstaged diffs that decide the stage marks
    /// (`crate::vcs::stage_marks`), filtered by `.tuicrignore` and the path
    /// filter exactly like the reviewed diff, so excluded files never reach the
    /// marker pass. Every caller of `get_working_tree_diff_with_ignore` loads a
    /// staged-plus-unstaged review. Backends without an index (jj, Mercurial),
    /// or a failed fetch, return `None` and leave lines unmarked.
    pub(in crate::app) fn stage_mark_side_diffs(
        vcs: &dyn VcsBackend,
        repo_root: &Path,
        path_filter: Option<&str>,
    ) -> Option<(Vec<DiffFile>, Vec<DiffFile>)> {
        let side = |result: Result<Vec<DiffFile>>| match result {
            Ok(files) => Some(files),
            Err(TuicrError::NoChanges) => Some(Vec::new()),
            Err(_) => None,
        };
        // Staged first: a backend without an index fails here, before
        // `get_unstaged_diff_with_ignore` could fall back to the whole working
        // tree and mark every line unstaged.
        let staged = side(Self::get_staged_diff_with_ignore(
            vcs,
            repo_root,
            probe_highlighter(),
            path_filter,
        ))?;
        let unstaged = side(Self::get_unstaged_diff_with_ignore(
            vcs,
            repo_root,
            probe_highlighter(),
            path_filter,
        ))?;
        Some((staged, unstaged))
    }

    pub(in crate::app) fn get_staged_diff_with_ignore(
        vcs: &dyn VcsBackend,
        repo_root: &Path,
        highlighter: &SyntaxHighlighter,
        path_filter: Option<&str>,
    ) -> Result<Vec<DiffFile>> {
        let diff_files = crate::profile::time_with(
            "diff.load_staged",
            || vcs.get_staged_diff(highlighter),
            profile_diff_result,
        )?;
        let diff_files = Self::filter_ignored_diff_files(repo_root, diff_files);
        let diff_files = if let Some(path) = path_filter {
            Self::filter_by_path(diff_files, path)
        } else {
            diff_files
        };
        Self::require_non_empty_diff_files(diff_files)
    }

    pub(in crate::app) fn get_unstaged_diff_with_ignore(
        vcs: &dyn VcsBackend,
        repo_root: &Path,
        highlighter: &SyntaxHighlighter,
        path_filter: Option<&str>,
    ) -> Result<Vec<DiffFile>> {
        let diff_files = match crate::profile::time_with(
            "diff.load_unstaged",
            || vcs.get_unstaged_diff(highlighter),
            profile_diff_result,
        ) {
            Ok(diff_files) => diff_files,
            Err(TuicrError::UnsupportedOperation(_)) => crate::profile::time_with(
                "diff.load_unstaged_fallback_working_tree",
                || vcs.get_working_tree_diff(highlighter),
                profile_diff_result,
            )?,
            Err(e) => return Err(e),
        };
        let diff_files = Self::filter_ignored_diff_files(repo_root, diff_files);
        let diff_files = if let Some(path) = path_filter {
            Self::filter_by_path(diff_files, path)
        } else {
            diff_files
        };
        Self::require_non_empty_diff_files(diff_files)
    }

    pub(in crate::app) fn get_commit_range_diff_with_ignore(
        vcs: &dyn VcsBackend,
        repo_root: &Path,
        revision_range: &ResolvedRevisionRange<'_>,
        highlighter: &SyntaxHighlighter,
        path_filter: Option<&str>,
    ) -> Result<Vec<DiffFile>> {
        let diff_files = crate::profile::time_with(
            "diff.load_commit_range",
            || vcs.get_commit_range_diff(revision_range, highlighter),
            profile_diff_result,
        )?;
        let diff_files = Self::filter_ignored_diff_files(repo_root, diff_files);
        let diff_files = if let Some(path) = path_filter {
            Self::filter_by_path(diff_files, path)
        } else {
            diff_files
        };
        Self::require_non_empty_diff_files(diff_files)
    }

    pub(in crate::app) fn get_working_tree_with_commits_diff_with_ignore(
        vcs: &dyn VcsBackend,
        repo_root: &Path,
        revision_range: &ResolvedRevisionRange<'_>,
        highlighter: &SyntaxHighlighter,
        path_filter: Option<&str>,
    ) -> Result<Vec<DiffFile>> {
        let diff_files = crate::profile::time_with(
            "diff.load_working_tree_with_commits",
            || vcs.get_working_tree_with_range_diff(revision_range, highlighter),
            profile_diff_result,
        )?;
        let diff_files = Self::filter_ignored_diff_files(repo_root, diff_files);
        let diff_files = if let Some(path) = path_filter {
            Self::filter_by_path(diff_files, path)
        } else {
            diff_files
        };
        Self::require_non_empty_diff_files(diff_files)
    }

    /// Resolve the staged/unstaged status the commit selector renders.
    ///
    /// When `.gitignore`/`.tuicrignore` rules are present the cheap probe alone
    /// can't be trusted — a file the probe sees may be ignored. To verify
    /// without paying the full-diff cost, we ask the backend for just the
    /// changed paths and filter them through the same ignore rules. Backends
    /// that don't expose a path probe fall back to parsing the full diff.
    pub(in crate::app) fn get_change_status_with_ignore(
        vcs: &dyn VcsBackend,
        repo_root: &Path,
        highlighter: &SyntaxHighlighter,
        path_filter: Option<&str>,
    ) -> Result<VcsChangeStatus> {
        // Jujutsu has no staging index: its working copy is represented by `@`.
        // Probing the generic unstaged fallback would classify `jj diff` as
        // "Unstaged changes" and duplicate the `@` row in the selector.
        if vcs.info().vcs_type == VcsType::Jujutsu {
            return Ok(VcsChangeStatus {
                staged: false,
                unstaged: false,
            });
        }

        if path_filter.is_none() {
            match vcs.get_change_status() {
                Ok(status) => {
                    if !crate::tuicrignore::has_tuicrignore(repo_root) {
                        return Ok(status);
                    }
                    return Self::verify_status_against_ignore(
                        vcs,
                        repo_root,
                        highlighter,
                        path_filter,
                        status,
                    );
                }
                Err(TuicrError::UnsupportedOperation(_)) => {}
                Err(e) => return Err(e),
            }
        }

        Self::verify_status_against_ignore(
            vcs,
            repo_root,
            highlighter,
            path_filter,
            VcsChangeStatus {
                staged: true,
                unstaged: true,
            },
        )
    }

    /// Refine `assumed_status` by checking each side actually has at least one
    /// non-ignored, non-filtered path. Tries the cheap path probe first; falls
    /// back to parsing the full diff for backends that don't implement it.
    fn verify_status_against_ignore(
        vcs: &dyn VcsBackend,
        repo_root: &Path,
        highlighter: &SyntaxHighlighter,
        path_filter: Option<&str>,
        assumed_status: VcsChangeStatus,
    ) -> Result<VcsChangeStatus> {
        let staged = if assumed_status.staged {
            Self::side_has_visible_changes(
                vcs,
                repo_root,
                highlighter,
                path_filter,
                ChangeKind::Staged,
            )?
        } else {
            false
        };
        let unstaged = if assumed_status.unstaged {
            Self::side_has_visible_changes(
                vcs,
                repo_root,
                highlighter,
                path_filter,
                ChangeKind::Unstaged,
            )?
        } else {
            false
        };
        Ok(VcsChangeStatus { staged, unstaged })
    }

    fn side_has_visible_changes(
        vcs: &dyn VcsBackend,
        repo_root: &Path,
        highlighter: &SyntaxHighlighter,
        path_filter: Option<&str>,
        kind: ChangeKind,
    ) -> Result<bool> {
        match vcs.list_changed_paths(kind) {
            Ok(paths) => Ok(Self::any_path_survives_filters(
                paths,
                repo_root,
                path_filter,
            )),
            Err(TuicrError::UnsupportedOperation(_)) => {
                // Backend can't list paths cheaply — parse the diff to see if
                // anything survives. This still happens for jj/hg today.
                let diff_result = match kind {
                    ChangeKind::Staged => {
                        Self::get_staged_diff_with_ignore(vcs, repo_root, highlighter, path_filter)
                    }
                    ChangeKind::Unstaged => Self::get_unstaged_diff_with_ignore(
                        vcs,
                        repo_root,
                        highlighter,
                        path_filter,
                    ),
                };
                match diff_result {
                    Ok(_) => Ok(true),
                    Err(TuicrError::NoChanges) | Err(TuicrError::UnsupportedOperation(_)) => {
                        Ok(false)
                    }
                    Err(e) => Err(e),
                }
            }
            Err(e) => Err(e),
        }
    }

    fn any_path_survives_filters(
        paths: Vec<PathBuf>,
        repo_root: &Path,
        path_filter: Option<&str>,
    ) -> bool {
        let after_ignore = crate::tuicrignore::filter_paths(repo_root, paths);
        let after_path = match path_filter {
            Some(p) => Self::filter_paths_by_pathspec(after_ignore, p),
            None => after_ignore,
        };
        !after_path.is_empty()
    }

    fn filter_paths_by_pathspec(paths: Vec<PathBuf>, pathspec: &str) -> Vec<PathBuf> {
        let Some(pathspec) = normalize_path_filter(pathspec) else {
            return paths;
        };
        paths
            .into_iter()
            .filter(|p| {
                let display = p.to_string_lossy();
                display == pathspec.as_str() || display.starts_with(&format!("{pathspec}/"))
            })
            .collect()
    }

    /// Install a staged/unstaged/working-tree review from a fetched diff.
    ///
    /// An empty Git side can open from the selector; an empty session resume
    /// returns `Ok(false)` without changing the review. The outgoing session is saved first, the
    /// new one replaces it, and the commit pane of the previous review is
    /// dropped: none of these sources has one, and a stale pane would stamp
    /// comments with a foreign commit and make `)` load the old range.
    fn install_local_selection(
        &mut self,
        fetched: Result<Vec<DiffFile>>,
        session_source: SessionDiffSource,
        diff_source: DiffSource,
        empty_message: &str,
        allow_empty: bool,
    ) -> Result<bool> {
        let diff_files = match fetched {
            Ok(diff_files) => diff_files,
            Err(TuicrError::NoChanges) if allow_empty && self.vcs_info.vcs_type == VcsType::Git => {
                Vec::new()
            }
            Err(TuicrError::NoChanges) => {
                self.set_message(empty_message);
                return Ok(false);
            }
            Err(e) => return Err(e),
        };

        self.save_outgoing_session()?;
        self.session = Self::load_or_create_session(&self.vcs_info, session_source);
        for file in &diff_files {
            self.session.add_diff_file(file);
        }
        self.reset_persisted_session_tracking()?;

        self.diff_files = diff_files;
        self.diff_source = diff_source;
        self.revision_review = None;
        self.clear_commit_pane();
        self.input_mode = InputMode::Normal;
        self.reset_diff_state();
        self.file_list_state = FileListState::default();
        self.clear_expanded_gaps();
        self.sort_files_by_directory(true);
        self.expand_all_dirs();
        self.rebuild_annotations();
        if let Some(message) = self.empty_review_placeholder() {
            self.set_message(message);
        }

        Ok(true)
    }

    /// Forget the inline commit pane of the review being replaced.
    fn clear_commit_pane(&mut self) {
        self.pr_commits.clear();
        self.pr_last_reviewed_commit_index = None;
        self.review_commits.clear();
        self.range_diff_files = None;
        self.commit_list.clear();
        self.commit_selection_range = None;
        self.commit_list_cursor = 0;
        self.commit_list_scroll_offset = 0;
        self.visible_commit_count = 0;
        self.has_more_commit = false;
        self.show_commit_selector = false;
        if self.focused_panel == FocusedPanel::CommitSelector {
            self.focused_panel = FocusedPanel::Diff;
        }
        self.commit_diff_cache.clear();
        self.saved_inline_selection = None;
    }

    /// Install the pane for a review of `review_commits` (newest first) and
    /// finalize the diff. Shared by every local path that opens a commit
    /// range, whether from the CLI, the selector or session resume.
    pub(in crate::app) fn install_review_commits(
        &mut self,
        review_commits: Vec<CommitInfo>,
        start: CommitSelectionStart,
    ) -> Result<()> {
        self.pr_commits.clear();
        self.pr_last_reviewed_commit_index = None;
        let draft_paths = self.revision_draft_paths();
        self.range_diff_files = Some(
            self.diff_files
                .iter()
                .filter(|file| !draft_paths.contains(file.display_path()))
                .cloned()
                .collect(),
        );
        self.commit_list = review_commits.clone();
        let range = Self::initial_commit_range(start, review_commits.len());
        self.commit_selection_range = range;
        self.commit_list_cursor = range.map(|(start, _)| start).unwrap_or(0);
        self.commit_list_scroll_offset = 0;
        self.visible_commit_count = review_commits.len();
        self.has_more_commit = false;
        self.show_commit_selector = self.show_commits_on_open && review_commits.len() > 1;
        if !self.show_commit_selector && self.focused_panel == FocusedPanel::CommitSelector {
            self.focused_panel = FocusedPanel::Diff;
        }
        self.review_commits = review_commits;
        self.commit_diff_cache.clear();
        self.saved_inline_selection = None;

        // `initial_commit_selection = oldest` opens scoped to a single commit; narrow
        // the loaded diff to it. Otherwise finalize the full-range diff.
        if Self::is_strict_commit_selection(self.commit_selection_range, self.review_commits.len())
        {
            self.reload_inline_selection()?;
        } else {
            self.insert_commit_message_if_single();
            self.sort_files_by_directory(true);
            self.expand_all_dirs();
            self.rebuild_annotations();
        }
        Ok(())
    }

    pub(in crate::app) fn load_staged_and_unstaged_selection(
        &mut self,
        allow_empty: bool,
    ) -> Result<bool> {
        let highlighter = self.theme.syntax_highlighter();
        let fetched = Self::get_working_tree_diff_with_ignore(
            self.vcs.as_ref(),
            &self.vcs_info.root_path,
            highlighter,
            self.diff_load_options(),
        );
        self.install_local_selection(
            fetched,
            SessionDiffSource::StagedAndUnstaged,
            DiffSource::StagedAndUnstaged,
            "No staged or unstaged changes",
            allow_empty,
        )
    }

    /// Load a whole-working-tree review (`tuicr -w`).
    ///
    /// This must record `SessionDiffSource::WorkingTree`. The source is part of
    /// the session identity, even though this loader and the staged-plus-
    /// unstaged loader read the same diff.
    pub(in crate::app) fn load_working_tree_selection(&mut self) -> Result<bool> {
        let highlighter = self.theme.syntax_highlighter();
        let fetched = Self::get_working_tree_diff_with_ignore(
            self.vcs.as_ref(),
            &self.vcs_info.root_path,
            highlighter,
            self.diff_load_options(),
        );
        self.install_local_selection(
            fetched,
            SessionDiffSource::WorkingTree,
            DiffSource::WorkingTree,
            "No working tree changes",
            false,
        )
    }

    pub(in crate::app) fn load_staged_selection(&mut self, allow_empty: bool) -> Result<bool> {
        let highlighter = self.theme.syntax_highlighter();
        let fetched = Self::get_staged_diff_with_ignore(
            self.vcs.as_ref(),
            &self.vcs_info.root_path,
            highlighter,
            self.path_filter.as_deref(),
        );
        self.install_local_selection(
            fetched,
            SessionDiffSource::Staged,
            DiffSource::Staged,
            "No staged changes",
            allow_empty,
        )
    }

    pub(in crate::app) fn load_unstaged_selection(&mut self, allow_empty: bool) -> Result<bool> {
        let highlighter = self.theme.syntax_highlighter();
        let fetched = Self::get_unstaged_diff_with_ignore(
            self.vcs.as_ref(),
            &self.vcs_info.root_path,
            highlighter,
            self.path_filter.as_deref(),
        );
        self.install_local_selection(
            fetched,
            SessionDiffSource::Unstaged,
            DiffSource::Unstaged,
            "No unstaged changes",
            allow_empty,
        )
    }

    /// What the message bar says when the review behind a "Staged changes" or
    /// "Unstaged changes" row (or both) is empty. `None` for any other source.
    fn worktree_side_empty_message(source: &DiffSource) -> Option<&'static str> {
        match source {
            DiffSource::Staged => Some("No staged changes"),
            DiffSource::Unstaged => Some("No unstaged changes"),
            DiffSource::StagedAndUnstaged => Some("No staged or unstaged changes"),
            _ => None,
        }
    }

    /// The line the diff pane shows while a staged or unstaged review has no
    /// files, so an empty review keeps saying why after the message bar
    /// clears. `None` when there are files or the source cannot open empty.
    pub fn empty_review_placeholder(&self) -> Option<&'static str> {
        if !self.diff_files.is_empty() {
            return None;
        }
        Self::worktree_side_empty_message(&Self::narrowed_fetch_source(
            &self.diff_source,
            &self.review_commits,
            self.commit_selection_range,
        ))
    }

    /// Whether `commit` is a working-tree row whose side the last status read
    /// found empty. Git shows such rows anyway (`worktree_row_status`), and
    /// the row renderer dims them so the user can tell before pressing Enter.
    pub fn is_empty_worktree_row(&self, commit: &CommitInfo) -> bool {
        let Some(status) = self.worktree_status else {
            return false;
        };
        (Self::is_staged_commit(commit) && !status.staged)
            || (Self::is_unstaged_commit(commit) && !status.unstaged)
    }

    /// Whether `:e` coming back with `NoChanges` means "this side is empty
    /// now" rather than a failure. True for the staged, unstaged, and
    /// staged-plus-unstaged reviews, which can open empty.
    pub fn reload_can_empty(&self) -> bool {
        Self::worktree_side_empty_message(&Self::narrowed_fetch_source(
            &self.diff_source,
            &self.review_commits,
            self.commit_selection_range,
        ))
        .is_some()
    }

    /// `:e` on a staged/unstaged review whose side has emptied: show the
    /// empty review and say why, the same way `:stage` does when it stages
    /// the last file.
    ///
    /// The persisted session is deliberately not reconciled against the
    /// empty list. Reconciling would drop every file entry, along with its
    /// reviewed mark and comments, the moment a side happens to be empty,
    /// for example between `git commit` and the next edit. The session stays
    /// as it was, and the next non-empty reload reconciles as usual.
    pub fn show_emptied_review(&mut self) {
        self.diff_files.clear();
        self.reset_diff_state();
        self.file_list_state = FileListState::default();
        self.clear_expanded_gaps();
        self.rebuild_annotations();
        if let Some(message) = self.empty_review_placeholder() {
            self.set_message(message);
        }
    }

    /// Re-resolves the `-r` expression and reloads in place when it now names
    /// different commits. The session object is kept, so comments survive and
    /// the normal content-hash reconciliation keeps reviewed marks on
    /// unchanged files while resetting them on changed ones.
    pub(crate) fn refresh_revision_range(&mut self) -> Result<RevisionRefresh> {
        let Some(review) = self.revision_review.clone() else {
            return Ok(RevisionRefresh::NotApplicable);
        };
        let Some(spec) = review.spec.as_deref() else {
            return Ok(RevisionRefresh::NotApplicable);
        };
        if !matches!(self.diff_source, DiffSource::CommitRange(_)) {
            return Ok(RevisionRefresh::NotApplicable);
        }

        let new_range = self.vcs.resolve_revision_range(spec)?;
        let old_ids = review.range.commit_ids.as_ref();
        let new_ids = new_range.commit_ids.to_vec();
        if new_ids == old_ids && new_range.diff_target == review.range.diff_target {
            return Ok(RevisionRefresh::Unchanged);
        }
        if new_ids.is_empty() {
            return Err(TuicrError::InvalidInput(format!(
                "Revision range '{spec}' is empty"
            )));
        }

        let added_commits = new_ids.iter().filter(|id| !old_ids.contains(id)).count();
        let new_review = RevisionReview {
            range: new_range,
            draft_paths: review.draft_paths,
            spec: Some(spec.to_string()),
        };
        let source = DiffSource::CommitRange(new_ids.clone());
        let diff_files = Self::fetch_diff_files_with_revision_review(
            self.vcs.as_ref(),
            &self.vcs_info.root_path,
            &source,
            Some(&new_review),
            self.theme.syntax_highlighter(),
            self.diff_load_options(),
        )?;
        let review_commits: Vec<CommitInfo> = self
            .vcs
            .get_commits_info(&new_ids)?
            .into_iter()
            .rev()
            .collect();

        // Counted before the identity transition resets the marks it reports.
        let invalidated = self.session.invalidated_diff_file_count(&diff_files);

        // A fetch in flight was told the old range; its result must not land
        // on the refreshed review.
        self.diff_watch_reload = None;

        // Move the persisted identity before the live one: the refreshed
        // range has a new slug, and reopening it must find this state there.
        let mut refreshed = self.session.clone();
        refreshed.base_commit = new_ids.last().cloned().unwrap_or_default();
        refreshed.commit_range = Some(new_ids.clone());
        refreshed.diff_source = SessionDiffSource::CommitRange;
        refreshed.updated_at = Utc::now();
        self.persist_refreshed_session(&refreshed, &diff_files)?;

        self.revision_review = Some(new_review);
        self.diff_source = source;

        let (file_count, _) = self.apply_diff_files(diff_files);
        // Show the whole refreshed range; keeping a stale per-commit subrange
        // would hide the commits this reload was asked to pick up.
        self.install_review_commits(review_commits, CommitSelectionStart::All)?;

        Ok(RevisionRefresh::Reloaded {
            file_count,
            invalidated,
            added_commits,
        })
    }

    /// Reloads the review after an external `$EDITOR` finishes.
    pub fn reload_after_editor(&mut self, label: &str) {
        match self.refresh_revision_range() {
            Ok(RevisionRefresh::Reloaded {
                file_count,
                invalidated,
                added_commits,
            }) => {
                let invalidated_suffix = if invalidated > 0 {
                    format!(", {invalidated} changed since last review")
                } else {
                    String::new()
                };
                self.set_message(format!(
                    "Opened {label} and refreshed the revision range: {file_count} files, \
                     {added_commits} new commits{invalidated_suffix}"
                ));
                return;
            }
            // No re-resolution happened; the caller's existing reload path
            // still owns the message.
            Ok(RevisionRefresh::Unchanged | RevisionRefresh::NotApplicable) => {}
            Err(err) => {
                self.set_error(format!("Reload after editor failed: {err}"));
                return;
            }
        }

        if self.diff_source.includes_worktree_changes() {
            match self.reload_diff_files() {
                Ok((count, invalidated)) => {
                    let invalidated_suffix = if invalidated > 0 {
                        format!(", {invalidated} changed since last review")
                    } else {
                        String::new()
                    };
                    self.set_message(format!(
                        "Opened {label} and reloaded {count} files{invalidated_suffix}"
                    ));
                }
                Err(TuicrError::NoChanges) if self.reload_can_empty() => {
                    self.show_emptied_review();
                }
                Err(err) => {
                    self.set_error(format!("Reload after editor failed: {err}"));
                }
            }
        } else {
            self.set_message(format!("Opened {label}"));
        }
    }

    /// Fetches diff files for the current `diff_source`.
    ///
    /// Returns `Err(UnsupportedOperation)` for `DiffSource::PullRequest`: PR
    /// reload is a separate code path that may switch sessions when the head
    /// SHA advances, so callers dispatch via `reload_pull_request` instead of
    /// going through this local-reload helper.
    fn fetch_diff_files(&self) -> Result<Vec<DiffFile>> {
        self.fetch_diff_files_with(self.theme.syntax_highlighter())
    }

    pub(in crate::app) fn diff_load_options(&self) -> DiffLoadOptions<'_> {
        self.vcs_open_options
            .load_options(self.path_filter.as_deref())
    }

    /// Same as `fetch_diff_files`, with the highlighter as a parameter so the
    /// diff-watch gate can run a cheap parse against `probe_highlighter()` before
    /// deciding to pay for a highlighted one.
    fn fetch_diff_files_with(&self, highlighter: &SyntaxHighlighter) -> Result<Vec<DiffFile>> {
        let fetch_source = Self::narrowed_fetch_source(
            &self.diff_source,
            &self.review_commits,
            self.commit_selection_range,
        );
        Self::fetch_diff_files_with_revision_review(
            self.vcs.as_ref(),
            &self.vcs_info.root_path,
            &fetch_source,
            self.revision_review.as_ref(),
            highlighter,
            self.diff_load_options(),
        )
    }

    pub(in crate::app) fn revision_draft_paths(&self) -> &[PathBuf] {
        if !matches!(self.diff_source, DiffSource::CommitRange(_)) {
            return &[];
        }
        self.revision_review
            .as_ref()
            .map_or(&[], |review| review.draft_paths.as_slice())
    }

    pub(in crate::app) fn append_revision_drafts(
        diff: Result<Vec<DiffFile>>,
        root: &Path,
        draft_paths: &[PathBuf],
        highlighter: &SyntaxHighlighter,
    ) -> Result<Vec<DiffFile>> {
        if draft_paths.is_empty() {
            return diff;
        }
        let mut files = match diff {
            Err(TuicrError::NoChanges) => Vec::new(),
            other => other?,
        };
        let drafts = crate::vcs::git::drafts::load_diff(root, draft_paths, highlighter)?;
        for draft in &drafts {
            let path = draft.display_path();
            if files.iter().any(|file| {
                file.old_path.as_ref() == Some(path) || file.new_path.as_ref() == Some(path)
            }) {
                return Err(TuicrError::InvalidInput(format!(
                    "Draft file '{}' overlaps a path in the revision diff",
                    path.display()
                )));
            }
        }
        files.extend(drafts);
        Ok(files)
    }

    pub(in crate::app) fn fetch_diff_files_with_revision_review(
        vcs: &dyn VcsBackend,
        root: &Path,
        source: &DiffSource,
        review: Option<&RevisionReview>,
        highlighter: &SyntaxHighlighter,
        options: DiffLoadOptions<'_>,
    ) -> Result<Vec<DiffFile>> {
        let diff = Self::fetch_diff_files_for_source(
            vcs,
            root,
            source,
            review.map(|review| &review.range),
            highlighter,
            options,
        );
        if let Some(review) = review
            && matches!(source, DiffSource::CommitRange(_))
        {
            Self::append_revision_drafts(diff, root, &review.draft_paths, highlighter)
        } else {
            diff
        }
    }

    /// Which `DiffSource` a fetch should run against.
    ///
    /// A narrowed commit selection has to survive a reload. Fetching
    /// `diff_source` directly would use its whole commit list and widen the
    /// review back out while the selector still shows the subset. Anything not
    /// narrowed gets `diff_source` back untouched.
    ///
    /// It returns a value instead of fetching so the caller can resolve it on
    /// the main thread and hand the result to a worker, rather than sharing
    /// `App` across threads.
    fn narrowed_fetch_source(
        diff_source: &DiffSource,
        review_commits: &[CommitInfo],
        commit_selection_range: Option<(usize, usize)>,
    ) -> DiffSource {
        if !matches!(
            diff_source,
            DiffSource::CommitRange(_) | DiffSource::StagedUnstagedAndCommits(_)
        ) {
            return diff_source.clone();
        }
        if !Self::is_strict_commit_selection(commit_selection_range, review_commits.len()) {
            return diff_source.clone();
        }
        let (start, end) =
            commit_selection_range.expect("is_strict_commit_selection guarantees Some(range)");
        Self::source_for_commit_subrange(review_commits, start, end)
    }

    /// Where the current commit selection lands in a rebuilt pane.
    ///
    /// Rebuilding renumbers `review_commits`, and `commit_selection_range`
    /// holds raw indices into that list. Carrying those indices over leaves
    /// them in bounds but pointing at different commits, so the review scope
    /// changes with no error and no warning. Both endpoints are therefore
    /// re-found by commit id, which the two synthetic rows carry as well
    /// (`STAGED_SELECTION_ID`, `UNSTAGED_SELECTION_ID`).
    ///
    /// A commit landing between the endpoints joins the selection. A range
    /// means both ends and everything between them, and the next tick's diff
    /// covers the new commit and says so on screen.
    pub(in crate::app) fn reanchored_commit_selection(
        commit_selection_range: Option<(usize, usize)>,
        current: &[CommitInfo],
        rebuilt: &[CommitInfo],
    ) -> CommitSelectionAnchor {
        if rebuilt.is_empty() {
            return CommitSelectionAnchor::Moved(None);
        }
        let last = rebuilt.len() - 1;
        // No selection, or one covering every row. Either way the range means
        // "everything", and everything is now a different number of rows, so
        // there are no endpoints worth preserving. `filter` keeps the range and
        // the verdict about it in one value, so the narrowed branch below
        // cannot run without the pair it needs.
        let narrowed = commit_selection_range
            .filter(|range| Self::is_strict_commit_selection(Some(*range), current.len()));
        let Some((start, end)) = narrowed else {
            return CommitSelectionAnchor::Moved(Some((0, last)));
        };
        let (Some(start_row), Some(end_row)) = (current.get(start), current.get(end)) else {
            return CommitSelectionAnchor::Lost;
        };
        let position = |id: &str| rebuilt.iter().position(|row| row.id == id);
        match (position(&start_row.id), position(&end_row.id)) {
            // `commit_pane_rows` always keeps commits newest-first, synthetic
            // rows in front. An inverted pair means that broke. Swapping the
            // ends would give back a range over whatever sits between them now.
            (Some(new_start), Some(new_end)) if new_start <= new_end => {
                CommitSelectionAnchor::Moved(Some((new_start, new_end)))
            }
            _ => CommitSelectionAnchor::Lost,
        }
    }

    /// Which diff a commit-selector subrange means.
    ///
    /// The selector can hold real commits plus two synthetic entries, one for
    /// staged changes and one for unstaged. Which combination the user picked
    /// decides which diff to fetch.
    ///
    /// Two callers share it: `narrowed_fetch_source` asks what a reload should
    /// fetch, and `reload_inline_selection` (`src/app/commits.rs`) asks what
    /// the selector should load. Keep it that way. A second copy would have to
    /// agree with this one about every case, including that the selector
    /// stores commits newest-first while every commit list runs oldest-first.
    pub(in crate::app) fn source_for_commit_subrange(
        review_commits: &[CommitInfo],
        start: usize,
        end: usize,
    ) -> DiffSource {
        let has_staged =
            (start..=end).any(|i| review_commits.get(i).is_some_and(Self::is_staged_commit));
        let has_unstaged =
            (start..=end).any(|i| review_commits.get(i).is_some_and(Self::is_unstaged_commit));
        let selected_ids: Vec<String> = (start..=end)
            .rev() // oldest to newest, matching every other DiffSource commit list
            .filter_map(|i| review_commits.get(i))
            .filter(|c| !Self::is_special_commit(c))
            .map(|c| c.id.clone())
            .collect();

        // Matched on the three facts that decide the answer, so every case is
        // visible at once and the compiler rejects a missing one.
        match (has_staged, has_unstaged, selected_ids.is_empty()) {
            // No staged or unstaged entry in the selection, so it is only commits.
            (false, false, _) => DiffSource::CommitRange(selected_ids),
            // A special entry plus real commits.
            (_, _, false) => DiffSource::StagedUnstagedAndCommits(selected_ids),
            // Special entries only, no commits alongside them.
            (true, true, true) => DiffSource::StagedAndUnstaged,
            (true, false, true) => DiffSource::Staged,
            (false, true, true) => DiffSource::Unstaged,
        }
    }

    /// The range to diff for `commit_ids`. It keeps the `-r` range's own base only when `commit_ids`
    /// are exactly that range's commits.
    fn range_for<'a>(
        revision_range: Option<&ResolvedRevisionRange<'_>>,
        commit_ids: &'a [String],
    ) -> ResolvedRevisionRange<'a> {
        let diff_target = revision_range
            .filter(|range| range.commit_ids.as_ref() == commit_ids)
            .map_or(RevisionDiffTarget::CommitList, |range| {
                range.diff_target.clone()
            });
        ResolvedRevisionRange::from_commit_ids(commit_ids, diff_target)
    }

    /// Backend-agnostic core of `fetch_diff_files_with`: takes `vcs` and
    /// `root_path` as parameters instead of reading `self.vcs`/`self.vcs_info`
    /// so the diff-watch worker thread (`diff_watch_fetch`) can call it
    /// against a backend it opened itself, without borrowing `App`.
    pub(in crate::app) fn fetch_diff_files_for_source(
        vcs: &dyn VcsBackend,
        root_path: &Path,
        diff_source: &DiffSource,
        revision_range: Option<&ResolvedRevisionRange<'_>>,
        highlighter: &SyntaxHighlighter,
        options: DiffLoadOptions<'_>,
    ) -> Result<Vec<DiffFile>> {
        let path_filter = options.path_filter;
        match diff_source {
            DiffSource::CommitRange(commit_ids) => Self::get_commit_range_diff_with_ignore(
                vcs,
                root_path,
                &Self::range_for(revision_range, commit_ids),
                highlighter,
                path_filter,
            ),
            DiffSource::StagedUnstagedAndCommits(commit_ids) => {
                Self::get_working_tree_with_commits_diff_with_ignore(
                    vcs,
                    root_path,
                    &Self::range_for(revision_range, commit_ids),
                    highlighter,
                    path_filter,
                )
            }
            DiffSource::Staged => {
                Self::get_staged_diff_with_ignore(vcs, root_path, highlighter, path_filter)
            }
            DiffSource::Unstaged => {
                Self::get_unstaged_diff_with_ignore(vcs, root_path, highlighter, path_filter)
            }
            DiffSource::StagedAndUnstaged | DiffSource::WorkingTree => {
                Self::get_working_tree_diff_with_ignore(vcs, root_path, highlighter, options)
            }
            DiffSource::PullRequest(_) => Err(TuicrError::UnsupportedOperation(
                "Use :reload from the command line in PR mode".to_string(),
            )),
            DiffSource::Piped => Err(TuicrError::UnsupportedOperation(
                "Piped diffs are a snapshot; re-run the git command to refresh".to_string(),
            )),
        }
    }

    /// Applies fetched diff files: session bookkeeping, tree/gap reset, and
    /// best-effort cursor restoration. Returns `(file_count, invalidated_count)`
    /// where `invalidated_count` is the number of previously reviewed files
    /// whose content changed.
    ///
    /// The cursor-capture at the top reads `self.diff_files` and
    /// `self.diff_state` as they stood before this call. The synchronous
    /// callers get that for free: the fetch that produced `diff_files` took
    /// `&self` and could not have changed them in between. The diff-watch
    /// worker fetches off-thread, so it has no such guarantee. Callers
    /// reached from a background result must check relevance first, which
    /// `poll_diff_watch_changes` does via `diff_watch_result_is_stale`.
    fn apply_diff_files(&mut self, diff_files: Vec<DiffFile>) -> (usize, usize) {
        let current_path = self.current_file_path().cloned();
        let prev_file_idx = self.diff_state.current_file_idx;
        let prev_cursor_line = self.diff_state.cursor_line;
        let prev_viewport_offset = self
            .diff_state
            .cursor_line
            .saturating_sub(self.diff_state.scroll_offset);
        let prev_relative_line = if self.diff_files.is_empty() {
            0
        } else {
            let start = self.calculate_file_scroll_offset(self.diff_state.current_file_idx);
            prev_cursor_line.saturating_sub(start)
        };

        let mut invalidated = 0;
        for file in &diff_files {
            if self.session.add_diff_file(file) {
                invalidated += 1;
            }
        }

        self.diff_files = diff_files;
        self.clear_expanded_gaps();
        self.insert_commit_message_if_single();

        // Reload is the point where an edited `.gitattributes` should take
        // effect, so discard the probe memo and re-detect eagerly — the height
        // math below runs before `rebuild_annotations` would have done it.
        // `collapse_override` survives: it is the user's override, not
        // detected state, and it retires itself once a file's content changes.
        self.invalidate_generated_detection();
        self.detect_generated_files();

        self.sort_files_by_directory(false);
        self.populate_file_line_count_cache();
        self.expand_all_dirs();

        if self.diff_files.is_empty() {
            self.diff_state.current_file_idx = 0;
            self.diff_state.cursor_line = 0;
            self.diff_state.scroll_offset = 0;
            self.file_list_state.select(0);
        } else {
            let target_idx = if let Some(path) = current_path {
                self.diff_files
                    .iter()
                    .position(|file| file.display_path() == &path)
                    .unwrap_or_else(|| prev_file_idx.min(self.diff_files.len().saturating_sub(1)))
            } else {
                prev_file_idx.min(self.diff_files.len().saturating_sub(1))
            };

            self.jump_to_file(target_idx);

            let file_start = self.calculate_file_scroll_offset(target_idx);
            let file_height = self.file_render_height(target_idx, &self.diff_files[target_idx]);
            let relative_line = prev_relative_line.min(file_height.saturating_sub(1));
            self.diff_state.cursor_line = file_start.saturating_add(relative_line);

            let viewport = self.diff_state.viewport_height.max(1);
            let max_relative = viewport.saturating_sub(1);
            let relative_offset = prev_viewport_offset.min(max_relative);
            if self.total_lines() == 0 {
                self.diff_state.scroll_offset = 0;
            } else {
                let max_scroll = self.max_scroll_offset();
                let desired = self
                    .diff_state
                    .cursor_line
                    .saturating_sub(relative_offset)
                    .min(max_scroll);
                self.diff_state.scroll_offset = desired;
            }

            self.ensure_cursor_visible();
            self.update_current_file_from_cursor();
        }

        self.rebuild_annotations();
        (self.diff_files.len(), invalidated)
    }

    /// Reloads diff files from disk. Returns `(file_count, invalidated_count)` where
    /// `invalidated_count` is the number of previously reviewed files whose content changed.
    pub fn reload_diff_files(&mut self) -> Result<(usize, usize)> {
        let diff_files = self.fetch_diff_files()?;
        let full_reload = !Self::is_strict_commit_selection(
            self.commit_selection_range,
            self.review_commits.len(),
        );
        let invalidated = self.session.invalidated_diff_file_count(&diff_files);
        if full_reload {
            self.persist_diff_reconciliation(&diff_files)?;
        }
        if !self.revision_draft_paths().is_empty() {
            // A watch tick that read an earlier draft must not overwrite the reload.
            self.diff_watch_reload = None;
        }
        let (count, applied_invalidated) = self.apply_diff_files(diff_files);
        Ok((
            count,
            if full_reload {
                invalidated
            } else {
                applied_invalidated
            },
        ))
    }

    /// Set the whitespace comparison mode at runtime and reload the diff.
    /// Shows a status message with the effective mode. The backend is reopened
    /// and the diff reloaded only when the mode actually changed.
    ///
    /// Only local VCS backends (working tree, commit range, staged+unstaged)
    /// can be reopened with a new whitespace mode. File/stdin/PR sources ignore
    /// the setting, so no reload is needed for them.
    pub fn set_ignore_whitespace(&mut self, mode: DiffWhitespaceMode) {
        let status = match &mode {
            DiffWhitespaceMode::Normal => "normal",
            DiffWhitespaceMode::IgnoreAll => "ignore all",
            DiffWhitespaceMode::Auto(_) => "auto",
        };
        // Already active: report the current mode without reloading the diff.
        if self.vcs_open_options.diff_whitespace_mode == mode {
            self.set_message(format!("Ignore whitespace: {status}"));
            return;
        }
        let is_local_vcs = matches!(
            self.diff_source,
            DiffSource::WorkingTree
                | DiffSource::CommitRange(_)
                | DiffSource::StagedUnstagedAndCommits(_)
        );
        if is_local_vcs {
            // Update the stored mode first so detect_vcs uses the new mode.
            // Revert both mode and backend on failure so they stay in sync.
            let old_mode = self.vcs_open_options.diff_whitespace_mode.clone();
            self.vcs_open_options.diff_whitespace_mode = mode.clone();
            let options = self.vcs_open_options.diff_options();
            let new_vcs = match detect_vcs_in(
                &self.vcs_info.root_path,
                self.vcs_open_options.git_backend_preference,
                options,
            ) {
                Ok(vcs) => vcs,
                Err(e) => {
                    self.vcs_open_options.diff_whitespace_mode = old_mode;
                    self.set_error(format!("Failed to reload diff: {e}"));
                    return;
                }
            };
            self.vcs = new_vcs;
            self.vcs_info = self.vcs.info().clone();
            if let Err(e) = self.reload_diff_files() {
                // Restore the old backend with the old mode. If rollback also
                // fails, keep the new backend and mode so they stay consistent.
                self.vcs_open_options.diff_whitespace_mode = old_mode;
                let old_options = self.vcs_open_options.diff_options();
                match detect_vcs_in(
                    &self.vcs_info.root_path,
                    self.vcs_open_options.git_backend_preference,
                    old_options,
                ) {
                    Ok(restored) => {
                        self.vcs = restored;
                        self.vcs_info = self.vcs.info().clone();
                        self.set_error(format!("Failed to reload diff: {e}"));
                    }
                    Err(rollback_err) => {
                        // Keep new backend and mode consistent.
                        self.vcs_open_options.diff_whitespace_mode = mode.clone();
                        self.set_error(format!(
                            "Failed to reload diff: {e}; rollback failed: {rollback_err}"
                        ));
                    }
                }
                return;
            }
        } else {
            // Non-local source (file/stdin/PR): no backend to reopen,
            // just record the new mode.
            self.vcs_open_options.diff_whitespace_mode = mode;
        }
        self.set_message(format!("Ignore whitespace: {status}"));
    }

    /// Toggle whitespace comparison between ignore-all and normal at runtime.
    /// Auto seeds to ignore-all.
    pub fn toggle_ignore_whitespace(&mut self) {
        let next = match self.vcs_open_options.diff_whitespace_mode {
            DiffWhitespaceMode::IgnoreAll => DiffWhitespaceMode::Normal,
            DiffWhitespaceMode::Normal => DiffWhitespaceMode::IgnoreAll,
            DiffWhitespaceMode::Auto(_) => DiffWhitespaceMode::IgnoreAll,
        };
        self.set_ignore_whitespace(next);
    }

    /// Returns the freshly fetched diff only when it differs from what is
    /// currently on screen. `None` means identical: there is nothing to apply.
    ///
    /// Binds `changed_diff_files_for_source`, the shared gate the diff-watch
    /// worker also runs via `diff_watch_fetch`, to this app's own backend and
    /// current fingerprint.
    ///
    /// Test-only since the watcher moved to a worker thread. The gate itself is
    /// production code; this wrapper just supplies the arguments a synchronous
    /// caller would, so `diff_reload_tests.rs` can exercise it without threads.
    #[cfg(test)]
    pub(in crate::app) fn fetch_changed_diff_files(&self) -> Result<Option<Vec<DiffFile>>> {
        let fetch_source = Self::narrowed_fetch_source(
            &self.diff_source,
            &self.review_commits,
            self.commit_selection_range,
        );
        Self::changed_diff_files_for_source(
            self.vcs.as_ref(),
            &self.vcs_info.root_path,
            &fetch_source,
            self.revision_review.as_ref(),
            self.theme.syntax_highlighter(),
            self.diff_load_options(),
            diff_files_fingerprint(&self.diff_files, self.vcs_open_options.staged_markers),
        )
    }

    /// The probe-then-real-fetch gate: returns the fetched diff only when it
    /// differs from `current`, the fingerprint of what's already on screen.
    /// Shared by `fetch_changed_diff_files` (main thread, `self.vcs`) and
    /// `diff_watch_fetch` (worker thread, its own freshly opened backend) so
    /// the decision exists once and both run identically.
    ///
    /// `fetch_source` must already be narrowed. Callers run
    /// `narrowed_fetch_source` first, so this function stays about the gate and
    /// knows nothing about commit selection.
    ///
    /// The comparison runs against a parse that skips syntax highlighting first.
    /// That is 98% of the cost and fingerprints identically, so an unchanged
    /// tick costs roughly 3ms instead of 195ms on a 4,000-line diff.
    fn changed_diff_files_for_source(
        vcs: &dyn VcsBackend,
        root_path: &Path,
        fetch_source: &DiffSource,
        revision_review: Option<&RevisionReview>,
        highlighter: &SyntaxHighlighter,
        options: DiffLoadOptions<'_>,
        current: u64,
    ) -> Result<Option<Vec<DiffFile>>> {
        let probe = Self::fetch_diff_files_with_revision_review(
            vcs,
            root_path,
            fetch_source,
            revision_review,
            probe_highlighter(),
            options,
        )?;
        if diff_files_fingerprint(&probe, options.staged_markers) == current {
            return Ok(None);
        }

        // Re-check after the real fetch. The two reads can be seconds apart, and an
        // edit that lands between them can be reverted, leaving a fetch that matches
        // the screen again. Applying it would reset collapsed folders and expanded
        // gaps with nothing new to show.
        let fetched = Self::fetch_diff_files_with_revision_review(
            vcs,
            root_path,
            fetch_source,
            revision_review,
            highlighter,
            options,
        )?;
        if diff_files_fingerprint(&fetched, options.staged_markers) == current {
            return Ok(None);
        }
        Ok(Some(fetched))
    }

    pub(in crate::app) fn load_staged_unstaged_and_commits_selection(
        &mut self,
        selected_ids: Vec<String>,
        selected_commits: Vec<CommitInfo>,
    ) -> Result<bool> {
        let highlighter = self.theme.syntax_highlighter();
        let diff_files = match Self::get_working_tree_with_commits_diff_with_ignore(
            self.vcs.as_ref(),
            &self.vcs_info.root_path,
            &ResolvedRevisionRange::from_commit_ids(&selected_ids, RevisionDiffTarget::CommitList),
            highlighter,
            self.path_filter.as_deref(),
        ) {
            Ok(diff_files) => diff_files,
            Err(TuicrError::NoChanges) => {
                self.set_message("No changes in selected commits + staged/unstaged");
                return Ok(false);
            }
            Err(e) => return Err(e),
        };

        self.save_outgoing_session()?;
        self.session =
            Self::load_or_create_staged_unstaged_and_commits_session(&self.vcs_info, &selected_ids);

        for file in &diff_files {
            self.session.add_diff_file(file);
        }
        self.reset_persisted_session_tracking()?;

        self.diff_files = diff_files;
        self.diff_source = DiffSource::StagedUnstagedAndCommits(selected_ids);
        self.revision_review = None;
        self.input_mode = InputMode::Normal;
        self.reset_diff_state();
        self.file_list_state = FileListState::default();

        let rows: Vec<CommitInfo> = selected_commits.into_iter().rev().collect();
        self.install_review_commits(rows, self.commit_selection_start)?;
        Ok(true)
    }

    /// Sets the diff-watch interval. `0` disables it, which is the default.
    pub fn set_diff_watch_interval_ms(&mut self, interval_ms: u64) {
        match interval_ms {
            0 => self.diff_watch_interval = None,
            ms => {
                let interval = Duration::from_millis(ms);
                self.diff_watch_interval = Some(interval);
                self.next_diff_watch_at = Instant::now() + interval;
            }
        }
    }

    /// Periodically re-reads the local diff so uncommitted changes appear without
    /// pressing `:e`. Returns `true` when a redraw is needed.
    ///
    /// Multi-key sequences (`dd`, `zz`, leader chords) are tracked by locals in
    /// the event loop rather than by `input_mode`, so a tick landing between the
    /// two keys is not deferred and can move the cursor under the second one.
    /// The window is one interval and the option is off by default.
    ///
    /// Drains any landed result before evaluating whether to spawn a new one,
    /// so this single entry point covers both halves of the async round trip
    /// and `main.rs`'s per-tick call site needs no change.
    pub fn poll_diff_watch_changes(&mut self) -> bool {
        let redraw = self.poll_diff_watch_reload_events();

        let now = Instant::now();
        match self.diff_watch_tick(now) {
            DiffWatchTick::Idle | DiffWatchTick::NotDue => {}
            DiffWatchTick::Defer(interval) => self.next_diff_watch_at = now + interval,
            DiffWatchTick::Fetch(interval) => {
                self.next_diff_watch_at = now + interval;
                self.spawn_diff_watch_reload();
            }
        }
        redraw
    }

    /// Decides what this tick should do, without doing any of it. Reads
    /// `self`, writes nothing and starts no thread, so the guard order can be
    /// tested without a worker running a real diff.
    pub(in crate::app) fn diff_watch_tick(&self, now: Instant) -> DiffWatchTick {
        let Some(interval) = self.diff_watch_interval else {
            return DiffWatchTick::Idle;
        };
        // `PullRequest` has its own reload path (`reload_pull_request`).
        // `is_pristine_mode` (`--all-files`) and `VcsType::File` (`--file`)
        // both back onto `FileBackend`, which the worker cannot reopen: it
        // resolves a backend via `detect_vcs`, which only ever discovers a
        // real git/jj/hg repository at the process cwd.
        if matches!(self.diff_source, DiffSource::PullRequest(_))
            || self.is_pristine_mode
            || self.vcs_info.vcs_type == VcsType::File
        {
            return DiffWatchTick::Idle;
        }
        if now < self.next_diff_watch_at {
            return DiffWatchTick::NotDue;
        }

        // Past this point the tick was due, so every answer carries the
        // interval and the caller advances the deadline. A tick arriving while
        // the user is composing waits a full interval rather than firing the
        // moment the editor closes. Mirrors `poll_persisted_session_changes`.
        if self.input_mode != InputMode::Normal {
            return DiffWatchTick::Defer(interval);
        }

        // A fetch is already running, so skip rather than supersede it. A
        // periodic tick carries no new intent to prioritize, unlike a
        // user-triggered PR range toggle. The next tick retries.
        if self.diff_watch_reload.is_some() {
            return DiffWatchTick::Defer(interval);
        }

        DiffWatchTick::Fetch(interval)
    }

    /// Kicks off a background diff-watch fetch. The worker opens its own VCS
    /// backend via `detect_vcs` rather than sharing `self.vcs`, because
    /// `git2::Repository` is `Send` but not `Sync`. `detect_vcs` resolves the
    /// repository from the process's current working directory; tuicr never
    /// changes cwd at runtime, so calling it off the main thread is safe.
    ///
    /// `review_commits` is cloned in here (rather than sent as part of
    /// `request`) because it only feeds `narrowed_fetch_source` on the worker
    /// side. `request.diff_source` must stay the *un*narrowed source so
    /// `diff_watch_result_is_stale`'s comparison against `self.diff_source`
    /// still matches on landing.
    fn spawn_diff_watch_reload(&mut self) {
        let request = DiffWatchReloadRequest {
            diff_source: self.diff_source.clone(),
            commit_selection_range: self.commit_selection_range,
        };
        let current =
            diff_files_fingerprint(&self.diff_files, self.vcs_open_options.staged_markers);
        let review_commits = self.review_commits.clone();
        let revision_review = self.revision_review.clone();
        let path_filter = self.path_filter.clone();
        let vcs_open_options = self.vcs_open_options.clone();
        let highlighter = self.theme.syntax_highlighter_arc();

        let (tx, rx) = std::sync::mpsc::channel();
        self.diff_watch_reload = Some(DiffWatchReload {
            request: request.clone(),
            rx,
        });
        let reporter = DiffWatchReporter::new(tx, request.clone());

        std::thread::spawn(move || {
            let outcome = Self::diff_watch_fetch(
                vcs_open_options,
                &request,
                &review_commits,
                revision_review.as_ref(),
                path_filter.as_deref(),
                &highlighter,
                current,
            );
            match outcome {
                Ok(fetched) => reporter.answer(
                    normalize_diff_watch_result(Ok(fetched.diff_files)),
                    fetched.commits,
                    fetched.change_status,
                ),
                Err(e) => reporter.answer(normalize_diff_watch_result(Err(e)), None, None),
            }
        });
    }

    /// Worker-side fetch. Opens its own backend, because `App::vcs` cannot
    /// cross the thread boundary, then runs the same
    /// `changed_diff_files_for_source` gate the main thread uses. `current`
    /// is the fingerprint of what was on screen when the fetch was spawned.
    fn diff_watch_fetch(
        vcs_open_options: VcsOpenOptions,
        request: &DiffWatchReloadRequest,
        review_commits: &[CommitInfo],
        revision_review: Option<&RevisionReview>,
        path_filter: Option<&str>,
        highlighter: &SyntaxHighlighter,
        current: u64,
    ) -> Result<DiffWatchFetched> {
        let vcs = detect_vcs(
            vcs_open_options.git_backend_preference,
            vcs_open_options.diff_options(),
        )?;
        let root_path = &vcs.info().root_path;
        let fetch_source = Self::narrowed_fetch_source(
            &request.diff_source,
            review_commits,
            request.commit_selection_range,
        );
        let files = Self::changed_diff_files_for_source(
            vcs.as_ref(),
            root_path,
            &fetch_source,
            revision_review,
            highlighter,
            vcs_open_options.load_options(path_filter),
            current,
        );
        let files = match files {
            Err(TuicrError::NoChanges) => Some(Vec::new()),
            other => other?,
        };
        // Runs on the worker, alongside the diff fetch, so the event loop never
        // pays for it.
        //
        // A failure here is dropped rather than reported, unlike the diff half
        // above. The two are independent: the diff is what the user is reading,
        // and failing the whole tick because the commit list could not be read
        // would replace a current diff with a warning. The cost is that a
        // commit fetch failing over and over stays silent. The pane just stops
        // updating, which is how it behaved before this feature.
        let commits = Self::pane_tracks_history(&request.diff_source)
            .then(|| vcs.get_recent_commits(0, VISIBLE_COMMIT_COUNT).ok())
            .flatten();
        // Same treatment, and for the same reason: staging a file leaves the
        // combined working-tree diff byte-identical, so the fingerprint above
        // reports nothing and only this can tell the pane that a side gained
        // or lost its row.
        let change_status = Self::pane_tracks_working_tree(&request.diff_source)
            .then(|| {
                Self::get_change_status_with_ignore(
                    vcs.as_ref(),
                    root_path,
                    probe_highlighter(),
                    path_filter,
                )
                .ok()
            })
            .flatten();
        Ok(DiffWatchFetched {
            diff_files: files,
            commits,
            change_status,
        })
    }

    /// Pumps a pending diff-watch result and applies or discards it. Returns
    /// `true` when a redraw is needed. A no-op when nothing has landed.
    fn poll_diff_watch_reload_events(&mut self) -> bool {
        let Some(in_flight) = self.diff_watch_reload.as_ref() else {
            return false;
        };
        let event = match in_flight.rx.try_recv() {
            Ok(event) => event,
            Err(std::sync::mpsc::TryRecvError::Empty) => return false,
            // `DiffWatchReporter` answers even when the worker panics, so a
            // real failure arrives above as `Err(..)` and warns. Reaching here
            // means the sender went away with nothing sent at all, which the
            // reporter's `Drop` rules out short of process teardown. Clear the
            // in-flight record anyway: leaving it set would block every future
            // tick, killing the watcher for the rest of the session silently.
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.diff_watch_reload = None;
                return false;
            }
        };
        // Clearing here is unconditional and safe: unlike PR range reload,
        // diff-watch never lets a second fetch supersede the first (see the
        // guard in `diff_watch_tick`), so this event answers exactly
        // the request recorded here.
        self.diff_watch_reload = None;

        let DiffWatchReloadEvent::Done {
            request,
            result,
            commits,
            change_status,
        } = event;
        if diff_watch_result_is_stale(
            &request,
            &self.diff_source,
            self.commit_selection_range,
            self.input_mode,
        ) {
            return false;
        }

        let commit_pane_changed = self.apply_fetched_commits(commits, change_status);

        // Every arm yields rather than returning early, so a tick that changed
        // only the commit pane still reports that a redraw is needed.
        let diff_changed = match result {
            Ok(None) => {
                self.last_diff_watch_error = None;
                false
            }
            Ok(Some(diff_files)) => {
                self.last_diff_watch_error = None;
                if diff_files.is_empty() && self.reload_can_empty() {
                    if self.diff_files.is_empty() {
                        false
                    } else {
                        self.show_emptied_review();
                        true
                    }
                } else if diff_files.is_empty() {
                    false
                } else {
                    self.apply_watched_diff(diff_files)
                }
            }
            Err(err) => {
                let text = format!("Diff watch failed: {err}");
                if self.last_diff_watch_error.as_deref() == Some(text.as_str()) {
                    false
                } else {
                    self.last_diff_watch_error = Some(text.clone());
                    self.set_warning(text);
                    true
                }
            }
        };

        commit_pane_changed || diff_changed
    }

    /// Installs a landed watch diff. Returns `true` when it changed the screen.
    ///
    /// The worker compared against the diff as it stood when it was spawned. A
    /// `:e` landing in between can already have applied the same content, so
    /// this compares against what is on screen now. Applying anyway would clear
    /// expanded gaps and print a second "Reloaded" message with nothing new to
    /// show.
    fn apply_watched_diff(&mut self, diff_files: Vec<DiffFile>) -> bool {
        let staged_markers = self.vcs_open_options.staged_markers;
        if diff_files_fingerprint(&diff_files, staged_markers)
            == diff_files_fingerprint(&self.diff_files, staged_markers)
        {
            return false;
        }
        let (count, invalidated) = self.apply_diff_files(diff_files);
        match invalidated {
            0 => self.set_message(format!("Reloaded {count} files")),
            changed => self.set_message(format!(
                "Reloaded {count} files, {changed} changed since last review"
            )),
        }
        true
    }

    /// Installs a watch tick's freshly fetched commits into the inline pane.
    /// Returns `true` when the pane changed and the screen needs a redraw.
    ///
    /// The selection is re-anchored here rather than at spawn time: the user
    /// can move or narrow it while the worker is running, so only the list as
    /// it stands now can say where its endpoints went.
    fn apply_fetched_commits(
        &mut self,
        fetched: Option<Vec<CommitInfo>>,
        change_status: Option<VcsChangeStatus>,
    ) -> bool {
        let fetched = fetched.filter(|_| Self::pane_tracks_history(&self.diff_source));
        let vcs_type = self.vcs_info.vcs_type;
        let real_status =
            change_status.filter(|_| Self::pane_tracks_working_tree(&self.diff_source));
        // Recorded before the rows are widened: the renderer dims an empty
        // side by this, and a side emptying or filling changes nothing else on
        // a Git pane, so it alone has to ask for the redraw.
        let status_changed = real_status.is_some_and(|status| {
            let changed = self.worktree_status != Some(status);
            self.worktree_status = Some(status);
            changed
        });
        let change_status = real_status.map(|status| Self::worktree_row_status(vcs_type, status));
        let Some(rebuilt) = self.rebuilt_commit_pane(fetched, change_status) else {
            return status_changed;
        };
        match Self::reanchored_commit_selection(
            self.commit_selection_range,
            &self.review_commits,
            &rebuilt,
        ) {
            CommitSelectionAnchor::Moved(range) => {
                self.install_refreshed_commit_pane(rebuilt, range);
                true
            }
            CommitSelectionAnchor::Lost => status_changed,
        }
    }

    /// Whether the pane lists HEAD's recent history. A commit-range pane lists
    /// the range instead, so the newest-ten fetch must not replace it.
    fn pane_tracks_history(source: &DiffSource) -> bool {
        !matches!(
            source,
            DiffSource::CommitRange(_) | DiffSource::StagedUnstagedAndCommits(_)
        )
    }

    /// Whether the pane carries "Staged changes" and "Unstaged changes" rows.
    /// A commit range never does, so a dirty tree must not add them.
    fn pane_tracks_working_tree(source: &DiffSource) -> bool {
        !matches!(source, DiffSource::CommitRange(_))
    }

    /// The pane as it would look with `fetched` merged in, or `None` when
    /// there is nothing to install.
    ///
    /// An empty commit answer means "nothing to say", never "delete every
    /// row". `VcsBackend::get_recent_commits` defaults to `Ok(Vec::new())` for
    /// unsupported rather than an error (`src/vcs/traits.rs`), so without that
    /// filter a future backend that skipped it would wipe the history.
    /// Falling back to the history already on screen rather than returning
    /// early is what lets a staged/unstaged change reach the pane on a tick
    /// where the commit read found nothing or failed.
    ///
    /// `None` still comes back when the rebuilt pane matches what is on screen.
    fn rebuilt_commit_pane(
        &self,
        fetched: Option<Vec<CommitInfo>>,
        change_status: Option<VcsChangeStatus>,
    ) -> Option<Vec<CommitInfo>> {
        let history = fetched
            .filter(|commits| !commits.is_empty())
            .unwrap_or_else(|| {
                self.review_commits
                    .iter()
                    .skip_while(|commit| Self::is_special_commit(commit))
                    .cloned()
                    .collect()
            });
        let rebuilt = Self::commit_pane_rows(&self.review_commits, history, change_status);
        (rebuilt != self.review_commits).then_some(rebuilt)
    }

    /// Installs a refreshed pane and re-derives everything indexed by it.
    ///
    /// A refresh can shrink the pane. `git reset --hard HEAD~2` drops rows the
    /// cursor was sitting on, so the cursor, the scroll offset and the
    /// selection all have to be brought back inside it. Every other path that
    /// replaces this list does the same (`src/app/commits.rs`); doing it in one
    /// place here keeps the four fields from disagreeing.
    ///
    /// `range` is where the selection landed in `rows`, already worked out by
    /// `reanchored_commit_selection`. It arrives as a parameter rather than
    /// being recomputed here, so the answer and the rows it indexes into come
    /// from the same comparison rather than two readings of the list.
    fn install_refreshed_commit_pane(
        &mut self,
        rows: Vec<CommitInfo>,
        range: Option<(usize, usize)>,
    ) {
        // Read before the pane is replaced: the cursor follows the commit it is
        // on, not the index. A new commit lands at the top of a newest-first
        // pane and pushes every row below it down one, so keeping the index
        // would move the highlight onto a different commit every time the user
        // commits, which is what they are doing while this feature runs.
        let anchored = self
            .review_commits
            .get(self.commit_list_cursor)
            .and_then(|commit| {
                let id = commit.id.clone();
                rows.iter().position(|row| row.id == id)
            });

        self.review_commits = rows;
        self.commit_list = self.review_commits.clone();
        self.visible_commit_count = self.commit_list.len();
        // Keyed by row index, so every key now names a different commit. Every
        // other path that replaces `review_commits` clears it for the same
        // reason (`src/app/commits.rs`, `src/app/init.rs`). The next narrowing
        // refetches, which is the price of not showing one commit's diff under
        // another commit's name.
        self.commit_diff_cache.clear();

        match self.review_commits.len() {
            0 => {
                self.commit_list_cursor = 0;
                self.commit_list_scroll_offset = 0;
                self.commit_selection_range = None;
            }
            len => {
                let last = len - 1;
                // Falls back to clamping when the anchored commit is gone, which
                // is what `git reset --hard` does to the row under the cursor.
                self.commit_list_cursor = anchored.unwrap_or(self.commit_list_cursor).min(last);
                self.commit_list_scroll_offset = self.commit_list_scroll_offset.min(last);
                self.commit_selection_range = range;
            }
        }
    }

    /// The commit pane after a refresh: the synthetic rows the tree's current
    /// state calls for, followed by the freshly fetched commits.
    ///
    /// The pane can carry up to two synthetic rows above the real commits, one
    /// standing for staged changes and one for unstaged (`staged_commit_entry`,
    /// `unstaged_commit_entry`). They are always a prefix, which is what
    /// `special_commit_count` relies on. `get_recent_commits` does not know
    /// about them, so installing its answer verbatim would delete both.
    ///
    /// `status` decides which of the two the pane should carry, because
    /// `git add` leaves the combined working-tree diff byte-identical: the
    /// diff fingerprint reports nothing, and without this the newly staged
    /// side would gain no row until the review target was reopened. A backend
    /// that cannot report status sends `None`, and the rows are left alone.
    /// For Git, `apply_fetched_commits` has already widened `status` through
    /// `worktree_row_status`, so both rows stay put as either side empties or
    /// fills and the rows below them never shift.
    ///
    /// Rows already on screen keep their order, and a row that appears goes
    /// after them. The two startup paths disagree about that order: `App::new`
    /// builds staged first (`src/app/init.rs`) and `enter_target_selector`
    /// builds unstaged first (`src/app/commits.rs`). Re-deriving the order
    /// here would reorder the pane under whichever half of them the user
    /// opened from, so a tick only ever adds and removes.
    fn commit_pane_rows(
        current: &[CommitInfo],
        fetched: Vec<CommitInfo>,
        status: Option<VcsChangeStatus>,
    ) -> Vec<CommitInfo> {
        let existing = current
            .iter()
            .take_while(|commit| Self::is_special_commit(commit));
        let mut rows: Vec<CommitInfo> = match status {
            None => existing.cloned().collect(),
            Some(status) => {
                let mut kept: Vec<CommitInfo> = existing
                    .filter(|commit| Self::special_row_still_earned(commit, status))
                    .cloned()
                    .collect();
                if status.staged && !kept.iter().any(Self::is_staged_commit) {
                    kept.push(Self::staged_commit_entry());
                }
                if status.unstaged && !kept.iter().any(Self::is_unstaged_commit) {
                    kept.push(Self::unstaged_commit_entry());
                }
                kept
            }
        };
        rows.extend(fetched);
        rows
    }

    /// Whether the tree still holds what a synthetic row stands for.
    ///
    /// A row this does not recognise is kept. `is_special_commit` decides what
    /// counts as one, and reading "not staged" as "therefore unstaged" would
    /// silently drop a third kind the day one is added.
    fn special_row_still_earned(commit: &CommitInfo, status: VcsChangeStatus) -> bool {
        match commit {
            row if Self::is_staged_commit(row) => status.staged,
            row if Self::is_unstaged_commit(row) => status.unstaged,
            _ => true,
        }
    }
}

/// The worker's end of the diff-watch channel, which can only be dropped
/// having sent exactly one answer.
///
/// Without it the worker has four outcomes but only three ways to say so:
/// nothing changed, something changed, and the fetch failed all arrive as a
/// value, while a worker that dies mid-fetch arrives as no value at all. The
/// main thread then has to read that fourth case off the channel itself,
/// which is how it ended up handled separately from the other three, and
/// silently.
///
/// The request sits in an `Option` so the type enforces exactly one answer.
/// `take` is both the send and the record that it happened, so neither a
/// double send nor a silent drop can be written.
pub(in crate::app) struct DiffWatchReporter {
    tx: std::sync::mpsc::Sender<DiffWatchReloadEvent>,
    request: Option<DiffWatchReloadRequest>,
}

impl DiffWatchReporter {
    pub(in crate::app) fn new(
        tx: std::sync::mpsc::Sender<DiffWatchReloadEvent>,
        request: DiffWatchReloadRequest,
    ) -> Self {
        Self {
            tx,
            request: Some(request),
        }
    }

    /// Reports the fetch outcome. Consumes the reporter, so nothing can send
    /// after it.
    fn answer(
        mut self,
        result: std::result::Result<Option<Vec<DiffFile>>, String>,
        commits: Option<Vec<CommitInfo>>,
        change_status: Option<VcsChangeStatus>,
    ) {
        self.send(result, commits, change_status);
    }

    fn send(
        &mut self,
        result: std::result::Result<Option<Vec<DiffFile>>, String>,
        commits: Option<Vec<CommitInfo>>,
        change_status: Option<VcsChangeStatus>,
    ) {
        let Some(request) = self.request.take() else {
            return;
        };
        // The receiver is gone once the app shuts down, which is normal.
        let _ = self.tx.send(DiffWatchReloadEvent::Done {
            request,
            result,
            commits,
            change_status,
        });
    }
}

impl Drop for DiffWatchReporter {
    /// A worker that panics unwinds through here, so a crash reaches the main
    /// thread as an ordinary failed fetch and takes the existing warn-once
    /// path. The panic still propagates afterwards; this only makes sure the
    /// crash is reported rather than inferred.
    fn drop(&mut self) {
        self.send(
            Err("diff watch worker stopped without finishing".to_string()),
            None,
            None,
        );
    }
}

/// What one diff-watch worker run produced. The two halves are independent:
/// a tick can find new commits while the diff is unchanged, or the reverse.
struct DiffWatchFetched {
    diff_files: Option<Vec<DiffFile>>,
    commits: Option<Vec<CommitInfo>>,
    change_status: Option<VcsChangeStatus>,
}

/// Where a commit selection lands in a rebuilt commit pane, if it lands at
/// all. Carries the answer rather than a yes/no, so a caller cannot install a
/// rebuilt pane having forgotten to move the range that indexes into it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum CommitSelectionAnchor {
    /// Install the rebuilt pane and set the selection to this.
    Moved(Option<(usize, usize)>),
    /// An endpoint of the selection is missing from the rebuilt pane, because
    /// `git reset --hard` dropped it or it fell out of the fetch window. There
    /// is no honest place to put the range, so the pane stays as it is.
    Lost,
}

/// What one diff-watch tick should do. Only a tick that was actually due
/// carries an interval, so the caller cannot advance the deadline for a tick
/// that never came up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum DiffWatchTick {
    /// No interval set, or this diff source is never watched.
    Idle,
    /// Armed, but the interval has not elapsed yet.
    NotDue,
    /// Due, but something blocks a fetch right now. The deadline still moves,
    /// so the next attempt waits a full interval.
    Defer(Duration),
    /// Due and clear. Move the deadline and start a worker.
    Fetch(Duration),
}

/// True when a landed diff-watch result should be discarded rather than
/// applied to `current_*`: the diff source changed, the commit selection
/// changed, or the mode has left `Normal` since the fetch was spawned. See
/// `apply_diff_files`'s doc comment for why any of these invalidate the
/// cursor-capture it depends on.
pub(in crate::app) fn diff_watch_result_is_stale(
    request: &DiffWatchReloadRequest,
    current_diff_source: &DiffSource,
    current_commit_selection_range: Option<(usize, usize)>,
    current_input_mode: InputMode,
) -> bool {
    request.diff_source != *current_diff_source
        || request.commit_selection_range != current_commit_selection_range
        || current_input_mode != InputMode::Normal
}

/// Maps the worker's fetch outcome onto the channel's `String`-error wire
/// type (errors cross threads as text, not `TuicrError`, matching
/// `PrRangeReloadEvent`). `NoChanges` carries an empty diff so eligible
/// working-tree reviews can clear stale files; `Ok(None)` is an unchanged fetch.
pub(in crate::app) fn normalize_diff_watch_result(
    result: Result<Option<Vec<DiffFile>>>,
) -> std::result::Result<Option<Vec<DiffFile>>, String> {
    match result {
        Ok(files) => Ok(files),
        Err(TuicrError::NoChanges) => Ok(Some(Vec::new())),
        Err(e) => Err(e.to_string()),
    }
}

/// One shared plain highlighter. Building a `SyntaxSet` costs something even when
/// it is empty, and the watcher asks for this on every tick.
fn probe_highlighter() -> &'static SyntaxHighlighter {
    static PROBE: std::sync::OnceLock<SyntaxHighlighter> = std::sync::OnceLock::new();
    PROBE.get_or_init(SyntaxHighlighter::plain)
}

/// Fingerprint of one file. `content_hash` alone is insufficient: binary and
/// too-large files all carry the same empty-hunks hash, so a file flipping to
/// too-large would otherwise look unchanged.
///
/// Everything written after the path is fixed width, which is what keeps the
/// variable-length path unambiguous. Adding another variable-length field here
/// would need a delimiter.
fn file_fingerprint(file: &DiffFile, staged_markers: bool) -> u64 {
    let mut hasher = crate::hash::Fnv1aHasher::new();
    hasher.write(file.display_path().to_string_lossy().as_bytes());
    hasher.write(&[
        file.status.as_char() as u8,
        file.is_binary as u8,
        file.is_too_large as u8,
    ]);
    hasher.write(&file.content_hash.to_le_bytes());
    if staged_markers {
        // Staging changes the marks but not the content.
        hasher.write(&crate::vcs::stage_marks::stage_marks_hash(file).to_le_bytes());
    }
    hasher.finish()
}

/// Order-insensitive fingerprint of a whole diff. Sorting the per-file hashes
/// compares two lists as sets, which is required because the stored list is
/// sorted by directory and a freshly fetched one is not (see
/// `sort_files_by_directory`).
/// Commit messages are synthetic and never returned by a VCS diff fetch.
fn diff_files_fingerprint(files: &[DiffFile], staged_markers: bool) -> u64 {
    let mut per_file: Vec<u64> = files
        .iter()
        .filter(|file| !file.is_commit_message)
        .map(|file| file_fingerprint(file, staged_markers))
        .collect();
    per_file.sort_unstable();
    let mut hasher = crate::hash::Fnv1aHasher::new();
    for hash in per_file {
        hasher.write(&hash.to_le_bytes());
    }
    hasher.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_file(
        path: &str,
        status: FileStatus,
        content_hash: u64,
        is_binary: bool,
        is_too_large: bool,
    ) -> DiffFile {
        DiffFile {
            old_path: None,
            new_path: Some(PathBuf::from(path)),
            status,
            hunks: vec![],
            is_binary,
            is_too_large,
            is_commit_message: false,
            content_hash,
        }
    }

    fn file(path: &str) -> DiffFile {
        make_file(path, FileStatus::Modified, 0, false, false)
    }

    #[test]
    fn normalizes_dot_prefixed_path_filters() {
        let files = vec![file("README.md"), file("src/main.rs")];
        assert_eq!(
            paths(&App::filter_by_path(files.clone(), ".")),
            ["README.md", "src/main.rs"]
        );
        assert_eq!(
            paths(&App::filter_by_path(files.clone(), "./README.md")),
            ["README.md"]
        );
        assert_eq!(
            paths(&App::filter_by_path(files.clone(), "./src/")),
            ["src/main.rs"]
        );
        assert_eq!(paths(&App::filter_by_path(files, "")), Vec::<String>::new());

        let input = vec![PathBuf::from("README.md"), PathBuf::from("src/main.rs")];
        assert_eq!(App::filter_paths_by_pathspec(input.clone(), "."), input);
        assert_eq!(
            App::filter_paths_by_pathspec(input.clone(), "././src"),
            vec![PathBuf::from("src/main.rs")]
        );
        assert_eq!(
            App::filter_paths_by_pathspec(input.clone(), "./README.md"),
            vec![PathBuf::from("README.md")]
        );
        assert_eq!(
            App::filter_paths_by_pathspec(input, ""),
            Vec::<PathBuf>::new()
        );
    }

    #[test]
    fn should_match_for_identical_input() {
        let files = vec![file("a.rs"), file("b.rs")];
        let other = files.clone();
        assert_eq!(
            diff_files_fingerprint(&files, false),
            diff_files_fingerprint(&other, false)
        );
    }

    /// `apply_diff_files` stores files sorted by directory
    /// (`sort_files_by_directory`), while a fresh fetch returns raw backend
    /// order. Order-sensitivity here would report "changed" on every tick.
    #[test]
    fn should_match_when_same_files_arrive_in_a_different_order() {
        let forward = vec![file("a.rs"), file("b.rs"), file("c.rs")];
        let reversed = vec![file("c.rs"), file("b.rs"), file("a.rs")];
        assert_eq!(
            diff_files_fingerprint(&forward, false),
            diff_files_fingerprint(&reversed, false)
        );
    }

    #[test]
    fn should_differ_when_content_hash_changes() {
        let before = vec![make_file("a.rs", FileStatus::Modified, 1, false, false)];
        let after = vec![make_file("a.rs", FileStatus::Modified, 2, false, false)];
        assert_ne!(
            diff_files_fingerprint(&before, false),
            diff_files_fingerprint(&after, false)
        );
    }

    /// Staging changes only the marks. The watcher compares them when enabled.
    #[test]
    fn should_compare_stage_marks_only_when_enabled() {
        let mut unstaged = file("a.rs");
        unstaged.hunks = vec![crate::model::DiffHunk {
            header: String::new(),
            lines: vec![DiffLine {
                origin: crate::model::LineOrigin::Addition,
                content: "x".to_string(),
                raw_content: None,
                old_lineno: None,
                new_lineno: Some(1),
                highlighted_spans: None,
                stage: Some(crate::model::StageState::Unstaged),
            }],
            old_start: 0,
            old_count: 0,
            new_start: 1,
            new_count: 1,
        }];
        let mut staged = unstaged.clone();
        staged.hunks[0].lines[0].stage = Some(crate::model::StageState::Staged);
        let unstaged = &[unstaged];
        let staged = &[staged];
        assert_eq!(
            diff_files_fingerprint(unstaged, false),
            diff_files_fingerprint(staged, false)
        );
        assert_ne!(
            diff_files_fingerprint(unstaged, true),
            diff_files_fingerprint(staged, true)
        );
    }

    #[test]
    fn should_differ_when_status_changes() {
        let before = vec![make_file("a.rs", FileStatus::Modified, 1, false, false)];
        let after = vec![make_file("a.rs", FileStatus::Added, 1, false, false)];
        assert_ne!(
            diff_files_fingerprint(&before, false),
            diff_files_fingerprint(&after, false)
        );
    }

    #[test]
    fn should_differ_when_path_changes() {
        let before = vec![file("a.rs")];
        let after = vec![file("z.rs")];
        assert_ne!(
            diff_files_fingerprint(&before, false),
            diff_files_fingerprint(&after, false)
        );
    }

    #[test]
    fn should_differ_when_a_file_is_added() {
        let before = vec![file("a.rs")];
        let after = vec![file("a.rs"), file("b.rs")];
        assert_ne!(
            diff_files_fingerprint(&before, false),
            diff_files_fingerprint(&after, false)
        );
    }

    #[test]
    fn should_differ_when_a_file_is_removed() {
        let before = vec![file("a.rs"), file("b.rs")];
        let after = vec![file("a.rs")];
        assert_ne!(
            diff_files_fingerprint(&before, false),
            diff_files_fingerprint(&after, false)
        );
    }

    #[test]
    fn should_differ_when_binary_flag_flips_despite_equal_content_hash() {
        let before = vec![make_file("a.rs", FileStatus::Modified, 1, false, false)];
        let after = vec![make_file("a.rs", FileStatus::Modified, 1, true, false)];
        assert_ne!(
            diff_files_fingerprint(&before, false),
            diff_files_fingerprint(&after, false)
        );
    }

    #[test]
    fn should_differ_when_too_large_flag_flips_despite_equal_content_hash() {
        let before = vec![make_file("a.rs", FileStatus::Modified, 1, false, false)];
        let after = vec![make_file("a.rs", FileStatus::Modified, 1, false, true)];
        assert_ne!(
            diff_files_fingerprint(&before, false),
            diff_files_fingerprint(&after, false)
        );
    }

    /// Two diffs holding the same characters split across paths differently
    /// must not collide, so the combine step cannot lose path boundaries.
    #[test]
    fn should_differ_when_paths_are_split_differently_across_files() {
        let a = vec![file("ab"), file("c")];
        let b = vec![file("a"), file("bc")];
        assert_ne!(
            diff_files_fingerprint(&a, false),
            diff_files_fingerprint(&b, false)
        );
    }

    struct PolicyGitVcs {
        repo: git2::Repository,
        info: VcsInfo,
        whitespace_mode: DiffWhitespaceMode,
    }

    impl VcsBackend for PolicyGitVcs {
        fn info(&self) -> &VcsInfo {
            &self.info
        }

        fn get_working_tree_diff(&self, highlighter: &SyntaxHighlighter) -> Result<Vec<DiffFile>> {
            crate::vcs::git::diff::get_working_tree_diff(
                &self.repo,
                &self.whitespace_mode,
                true,
                highlighter,
            )
        }

        fn fetch_context_lines(
            &self,
            _file_path: &Path,
            _file_status: FileStatus,
            _ref_commit: Option<&str>,
            _start_line: u32,
            _end_line: u32,
        ) -> Result<Vec<DiffLine>> {
            Ok(Vec::new())
        }

        fn file_line_count(
            &self,
            _file_path: &Path,
            _file_status: FileStatus,
            _ref_commit: Option<&str>,
        ) -> Result<u32> {
            Ok(0)
        }
    }

    fn git_in(dir: &Path, args: &[&str]) {
        let output = std::process::Command::new("git")
            .args([
                "-c",
                "commit.gpgsign=false",
                "-c",
                "init.defaultRefFormat=files",
            ])
            .args(args)
            .current_dir(dir)
            .output()
            .expect("failed to run git");
        assert!(
            output.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn mixed_watch_repo() -> (tempfile::TempDir, git2::Repository) {
        let dir = tempfile::tempdir().expect("failed to create temp dir");
        let root = dir.path();
        git_in(root, &["init"]);
        git_in(root, &["config", "user.name", "Tuicr Test"]);
        git_in(root, &["config", "user.email", "tuicr@example.com"]);
        std::fs::write(root.join("data.json"), "{\"a\":1}\n").unwrap();
        std::fs::write(root.join("lib.rs"), "fn x(){}\n").unwrap();
        std::fs::write(root.join("app.py"), "x = 1\n").unwrap();
        git_in(root, &["add", "-A"]);
        git_in(root, &["commit", "-m", "base"]);
        std::fs::write(root.join("data.json"), "{ \"a\" : 1 }\n").unwrap();
        std::fs::write(root.join("lib.rs"), "fn x(){ }\n").unwrap();
        std::fs::write(root.join("app.py"), "x =  1\n").unwrap();
        let repo = git2::Repository::open(root).expect("open mixed repo");
        (dir, repo)
    }

    fn policy_vcs(repo: git2::Repository, mode: DiffWhitespaceMode) -> PolicyGitVcs {
        let root_path = repo.workdir().expect("workdir").to_path_buf();
        PolicyGitVcs {
            info: VcsInfo {
                root_path,
                head_commit: "HEAD".into(),
                branch_name: None,
                vcs_type: VcsType::Git,
            },
            repo,
            whitespace_mode: mode,
        }
    }

    fn named<'a>(files: &'a [DiffFile], path: &str) -> Option<&'a DiffFile> {
        files
            .iter()
            .find(|file| file.display_path() == Path::new(path))
    }

    /// The repro from #850: `feature` merged `main` after branching.
    fn merged_feature_repo() -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("failed to create temp dir");
        let root = dir.path();
        git_in(root, &["init", "-q", "-b", "main"]);
        git_in(root, &["config", "user.name", "Tuicr Test"]);
        git_in(root, &["config", "user.email", "tuicr@example.com"]);
        std::fs::write(root.join("base.txt"), "base\n").unwrap();
        git_in(root, &["add", "."]);
        git_in(root, &["commit", "-qm", "base"]);
        git_in(root, &["switch", "-qc", "feature"]);
        std::fs::write(root.join("feature.txt"), "feature\n").unwrap();
        git_in(root, &["add", "."]);
        git_in(root, &["commit", "-qm", "feature: add feature.txt"]);
        git_in(root, &["switch", "-q", "main"]);
        std::fs::write(root.join("main-only.txt"), "main\n").unwrap();
        git_in(root, &["add", "."]);
        git_in(root, &["commit", "-qm", "main: add main-only.txt"]);
        git_in(root, &["switch", "-q", "feature"]);
        git_in(root, &["merge", "-q", "--no-edit", "main"]);
        std::fs::write(root.join("feature.txt"), "feature\nmore\n").unwrap();
        git_in(root, &["commit", "-qam", "feature: edit feature.txt"]);
        dir
    }

    fn paths(files: &[DiffFile]) -> Vec<String> {
        let mut paths: Vec<String> = files
            .iter()
            .map(|file| file.display_path().to_string_lossy().into_owned())
            .collect();
        paths.sort();
        paths
    }

    #[test]
    fn reload_keeps_the_resolved_base_of_a_revision_range() {
        let dir = merged_feature_repo();
        let root = dir.path();
        let highlighter = SyntaxHighlighter::default();
        for preference in [GitBackendPreference::Libgit2, GitBackendPreference::Cli] {
            let vcs = crate::vcs::GitBackend::discover_from(
                root,
                preference,
                crate::vcs::VcsDiffOptions::default(),
            )
            .unwrap();
            // Each range form reloads as a plain range and with the working tree (`-w`).
            for (revisions, with_worktree) in [
                ("main...feature", false),
                ("main..feature", false),
                ("main...feature", true),
                ("main..feature", true),
            ] {
                let range = vcs.resolve_revision_range(revisions).unwrap();
                let ids = range.commit_ids.to_vec();
                let source = if with_worktree {
                    DiffSource::StagedUnstagedAndCommits(ids)
                } else {
                    DiffSource::CommitRange(ids)
                };
                let reload = |range| {
                    App::fetch_diff_files_for_source(
                        &vcs,
                        root,
                        &source,
                        range,
                        &highlighter,
                        DiffLoadOptions::default(),
                    )
                    .unwrap()
                };
                assert_eq!(
                    paths(&reload(Some(&range))),
                    ["feature.txt"],
                    "{preference:?} {revisions} worktree={with_worktree}"
                );
                // Without the resolved base, the merged-in file shows up.
                assert_eq!(
                    paths(&reload(None)),
                    ["feature.txt", "main-only.txt"],
                    "{preference:?} {revisions} worktree={with_worktree}"
                );
            }
        }
    }

    #[test]
    fn reload_of_a_narrowed_selection_ignores_the_revision_range() {
        let dir = merged_feature_repo();
        let root = dir.path();
        let vcs = crate::vcs::GitBackend::discover_from(
            root,
            GitBackendPreference::Libgit2,
            crate::vcs::VcsDiffOptions::default(),
        )
        .unwrap();
        let range = vcs.resolve_revision_range("main...feature").unwrap();
        let newest = range.commit_ids.last().unwrap().clone();
        let files = App::fetch_diff_files_for_source(
            &vcs,
            root,
            &DiffSource::CommitRange(vec![newest]),
            Some(&range),
            &SyntaxHighlighter::default(),
            DiffLoadOptions::default(),
        )
        .unwrap();
        // Only the last commit's own change, diffed from its parent.
        assert_eq!(paths(&files), ["feature.txt"]);
        assert_eq!(files[0].status, FileStatus::Modified);
    }

    #[test]
    fn watch_worker_open_options_retain_whitespace_overrides() {
        let mode = DiffWhitespaceMode::Auto(crate::vcs::WhitespaceAutoPolicy::with_overrides([
            ("rs".into(), false),
            ("custom".into(), true),
        ]));
        let options = AppStartupOptions {
            include_untracked: false,
            staged_markers: true,
            revisions: None,
            working_tree: false,
            path_filter: None,
            file_path: None,
            all_files: false,
            forge_backend_options: ForgeBackendOptions::default(),
            pr_comments_visibility: None,
            git_backend_preference: GitBackendPreference::Cli,
            diff_whitespace_mode: mode.clone(),
            commit_selection: CommitSelectionStart::All,
            pr_target: None,
            pr_current_branch: false,
            repo_url_override: None,
            stdin_diff: None,
        };
        let captured = options.vcs_open_options();
        assert!(!captured.include_untracked);
        assert!(captured.load_options(None).staged_markers);
        assert_eq!(captured.git_backend_preference, GitBackendPreference::Cli);
        assert_eq!(captured.diff_whitespace_mode, mode);
        assert_eq!(captured.clone().diff_whitespace_mode, mode);
    }

    #[test]
    fn watch_reload_mixed_file_diff_matches_initial_auto_load() {
        let (dir, repo) = mixed_watch_repo();
        let mode = DiffWhitespaceMode::Auto(crate::vcs::WhitespaceAutoPolicy::with_overrides([
            ("rs".into(), false),
            ("custom".into(), true),
        ]));
        let captured = VcsOpenOptions {
            include_untracked: true,
            staged_markers: false,
            git_backend_preference: GitBackendPreference::Libgit2,
            diff_whitespace_mode: mode.clone(),
        };
        let vcs = policy_vcs(repo, captured.diff_whitespace_mode.clone());
        let highlighter = SyntaxHighlighter::default();
        let initial = App::fetch_diff_files_for_source(
            &vcs,
            &vcs.info.root_path,
            &DiffSource::WorkingTree,
            None,
            &highlighter,
            DiffLoadOptions::default(),
        )
        .expect("initial mixed load");
        assert!(
            named(&initial, "data.json")
                .map(|file| file.hunks.is_empty())
                .unwrap_or(true),
            "json whitespace should be ignored in auto mode"
        );
        assert!(
            named(&initial, "lib.rs")
                .map(|file| !file.hunks.is_empty())
                .unwrap_or(false),
            "rs=false override should keep Rust whitespace"
        );
        assert!(
            named(&initial, "app.py")
                .map(|file| !file.hunks.is_empty())
                .unwrap_or(false),
            "python whitespace should remain"
        );

        let unchanged = App::changed_diff_files_for_source(
            &vcs,
            &vcs.info.root_path,
            &DiffSource::WorkingTree,
            None,
            &highlighter,
            DiffLoadOptions::default(),
            diff_files_fingerprint(&initial, false),
        )
        .expect("unchanged watch fetch");
        assert!(
            unchanged.is_none(),
            "watch refresh with the same policy must match the initial load"
        );

        std::fs::write(dir.path().join("app.py"), "x =  2\n").unwrap();
        let refreshed = App::changed_diff_files_for_source(
            &vcs,
            &vcs.info.root_path,
            &DiffSource::WorkingTree,
            None,
            &highlighter,
            DiffLoadOptions::default(),
            diff_files_fingerprint(&initial, false),
        )
        .expect("changed watch fetch")
        .expect("python edit should change the fingerprint");
        let reloaded = App::fetch_diff_files_for_source(
            &vcs,
            &vcs.info.root_path,
            &DiffSource::WorkingTree,
            None,
            &highlighter,
            DiffLoadOptions::default(),
        )
        .expect("reload after python edit");
        assert_eq!(
            diff_files_fingerprint(&refreshed, false),
            diff_files_fingerprint(&reloaded, false)
        );
        assert!(
            named(&refreshed, "lib.rs")
                .map(|file| !file.hunks.is_empty())
                .unwrap_or(false),
            "watch reload must keep the rs=false override"
        );
    }

    /// Minimal `VcsBackend` for testing `set_ignore_whitespace` without
    /// calling `detect_vcs`.
    struct IgnoreWhitespaceTestVcs {
        info: VcsInfo,
    }

    impl VcsBackend for IgnoreWhitespaceTestVcs {
        fn info(&self) -> &VcsInfo {
            &self.info
        }

        fn get_working_tree_diff(&self, _highlighter: &SyntaxHighlighter) -> Result<Vec<DiffFile>> {
            Ok(Vec::new())
        }

        fn fetch_context_lines(
            &self,
            _file_path: &Path,
            _file_status: FileStatus,
            _ref_commit: Option<&str>,
            _start_line: u32,
            _end_line: u32,
        ) -> Result<Vec<DiffLine>> {
            Ok(Vec::new())
        }

        fn file_line_count(
            &self,
            _file_path: &Path,
            _file_status: FileStatus,
            _ref_commit: Option<&str>,
        ) -> Result<u32> {
            Ok(0)
        }
    }

    fn ignore_whitespace_test_vcs_info() -> VcsInfo {
        VcsInfo {
            root_path: PathBuf::from("/tmp/test"),
            head_commit: "abc123".to_string(),
            branch_name: Some("main".to_string()),
            vcs_type: VcsType::Git,
        }
    }

    #[test]
    fn set_ignore_whitespace_updates_mode() {
        let vcs_info = ignore_whitespace_test_vcs_info();
        let session = ReviewSession::new(
            vcs_info.root_path.clone(),
            vcs_info.head_commit.clone(),
            vcs_info.branch_name.clone(),
            SessionDiffSource::WorkingTree,
        );

        let mut app = App::build(
            Box::new(IgnoreWhitespaceTestVcs {
                info: vcs_info.clone(),
            }),
            vcs_info,
            Theme::dark(),
            None,
            false,
            Vec::new(),
            session,
            DiffSource::Piped,
            InputMode::Normal,
            Vec::new(),
            None,
            None,
        )
        .expect("failed to build test app");

        assert_eq!(
            app.vcs_open_options.diff_whitespace_mode,
            DiffWhitespaceMode::default()
        );

        app.set_ignore_whitespace(DiffWhitespaceMode::IgnoreAll);
        assert_eq!(
            app.vcs_open_options.diff_whitespace_mode,
            DiffWhitespaceMode::IgnoreAll
        );

        app.set_ignore_whitespace(DiffWhitespaceMode::Normal);
        assert_eq!(
            app.vcs_open_options.diff_whitespace_mode,
            DiffWhitespaceMode::Normal
        );

        app.set_ignore_whitespace(DiffWhitespaceMode::Auto(
            crate::vcs::traits::WhitespaceAutoPolicy::builtin(),
        ));
        assert!(matches!(
            app.vcs_open_options.diff_whitespace_mode,
            DiffWhitespaceMode::Auto(_)
        ));
    }

    #[test]
    fn toggle_ignore_whitespace_switches_between_ignore_all_and_normal() {
        let vcs_info = ignore_whitespace_test_vcs_info();
        let session = ReviewSession::new(
            vcs_info.root_path.clone(),
            vcs_info.head_commit.clone(),
            vcs_info.branch_name.clone(),
            SessionDiffSource::WorkingTree,
        );

        let mut app = App::build(
            Box::new(IgnoreWhitespaceTestVcs {
                info: vcs_info.clone(),
            }),
            vcs_info,
            Theme::dark(),
            None,
            false,
            Vec::new(),
            session,
            DiffSource::Piped,
            InputMode::Normal,
            Vec::new(),
            None,
            None,
        )
        .expect("failed to build test app");

        // Normal -> IgnoreAll
        app.set_ignore_whitespace(DiffWhitespaceMode::Normal);
        app.toggle_ignore_whitespace();
        assert_eq!(
            app.vcs_open_options.diff_whitespace_mode,
            DiffWhitespaceMode::IgnoreAll
        );

        // IgnoreAll -> Normal
        app.toggle_ignore_whitespace();
        assert_eq!(
            app.vcs_open_options.diff_whitespace_mode,
            DiffWhitespaceMode::Normal
        );

        // Auto -> IgnoreAll (auto seeds to ignore-all)
        app.set_ignore_whitespace(DiffWhitespaceMode::Auto(
            crate::vcs::traits::WhitespaceAutoPolicy::builtin(),
        ));
        app.toggle_ignore_whitespace();
        assert_eq!(
            app.vcs_open_options.diff_whitespace_mode,
            DiffWhitespaceMode::IgnoreAll
        );
    }

    #[test]
    fn set_ignore_whitespace_reopens_local_backend() {
        let vcs_info = ignore_whitespace_test_vcs_info();
        let session = ReviewSession::new(
            vcs_info.root_path.clone(),
            vcs_info.head_commit.clone(),
            vcs_info.branch_name.clone(),
            SessionDiffSource::WorkingTree,
        );

        let mut app = App::build(
            Box::new(IgnoreWhitespaceTestVcs {
                info: vcs_info.clone(),
            }),
            vcs_info,
            Theme::dark(),
            None,
            false,
            Vec::new(),
            session,
            DiffSource::WorkingTree,
            InputMode::Normal,
            Vec::new(),
            None,
            None,
        )
        .expect("failed to build test app");

        let initial_mode = app.vcs_open_options.diff_whitespace_mode.clone();
        let initial_root = app.vcs_info.root_path.clone();

        app.set_ignore_whitespace(DiffWhitespaceMode::IgnoreAll);

        // Mode should either be IgnoreAll (reload succeeded) or reverted
        // to initial (reload failed and we restored the old backend).
        assert!(
            matches!(
                app.vcs_open_options.diff_whitespace_mode,
                DiffWhitespaceMode::IgnoreAll
            ) || app.vcs_open_options.diff_whitespace_mode == initial_mode,
            "mode should be IgnoreAll or reverted to {initial_mode:?}"
        );

        // If reload succeeded, vcs_info.root_path should reflect the real repo,
        // proving the backend was reopened.
        if matches!(
            app.vcs_open_options.diff_whitespace_mode,
            DiffWhitespaceMode::IgnoreAll
        ) {
            assert_ne!(
                app.vcs_info.root_path, initial_root,
                "backend should have been reopened with real repo path"
            );
        }
    }

    /// Setting an already-active whitespace mode reports the current mode but
    /// does not reload the diff or reopen the backend.
    #[test]
    fn set_ignore_whitespace_same_mode_reports_current_without_reload() {
        let vcs_info = ignore_whitespace_test_vcs_info();
        let session = ReviewSession::new(
            vcs_info.root_path.clone(),
            vcs_info.head_commit.clone(),
            vcs_info.branch_name.clone(),
            SessionDiffSource::WorkingTree,
        );

        // Non-local source (Piped): no backend to reopen.
        let mut app = App::build(
            Box::new(IgnoreWhitespaceTestVcs {
                info: vcs_info.clone(),
            }),
            vcs_info,
            Theme::dark(),
            None,
            false,
            Vec::new(),
            session,
            DiffSource::Piped,
            InputMode::Normal,
            Vec::new(),
            None,
            None,
        )
        .expect("failed to build test app");

        assert_eq!(
            app.vcs_open_options.diff_whitespace_mode,
            DiffWhitespaceMode::Normal
        );

        // Same mode as the default: mode unchanged, but a status message is shown.
        app.set_ignore_whitespace(DiffWhitespaceMode::Normal);
        assert_eq!(
            app.vcs_open_options.diff_whitespace_mode,
            DiffWhitespaceMode::Normal
        );
        assert_eq!(
            app.message.as_ref().map(|m| &m.content),
            Some(&"Ignore whitespace: normal".to_string())
        );

        // A real change is still applied and reported.
        app.set_ignore_whitespace(DiffWhitespaceMode::IgnoreAll);
        assert_eq!(
            app.vcs_open_options.diff_whitespace_mode,
            DiffWhitespaceMode::IgnoreAll
        );
        assert_eq!(
            app.message.as_ref().map(|m| &m.content),
            Some(&"Ignore whitespace: ignore all".to_string())
        );

        // Same mode again: still reports the current mode.
        app.set_ignore_whitespace(DiffWhitespaceMode::IgnoreAll);
        assert_eq!(
            app.message.as_ref().map(|m| &m.content),
            Some(&"Ignore whitespace: ignore all".to_string())
        );
        assert_eq!(
            app.vcs_open_options.diff_whitespace_mode,
            DiffWhitespaceMode::IgnoreAll
        );
    }
}
