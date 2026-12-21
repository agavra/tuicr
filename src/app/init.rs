use super::*;

#[derive(Clone, Copy)]
pub(in crate::app) struct PrDisplayOptions {
    pub(in crate::app) backend: ForgeBackendOptions,
    pub(in crate::app) comments_visibility:
        Option<crate::forge::remote_comments::PrCommentsVisibility>,
}

impl App {
    pub fn new(
        theme: Theme,
        comment_type_configs: Option<Vec<CommentTypeConfig>>,
        output_to_stdout: bool,
        options: AppStartupOptions<'_>,
    ) -> Result<Self> {
        Self::new_with_revision_drafts(theme, comment_type_configs, output_to_stdout, options, &[])
    }

    /// Open a local Git revision review with explicit draft paths from the checkout.
    pub fn new_with_revision_drafts(
        theme: Theme,
        comment_type_configs: Option<Vec<CommentTypeConfig>>,
        output_to_stdout: bool,
        options: AppStartupOptions<'_>,
        draft_paths: &[String],
    ) -> Result<Self> {
        // `tuicr pr <target>` mode: enter PR review directly, skipping the
        // selector. Errors here surface before TUI startup like other
        // startup failures.
        // `tuicr pr` with no target (`pr_current_branch`) resolves the PR for
        // the checkout's branch once the forge backend exists.
        if options.pr_target.is_some() || options.pr_current_branch {
            return Self::new_from_pr_target_with_pr_display_options(
                theme,
                comment_type_configs,
                output_to_stdout,
                options.pr_target,
                options.repo_url_override.clone(),
                options.commit_selection,
                PrDisplayOptions {
                    backend: options.forge_backend_options,
                    comments_visibility: options.pr_comments_visibility,
                },
                options.vcs_open_options(),
            );
        }

        // Piped diff (e.g. `git diff | tuicr` or `pager.diff = tuicr`)
        if let Some(diff_text) = options.stdin_diff {
            let vcs = Box::new(crate::vcs::stdin::StdinBackend::new(diff_text.to_string())?);
            let vcs_info = vcs.info().clone();
            let highlighter = theme.syntax_highlighter();
            let diff_files = vcs.get_working_tree_diff(highlighter)?;
            let diff_files = Self::filter_ignored_diff_files(&vcs_info.root_path, diff_files);
            if diff_files.is_empty() {
                return Err(TuicrError::NoChanges);
            }
            let session = Self::load_or_create_session(&vcs_info, SessionDiffSource::WorkingTree);

            let mut app = Self::build(
                vcs,
                vcs_info,
                theme,
                comment_type_configs,
                output_to_stdout,
                diff_files,
                session,
                DiffSource::Piped,
                InputMode::Normal,
                Vec::new(),
                None, // no path_filter
                options.repo_url_override.clone(),
            )?;
            app.focused_panel = FocusedPanel::Diff;
            return Ok(app);
        }

        // --file mode: open a single file for annotation without VCS
        if let Some(file_path) = options.file_path {
            let file_backend = FileBackend::new(file_path)?;
            let session_source = match file_backend.mode() {
                crate::vcs::file::FileMode::Single => SessionDiffSource::File,
                crate::vcs::file::FileMode::Directory => SessionDiffSource::WorkingTree,
                crate::vcs::file::FileMode::Pristine => {
                    unreachable!("--file does not construct pristine mode")
                }
            };
            let vcs = Box::new(file_backend);
            let vcs_info = vcs.info().clone();
            let highlighter = theme.syntax_highlighter();
            let diff_files = vcs.get_working_tree_diff(highlighter)?;
            let session = Self::load_or_create_session(&vcs_info, session_source);

            let mut app = Self::build(
                vcs,
                vcs_info,
                theme,
                comment_type_configs,
                output_to_stdout,
                diff_files,
                session,
                DiffSource::WorkingTree,
                InputMode::Normal,
                Vec::new(),
                None, // no path_filter
                options.repo_url_override.clone(),
            )?;

            // Hide the file list only when reviewing a single file; in
            // directory mode the user needs the list to navigate.
            if app.diff_files.len() == 1 {
                app.show_file_list = false;
            }
            app.focused_panel = FocusedPanel::Diff;

            return Ok(app);
        }

        // --all-files mode: enumerate every tracked file under the launch
        // directory through the backend and render in context-only mode for
        // whole-repo annotation. A directory with no backend that can list
        // tracked files surfaces as `NotARepository`.
        if options.all_files {
            let cwd = std::env::current_dir()
                .map_err(|_| TuicrError::NotARepository)?
                .canonicalize()
                .map_err(|_| TuicrError::NotARepository)?;
            let (paths, base_commit) = pristine_paths_and_session_key(
                &cwd,
                options.git_backend_preference,
                crate::vcs::VcsDiffOptions {
                    whitespace_mode: options.diff_whitespace_mode.clone(),
                    include_untracked: options.include_untracked,
                },
            )?;

            let vcs = Box::new(FileBackend::new_pristine(paths, cwd.clone())?);
            let mut vcs_info = vcs.info().clone();
            vcs_info.head_commit = base_commit;
            let highlighter = theme.syntax_highlighter();
            let diff_files = vcs.get_working_tree_diff(highlighter)?;
            // The backend's tracked set already honors its own ignore rules,
            // but `.tuicrignore` is tuicr-specific. Run the same post-VCS
            // filter every other mode uses so users can elide tracked-but-
            // boring files (lockfiles, generated docs) from the review surface.
            let diff_files = Self::filter_ignored_diff_files(&cwd, diff_files);
            if diff_files.is_empty() {
                return Err(TuicrError::NoChanges);
            }
            let session = Self::load_or_create_session(&vcs_info, SessionDiffSource::Pristine);

            let mut app = Self::build(
                vcs,
                vcs_info,
                theme,
                comment_type_configs,
                output_to_stdout,
                diff_files,
                session,
                DiffSource::WorkingTree,
                InputMode::Normal,
                Vec::new(),
                None, // no path_filter
                options.repo_url_override.clone(),
            )?;

            app.is_pristine_mode = true;
            app.focused_panel = FocusedPanel::Diff;
            // Force unified view: pristine mode has no diff, so side-by-side
            // would render two identical panes. The `:diff` command is gated
            // separately so the user cannot toggle back.
            app.diff_view_mode = DiffViewMode::Unified;
            // Default `--all-files` to single-file view: every tracked file
            // in one continuous scroll is overwhelming on large repos -- both
            // visually and at startup, since pristine still loads the whole
            // tree before render. `:focus` / `<leader>f` toggles back.
            app.is_single_file_view = true;
            if app.diff_state.viewport_width == 0 && app.review_comments_render_height() > 0 {
                app.pending_single_file_view_start = true;
            } else {
                app.snap_single_file_view_start();
            }

            return Ok(app);
        }

        let vcs = crate::profile::time("startup.detect_vcs", || {
            detect_vcs(
                options.git_backend_preference,
                crate::vcs::VcsDiffOptions {
                    whitespace_mode: options.diff_whitespace_mode.clone(),
                    include_untracked: options.include_untracked,
                },
            )
        })?;
        let vcs_info = vcs.info().clone();
        let highlighter =
            crate::profile::time("startup.syntax_highlighter", || theme.syntax_highlighter());
        let diff_load_options = DiffLoadOptions {
            path_filter: options.path_filter,
            staged_markers: options.staged_markers,
        };
        // Determine the diff source, files, and session based on input.
        // Four paths:
        //   1. -r + -w: combined commit range and uncommitted changes
        //   2. -r only: commit range
        //   3. -w only: working tree directly (skip commit selector)
        //   4. neither: commit selection UI
        if let Some(revisions) = options.revisions {
            if !draft_paths.is_empty() && !vcs.supports_revision_drafts() {
                return Err(crate::vcs::revision_drafts_unsupported());
            }
            let revision_range = crate::profile::time_with(
                "startup.resolve_revision_range",
                || vcs.resolve_revision_range(revisions),
                |result| match result {
                    Ok(range) => format!("commits={}", range.commit_ids.len()),
                    Err(e) => format!("error={e}"),
                },
            )?;
            let commit_ids = revision_range.commit_ids.to_vec();

            if commit_ids.is_empty() && !options.working_tree {
                // Commit-range sessions need a selected commit for their identity.
                // Preserve the ordinary empty-diff result instead of letting the
                // session constructor unwrap an absent final commit.
                return Err(TuicrError::NoChanges);
            }

            if options.working_tree && commit_ids.is_empty() {
                // An empty range has no commit identity for a combined session;
                // preserve `-w` behavior and review only staged/unstaged changes.
                let diff_files = Self::get_working_tree_diff_with_ignore(
                    vcs.as_ref(),
                    &vcs_info.root_path,
                    highlighter,
                    diff_load_options,
                )?;
                let session =
                    Self::load_or_create_session(&vcs_info, SessionDiffSource::StagedAndUnstaged);
                let app = Self::build(
                    vcs,
                    vcs_info,
                    theme,
                    comment_type_configs,
                    output_to_stdout,
                    diff_files,
                    session,
                    DiffSource::StagedAndUnstaged,
                    InputMode::Normal,
                    Vec::new(),
                    options.path_filter,
                    options.repo_url_override.clone(),
                )?
                .with_vcs_open_options(options.vcs_open_options());
                return Ok(app);
            }

            if options.working_tree {
                // Combined: commit range + staged/unstaged changes
                let diff_files = Self::get_working_tree_with_commits_diff_with_ignore(
                    vcs.as_ref(),
                    &vcs_info.root_path,
                    &revision_range,
                    highlighter,
                    options.path_filter,
                )?;
                let session = Self::load_or_create_staged_unstaged_and_commits_session(
                    &vcs_info,
                    &commit_ids,
                );
                let review_commits: Vec<CommitInfo> = crate::profile::time_with(
                    "startup.selected_commit_info",
                    || vcs.get_commits_info(&commit_ids),
                    profile_commit_result,
                )?
                .into_iter()
                .rev()
                .collect();
                // Prepend the staged/unstaged entries `worktree_row_status` calls for
                let worktree_status = Self::get_change_status_with_ignore(
                    vcs.as_ref(),
                    &vcs_info.root_path,
                    highlighter,
                    options.path_filter,
                )?;
                let rows = Self::worktree_row_status(vcs.working_copy_model(), worktree_status);
                let mut all_commits = Vec::new();
                if rows.staged {
                    all_commits.push(Self::staged_commit_entry());
                }
                if rows.unstaged {
                    all_commits.push(Self::unstaged_commit_entry());
                }
                all_commits.extend(review_commits);

                let mut app = Self::build(
                    vcs,
                    vcs_info,
                    theme,
                    comment_type_configs.clone(),
                    output_to_stdout,
                    diff_files,
                    session,
                    DiffSource::StagedUnstagedAndCommits(commit_ids),
                    InputMode::Normal,
                    Vec::new(),
                    options.path_filter,
                    options.repo_url_override.clone(),
                )?
                .with_vcs_open_options(options.vcs_open_options());
                app.revision_review = Some(RevisionReview {
                    range: revision_range,
                    draft_paths: Vec::new(),
                    spec: Some(revisions.to_string()),
                });

                app.worktree_status = Some(worktree_status);
                app.install_review_commits(all_commits, options.commit_selection)?;

                return Ok(app);
            }

            let mut session =
                Self::load_or_create_revision_session(&vcs_info, &commit_ids, revisions);
            let saved_draft_paths = session.revision_draft_paths.clone();
            let saved_replaced_draft_paths = session.revision_replaced_draft_paths.clone();
            let existing_session_path = crate::persistence::storage::session_path(&session)
                .ok()
                .filter(|path| path.exists());
            let mut explicit_drafts_changed = false;
            let (revision_review, diff_files, draft_warnings) = if !draft_paths.is_empty() {
                let draft_paths = vcs.resolve_revision_draft_paths(draft_paths)?;
                explicit_drafts_changed = saved_draft_paths != draft_paths;
                Self::update_replaced_revision_drafts(
                    &mut session.revision_replaced_draft_paths,
                    &saved_draft_paths,
                    &draft_paths,
                );
                session.revision_draft_paths = draft_paths.clone();
                let revision_review = RevisionReview {
                    range: revision_range,
                    draft_paths,
                    spec: Some(revisions.to_string()),
                };
                let diff_files = Self::fetch_diff_files_with_revision_review(
                    vcs.as_ref(),
                    &vcs_info.root_path,
                    &DiffSource::CommitRange(commit_ids.clone()),
                    Some(&revision_review),
                    highlighter,
                    diff_load_options,
                )?;
                (revision_review, diff_files, Vec::new())
            } else if !session.revision_draft_paths.is_empty() {
                let saved_drafts = session.revision_draft_paths.clone();
                let diff_files = Self::fetch_diff_files_for_source(
                    vcs.as_ref(),
                    &vcs_info.root_path,
                    &DiffSource::CommitRange(commit_ids.clone()),
                    Some(&revision_range),
                    highlighter,
                    diff_load_options,
                );
                let (diff_files, loaded_paths, skipped) = Self::append_resumed_revision_drafts(
                    diff_files,
                    vcs.as_ref(),
                    &saved_drafts,
                    highlighter,
                )?;
                // Keep the saved list (including skipped drafts) on the session;
                // only the loaded ones are active in this view.
                let revision_review = RevisionReview {
                    range: revision_range,
                    draft_paths: loaded_paths,
                    spec: Some(revisions.to_string()),
                };
                (revision_review, diff_files, skipped)
            } else {
                let revision_review = RevisionReview {
                    range: revision_range,
                    draft_paths: Vec::new(),
                    spec: Some(revisions.to_string()),
                };
                let diff_files = Self::fetch_diff_files_with_revision_review(
                    vcs.as_ref(),
                    &vcs_info.root_path,
                    &DiffSource::CommitRange(commit_ids.clone()),
                    Some(&revision_review),
                    highlighter,
                    diff_load_options,
                )?;
                (revision_review, diff_files, Vec::new())
            };
            // Get commit info for the inline commit selector
            let review_commits = crate::profile::time_with(
                "startup.selected_commit_info",
                || vcs.get_commits_info(&commit_ids),
                profile_commit_result,
            )?;
            // Reverse to newest-first display order
            let review_commits: Vec<CommitInfo> = review_commits.into_iter().rev().collect();
            let replaced_draft_paths = session.revision_replaced_draft_paths.clone();
            let replaced_drafts_changed = replaced_draft_paths != saved_replaced_draft_paths;

            let mut app = Self::build(
                vcs,
                vcs_info,
                theme,
                comment_type_configs.clone(),
                output_to_stdout,
                diff_files,
                session,
                DiffSource::CommitRange(commit_ids),
                InputMode::Normal,
                Vec::new(),
                options.path_filter,
                options.repo_url_override.clone(),
            )?
            .with_vcs_open_options(options.vcs_open_options());
            app.revision_review = Some(revision_review);

            app.install_review_commits(review_commits, options.commit_selection)?;
            // Explicit `--file` paths replace the saved draft list; keep the
            // existing session file in step so a later resume or selector
            // confirm reads the live list instead of an older saved one.
            let mut notice = Self::revision_draft_warning(&draft_warnings, &replaced_draft_paths);
            if (explicit_drafts_changed || replaced_drafts_changed)
                && existing_session_path.is_some()
                && let Err(e) = app.save_current_session_merging_external()
            {
                let save_failure = format!("Failed to save review session: {e}");
                notice = Some(match notice {
                    Some(warning) => format!("{save_failure}; {warning}"),
                    None => save_failure,
                });
            }
            if let Some(warning) = notice {
                app.set_warning(warning);
            }

            Ok(app)
        } else if options.working_tree {
            // Skip commit selector, go straight to working tree diff
            let diff_files = Self::get_working_tree_diff_with_ignore(
                vcs.as_ref(),
                &vcs_info.root_path,
                highlighter,
                diff_load_options,
            )?;
            let session =
                Self::load_or_create_session(&vcs_info, SessionDiffSource::StagedAndUnstaged);

            let app = Self::build(
                vcs,
                vcs_info,
                theme,
                comment_type_configs,
                output_to_stdout,
                diff_files,
                session,
                DiffSource::StagedAndUnstaged,
                InputMode::Normal,
                Vec::new(),
                options.path_filter,
                options.repo_url_override.clone(),
            )?
            .with_vcs_open_options(options.vcs_open_options());

            Ok(app)
        } else {
            let change_status = Self::get_change_status_with_ignore(
                vcs.as_ref(),
                &vcs_info.root_path,
                highlighter,
                options.path_filter,
            )?;
            let has_staged_changes = change_status.staged;
            let has_unstaged_changes = change_status.unstaged;

            // No eager working-tree-diff fetch — the selector only needs to
            // know which side has changes. The actual
            // diff loads when the user picks one (load_staged_selection /
            // load_unstaged_selection / load_staged_and_unstaged_selection).

            let commits = crate::profile::time_with(
                "startup.recent_commits",
                || vcs.get_recent_commits(0, VISIBLE_COMMIT_COUNT),
                profile_commit_result,
            )?;
            if !has_staged_changes && !has_unstaged_changes && commits.is_empty() {
                return Err(TuicrError::NoChanges);
            }

            // Rows come from `worktree_row_status`, which keeps both for Git
            // even when a side is empty. The default source below still
            // follows the real status.
            let rows = Self::worktree_row_status(vcs.working_copy_model(), change_status);
            let mut commit_list = commits.clone();
            if rows.staged {
                commit_list.insert(0, Self::staged_commit_entry());
            }
            if rows.unstaged {
                commit_list.insert(0, Self::unstaged_commit_entry());
            }

            let diff_source = if has_staged_changes && has_unstaged_changes {
                DiffSource::StagedAndUnstaged
            } else if has_staged_changes {
                DiffSource::Staged
            } else if has_unstaged_changes {
                DiffSource::Unstaged
            } else {
                DiffSource::WorkingTree
            };

            let session_source = if has_staged_changes && has_unstaged_changes {
                SessionDiffSource::StagedAndUnstaged
            } else if has_staged_changes {
                SessionDiffSource::Staged
            } else if has_unstaged_changes {
                SessionDiffSource::Unstaged
            } else {
                SessionDiffSource::WorkingTree
            };

            let session = Self::load_or_create_session(&vcs_info, session_source);

            let mut app = Self::build(
                vcs,
                vcs_info,
                theme,
                comment_type_configs,
                output_to_stdout,
                Vec::new(),
                session,
                diff_source,
                InputMode::CommitSelect,
                commit_list,
                options.path_filter,
                options.repo_url_override.clone(),
            )?
            .with_vcs_open_options(options.vcs_open_options());

            app.has_more_commit = commits.len() >= VISIBLE_COMMIT_COUNT;
            app.visible_commit_count = app.commit_list.len();
            app.commit_list_cursor = Self::initial_selector_cursor(&app.commit_list, change_status);
            app.worktree_status = Some(change_status);
            Ok(app)
        }
    }

    /// Keeps the local diff settings for the diff-watch worker and reloads.
    fn with_vcs_open_options(mut self, vcs_open_options: VcsOpenOptions) -> Self {
        self.vcs_open_options = vcs_open_options;
        self
    }

    /// Shared constructor: all `App::new` paths converge here.
    ///
    /// `pub(crate)` so render-snapshot tests in `ui::app_layout` can drive
    /// the full app through `render` without going through `App::new`'s
    /// filesystem/VCS requirements.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn build(
        vcs: Box<dyn VcsBackend>,
        vcs_info: VcsInfo,
        theme: Theme,
        comment_type_configs: Option<Vec<CommentTypeConfig>>,
        output_to_stdout: bool,
        diff_files: Vec<DiffFile>,
        mut session: ReviewSession,
        diff_source: DiffSource,
        input_mode: InputMode,
        commit_list: Vec<CommitInfo>,
        path_filter: Option<&str>,
        repo_url_override: Option<ForgeRepository>,
    ) -> Result<Self> {
        let persisted_session_snapshot = session.clone();
        // Ensure all diff files are registered in the session. Persisted PR
        // subsets hydrate through the full PR diff first; keep subset-specific
        // hunk keys alive until the selected diff is loaded.
        let preserve_hunks = matches!(diff_source, DiffSource::PullRequest(_))
            && session.commit_selection_range.is_some();
        Self::register_diff_files(&mut session, &diff_files, preserve_hunks);

        let has_more_commit = commit_list.len() >= VISIBLE_COMMIT_COUNT;
        let visible_commit_count = if commit_list.is_empty() {
            VISIBLE_COMMIT_COUNT
        } else {
            commit_list.len()
        };

        // PR sources arrive with a synthetic `forge:host/owner/repo` root, so
        // there is no on-disk root to record here. `new_from_pr_target` fills
        // it in from the launch directory after this returns.
        let local_repo_root = (!matches!(diff_source, DiffSource::PullRequest(_)))
            .then(|| vcs_info.root_path.clone());

        let comment_types = Self::resolve_comment_types(comment_type_configs);
        let default_comment_type = Self::first_comment_type(&comment_types);
        let session_path = crate::persistence::storage::session_path(&session).ok();
        let session_file_state = session_path
            .as_deref()
            .filter(|path| path.exists())
            .and_then(|path| SessionFileState::from_path(path).ok());
        let mut app = Self {
            theme,
            vcs,
            vcs_info,
            parked_vcs: None,
            local_repo_root,
            session,
            persisted_session_snapshot,
            session_path,
            session_file_state,
            review_watch_interval: Some(Duration::from_millis(DEFAULT_REVIEW_WATCH_INTERVAL_MS)),
            next_review_watch_at: Instant::now()
                + Duration::from_millis(DEFAULT_REVIEW_WATCH_INTERVAL_MS),
            next_active_heartbeat_at: SystemTime::now() + ACTIVE_SESSION_HEARTBEAT,
            diff_watch_interval: None,
            next_diff_watch_at: Instant::now(),
            last_diff_watch_error: None,
            diff_watch_reload: None,
            vcs_open_options: VcsOpenOptions::default(),
            ephemeral_session_paths: HashSet::new(),
            diff_files,
            diff_source,
            pending_editor_target: None,
            editor_override: None,
            editor_launches: Vec::new(),
            input_mode,
            focused_panel: FocusedPanel::Diff,
            diff_view_mode: DiffViewMode::Unified,
            relative_line_numbers: false,
            word_diff: true,
            wrap_style: WrapStyle::default(),
            cursor_side: LineSide::New,
            clipboard_override: None,
            clipboard_command: None,
            file_list_state: FileListState::default(),
            comment_navigator_state: CommentNavigatorState::default(),
            diff_state: DiffState::default(),
            help_state: HelpState::default(),
            summary_state: SummaryState::default(),
            file_filter: FileTreeFilter::default(),
            transparent_background: false,
            theme_picker: ThemePickerState::default(),
            file_picker: FilePickerState::default(),
            command_buffer: String::new(),
            command_completion: None,
            command_return_mode: InputMode::Normal,
            search_buffer: String::new(),
            last_search_pattern: None,
            diff_search_pattern: None,
            search_matches: Vec::new(),
            search_matches_stale: false,
            search_highlight_visible: false,
            search_highlight_enabled: true,
            search_return_mode: InputMode::Normal,
            overlay_return_mode: InputMode::Normal,
            comment_buffer: String::new(),
            comment_cursor: 0,
            comment_preferred_column: None,
            comment_vim_enabled: false,
            q_quits: false,
            advance_on_reviewed: false,
            copy_on_quit: CopyOnQuit::default(),
            comment_tab_width: crate::vcs::TAB_WIDTH,
            comment_vim_editor: None,
            comment_vim_command: None,
            comment_vim_pending: CommentVimPending::None,
            comment_type: default_comment_type,
            comment_types,
            comment_is_review_level: false,
            comment_is_file_level: true,
            comment_line: None,
            editing_comment_id: None,
            visual_selection: None,
            mouse_drag_active: false,
            comment_line_range: None,
            commit_list,
            commit_list_cursor: 0,
            commit_list_scroll_offset: 0,
            commit_list_viewport_height: 0,
            commit_selection_range: None,
            visible_commit_count,
            commit_page_size: COMMIT_PAGE_SIZE,
            has_more_commit,
            target_tab: TargetTab::Local,
            forge_repository: None,
            repo_url_override,
            canonical_resolved: false,
            pr_tab: PullRequestsTab::new(None),
            pr_list_viewport_height: 0,
            pr_list_inner_area: None,
            pr_filter_draft: None,
            sessions_tab: crate::app::sessions_tab::SessionsTab::default(),
            sessions_list_viewport_height: 0,
            pr_load_rx: None,
            pr_open_state: None,
            pr_open_rx: None,
            pr_reload_state: None,
            pr_reload_rx: None,
            forge_backend: None,
            forge_review_threads: Vec::new(),
            forge_review_summaries: Vec::new(),
            forge_review_threads_loading: false,
            pr_threads_rx: None,
            pending_draft_delete: None,
            pr_draft_delete_rx: None,
            pending_draft_state: None,
            pr_draft_state_rx: None,
            forge_config: crate::config::ForgeConfig::default(),
            username: crate::model::comment::DEFAULT_AUTHOR.to_string(),
            submit_state: None,
            submit_picker_cursor: 0,
            pr_submit_state: None,
            pr_submit_rx: None,
            current_pr_head: None,
            pr_info: None,
            pr_info_rows_cache: std::cell::RefCell::new(None),
            forge_backend_options: ForgeBackendOptions::default(),
            should_quit: false,
            full_redraw_pending: false,
            dirty: false,
            message: None,
            pending_confirm: None,
            supports_keyboard_enhancement: false,
            show_file_list: true,
            minimal_ui: false,
            pending_minimal_ui_start: false,
            file_list_position: FileListPosition::default(),
            compact_folders: false,
            is_pristine_mode: false,
            is_single_file_view: false,
            pending_single_file_view_start: false,
            revealed_reviewed_file: None,
            revealed_reviewed_hunk: None,
            primed_walk_next: false,
            primed_walk_prev: false,
            down_released_since_arm: false,
            up_released_since_arm: false,
            cursor_line_highlight: true,
            leader_key: crate::config::DEFAULT_LEADER_KEY,
            keymap: crate::input::Keymap::with_defaults(crate::config::DEFAULT_LEADER_KEY),
            pending_keys: Vec::new(),
            scroll_offset: 0,
            hunk_jump_align: HunkJumpAlign::Visible,
            mouse_scroll_lines: crate::config::DEFAULT_MOUSE_SCROLL_LINES,
            file_list_area: None,
            comment_navigator_area: None,
            diff_area: None,
            file_list_inner_area: None,
            comment_navigator_inner_area: None,
            diff_inner_area: None,
            commit_list_inner_area: None,
            diff_row_to_annotation: Vec::new(),
            expanded_dirs: HashSet::new(),
            expanded_top: HashMap::new(),
            expanded_bottom: HashMap::new(),
            file_line_count_cache: HashMap::new(),
            line_annotations: Vec::new(),
            colored_hunks: HashSet::new(),
            word_diff_ranges: HashMap::new(),
            output_to_stdout,
            pending_stdout_output: None,
            pending_exit_warning: None,
            comment_cursor_screen_pos: None,
            comment_input_annotation_offset: None,
            update_info: None,
            pending_count: None,
            pending_ctrl_c: None,
            pending_start_line: None,
            review_commits: Vec::new(),
            revision_review: None,
            pr_commits: Vec::new(),
            pr_last_reviewed_commit_index: None,
            pr_range_reload_state: None,
            pr_range_reload_rx: None,
            show_commit_selector: false,
            show_commits_on_open: true,
            commit_order: CommitOrder::default(),
            commit_selection_start: CommitSelectionStart::default(),
            initial_comments_visibility: None,
            worktree_status: None,
            commit_diff_cache: HashMap::new(),
            range_diff_files: None,
            saved_inline_selection: None,
            selector_opened_from_review: false,
            path_filter: path_filter.map(|s| s.to_string()),
            export: ExportConfig::default(),
            collapse_generated: true,
            count_generated: true,
            generated_files: HashSet::new(),
            collapse_override: HashMap::new(),
            generated_probed: HashSet::new(),
            generated_root: None,
        };
        // Auto-hide file list when path filter matches exactly one file
        if app.path_filter.is_some() && app.diff_files.len() == 1 {
            app.show_file_list = false;
            app.focused_panel = FocusedPanel::Diff;
        }
        app.sort_files_by_directory(true);
        app.expand_all_dirs();
        app.populate_file_line_count_cache();
        app.rebuild_annotations();
        app.detect_forge_repository();
        Ok(app)
    }

    /// Detect a GitHub forge repository from the local checkout, if any.
    /// Lazily called during startup — running this synchronously is fine
    /// because it only reads local config, never the network.
    fn detect_forge_repository(&mut self) {
        // An explicit repository override short-circuits detection: the user has told us
        // exactly which repo to target, so skip both the local-remote
        // probe and the `gh api` parent lookup that runs on PR-tab entry.
        if let Some(override_repo) = self.repo_url_override.clone() {
            self.forge_repository = Some(override_repo.clone());
            self.pr_tab = PullRequestsTab::new(Some(override_repo));
            self.canonical_resolved = true;
            return;
        }
        let repo = crate::forge::detect_forge_repository(&self.vcs_info.root_path);
        self.forge_repository = repo.clone();
        self.pr_tab = PullRequestsTab::new(repo);
    }

    /// Build the definition for the typeless [`CommentType::None`] default.
    /// It carries no definition and no explicit color (the fallback secondary
    /// color is used), and is never rendered as a `[TYPE]` prefix or badge.
    fn none_comment_type() -> CommentTypeDefinition {
        CommentTypeDefinition {
            id: CommentType::NONE_ID.to_string(),
            label: CommentType::NONE_ID.to_string(),
            definition: None,
            color: None,
        }
    }

    /// Resolve the effective, ordered list of comment types.
    ///
    /// With no `comment_types` config the only type is `None` — a fresh review
    /// defaults to untyped comments with no `[TYPE]` prefix. Configuring types
    /// overrides that default (the first configured type becomes the default),
    /// but `None` stays available: it is appended so it can still be cycled to.
    fn resolve_comment_types(
        comment_type_configs: Option<Vec<CommentTypeConfig>>,
    ) -> Vec<CommentTypeDefinition> {
        let Some(configs) = comment_type_configs else {
            return vec![Self::none_comment_type()];
        };

        let mut resolved = Vec::new();
        for config in configs {
            let id = config.id;
            let label = config.label.unwrap_or_else(|| id.clone());
            let definition = config.definition;
            let color = config
                .color
                .as_deref()
                .and_then(crate::theme::parse_color_value);
            resolved.push(CommentTypeDefinition {
                id,
                label,
                definition,
                color,
            });
        }

        if resolved.is_empty() {
            return vec![Self::none_comment_type()];
        }

        // Keep `None` selectable even when custom types are configured, unless
        // the user already declared a `none` entry themselves.
        if !resolved
            .iter()
            .any(|definition| definition.id == CommentType::NONE_ID)
        {
            resolved.push(Self::none_comment_type());
        }

        resolved
    }

    fn first_comment_type(comment_types: &[CommentTypeDefinition]) -> CommentType {
        comment_types
            .first()
            .map(|comment_type| CommentType::from_id(&comment_type.id))
            .unwrap_or_default()
    }

    pub(in crate::app) fn default_comment_type(&self) -> CommentType {
        Self::first_comment_type(&self.comment_types)
    }

    /// Human-facing label for a comment type, e.g. `SUGGESTION`. Returns an
    /// empty string for [`CommentType::None`] so callers render no badge.
    pub fn comment_type_label(&self, comment_type: &CommentType) -> String {
        super::resolve_comment_type_label(comment_type, &self.comment_types)
    }

    pub fn comment_type_color(&self, comment_type: &CommentType) -> Color {
        if let Some(definition) = self
            .comment_types
            .iter()
            .find(|definition| definition.id == comment_type.id())
            && let Some(color) = definition.color
        {
            return color;
        }

        match comment_type.id() {
            "note" => self.theme.comment_note,
            "suggestion" => self.theme.comment_suggestion,
            "issue" => self.theme.comment_issue,
            "praise" => self.theme.comment_praise,
            _ => self.theme.fg_secondary,
        }
    }

    pub(in crate::app) fn register_diff_files(
        session: &mut ReviewSession,
        diff_files: &[DiffFile],
        preserve_hunks: bool,
    ) {
        for file in diff_files {
            if preserve_hunks {
                session.add_diff_file_preserving_hunks(file);
            } else {
                session.add_diff_file(file);
            }
        }
    }

    /// Direct-entry PR open: `tuicr pr <target>`.
    pub fn new_from_pr_target(
        theme: Theme,
        comment_type_configs: Option<Vec<CommentTypeConfig>>,
        output_to_stdout: bool,
        target: &str,
        repo_url_override: Option<ForgeRepository>,
        commit_selection: CommitSelectionStart,
    ) -> Result<Self> {
        Self::new_from_pr_target_with_pr_display_options(
            theme,
            comment_type_configs,
            output_to_stdout,
            Some(target),
            repo_url_override,
            commit_selection,
            PrDisplayOptions {
                backend: ForgeBackendOptions::default(),
                comments_visibility: None,
            },
            VcsOpenOptions::default(),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn new_from_pr_target_with_pr_display_options(
        theme: Theme,
        comment_type_configs: Option<Vec<CommentTypeConfig>>,
        output_to_stdout: bool,
        target: Option<&str>,
        repo_url_override: Option<ForgeRepository>,
        commit_selection: CommitSelectionStart,
        display_options: PrDisplayOptions,
        vcs_open_options: VcsOpenOptions,
    ) -> Result<Self> {
        use crate::forge::pr_open::open_pull_request;

        // `None` is `tuicr pr` with no target: the PR is looked up below,
        // once the repository and backend are known.
        let parsed = target
            .map(crate::forge::parse_any_pull_request_target)
            .transpose()?;

        // Resolution order when the target lacks an explicit repo
        // (`tuicr pr 125`):
        //   1. resolved `--repo-url` or `--remote` override
        //   2. canonical of the local `origin` (gh api parent lookup —
        //      so `tuicr pr 125` from a fork checkout opens the PR on
        //      the upstream, matching the PR-tab behavior)
        //   3. detected local `origin` as the final fallback
        // URL- and owner-repo-hash targets carry their own repository, which
        // wins over all of the above since it's PR-specific.
        let launch_dir = std::env::current_dir().ok();
        let detected_repo = launch_dir
            .as_deref()
            .and_then(crate::forge::detect_forge_repository);
        let local_repo_root = launch_dir
            .as_deref()
            .and_then(|dir| checkout_root_for_launch_dir(dir, &vcs_open_options));

        let target_repo = crate::forge::pr_target_repository_default(
            parsed
                .as_ref()
                .and_then(|parsed| parsed.repository.as_ref()),
            repo_url_override.as_ref(),
            detected_repo.as_ref(),
        )
        .ok_or_else(|| {
            TuicrError::Forge(
                "tuicr pr <number> requires a local forge remote. \
                 Use owner/repo#N or a full PR URL outside a checkout."
                    .to_string(),
            )
        })?;

        // Use the local checkout for `.tuicrignore` only when it matches the
        // PR's target repository — using a foreign repo's checkout would
        // mis-filter the PR diff.
        let local_checkout_for_target = launch_dir
            .as_deref()
            .and_then(|root| crate::forge::local_checkout_for_repo(root, &target_repo));

        let backend = crate::forge::create_forge_backend(
            &target_repo,
            local_checkout_for_target.clone(),
            display_options.backend,
        );
        let parsed = match parsed {
            Some(parsed) => parsed,
            None => {
                let branch = launch_dir
                    .as_deref()
                    .and_then(|dir| current_branch_for_launch_dir(dir, &vcs_open_options))
                    .ok_or_else(|| {
                        TuicrError::Forge(
                            "Cannot tell which branch is checked out (detached HEAD, or not in a \
                             checkout). Pass a target: tuicr pr <number>."
                                .to_string(),
                        )
                    })?;
                let number = backend.find_pull_request_for_branch(&target_repo, &branch)?;
                crate::forge::traits::PullRequestTarget::number(number, format!("branch {branch}"))
            }
        };
        let mut opened = open_pull_request(
            backend.as_ref(),
            parsed,
            local_checkout_for_target.as_deref(),
        )?;
        // Seed before the persisted-session restore, which replaces the
        // fresh session wholesale, so a saved visibility always wins.
        if let Some(visibility) = display_options.comments_visibility {
            opened.session.remote_comments_visibility = visibility;
        }
        let opened = Self::opened_pr_with_persisted_session(opened)?;

        // Snapshot the PR details before consuming `opened` so we can kick
        // off the remote-thread fetch after the app is built.
        let details_for_threads = opened.details.clone();
        let mut app = Self::from_opened_pr(
            opened,
            backend,
            target_repo,
            theme,
            comment_type_configs,
            output_to_stdout,
            repo_url_override,
            display_options,
            commit_selection,
            local_repo_root,
            vcs_open_options,
        )?;
        // Spawn thread-fetch on startup; the main event loop will drain
        // the receiver via `poll_pr_threads_events` once it begins.
        app.spawn_pr_threads_fetch(&details_for_threads, local_checkout_for_target);
        Ok(app)
    }

    /// Post-open half of `tuicr pr <target>`: build the app around an
    /// already-opened PR. Split out so tests can supply the opened PR.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::app) fn from_opened_pr(
        opened: crate::forge::pr_open::OpenedPullRequest,
        backend: Box<dyn ForgeBackend>,
        target_repo: ForgeRepository,
        theme: Theme,
        comment_type_configs: Option<Vec<CommentTypeConfig>>,
        output_to_stdout: bool,
        repo_url_override: Option<ForgeRepository>,
        display_options: PrDisplayOptions,
        commit_selection: CommitSelectionStart,
        local_repo_root: Option<PathBuf>,
        vcs_open_options: VcsOpenOptions,
    ) -> Result<Self> {
        let pr_source = PullRequestDiffSource::from_details(&opened.details);
        let diff_source = DiffSource::PullRequest(Box::new(pr_source));
        let vcs_info = PrNoopVcs::placeholder_info(
            opened.session.repo_path.clone(),
            opened.details.head_sha.clone(),
            opened.details.head_ref_name.clone(),
        );
        // PrNoopVcs acts as a no-op VCS placeholder; PR context expansion
        // routes through the forge backend, not the VCS box.
        let vcs: Box<dyn VcsBackend> = Box::new(PrNoopVcs::new(vcs_info.clone()));

        let details_for_threads = opened.details.clone();
        let commits_for_selector = opened.commits.clone();
        let review_metadata = opened.review_metadata.clone();
        let mut app = Self::build(
            vcs,
            vcs_info,
            theme,
            comment_type_configs,
            output_to_stdout,
            opened.diff_files,
            opened.session,
            diff_source,
            InputMode::Normal,
            Vec::new(),
            None,
            repo_url_override,
        )?;
        app.forge_backend_options = display_options.backend;

        // `build` sees the PR's synthetic root, so record the real launch
        // directory here — PRs opened later from the PR tab resolve their
        // local checkout from it.
        app.local_repo_root = local_repo_root;
        app.vcs_open_options = vcs_open_options;
        // Wire the forge backend so context expansion routes through it.
        app.forge_backend = Some(backend);
        app.forge_repository = Some(target_repo);
        app.pr_info = Some(opened.pr_info);
        // PR open establishes the target repo directly; no further canonical
        // resolution needed on PR-tab entry (which won't happen anyway since
        // the user came straight from CLI into PR diff mode).
        app.canonical_resolved = true;
        app.current_pr_head = Some(details_for_threads.head_sha.clone());
        app.commit_selection_start = commit_selection;
        let since_last_review_message =
            app.apply_pr_commit_selector(commits_for_selector, review_metadata);
        // A strict selection starts a range reload below; keep the message
        // off the cumulative diff until that range has loaded.
        let range_reload_pending =
            Self::is_strict_commit_selection(app.commit_selection_range, app.pr_commits.len());
        app.rebuild_pr_diff_view(!range_reload_pending);
        if matches!(&app.diff_source, DiffSource::PullRequest(_))
            && let Some(range) = app.commit_selection_range
            && !app.pr_commits.is_empty()
            && (range.0 > 0 || range.1 + 1 < app.pr_commits.len())
        {
            app.spawn_pr_range_reload();
        }
        if let DiffSource::PullRequest(pr) = &app.diff_source.clone()
            && pr.is_read_only()
        {
            let reason = pr.read_only_reason().unwrap_or("read only");
            app.set_warning(format!(
                "This PR is {reason} — only :submit comment is allowed"
            ));
        } else if let Some(message) = since_last_review_message {
            app.set_message(message);
        }
        Ok(app)
    }
}

/// Branch checked out in the checkout containing `dir`, if it has one.
fn current_branch_for_launch_dir(
    dir: &std::path::Path,
    options: &VcsOpenOptions,
) -> Option<String> {
    crate::vcs::detect_vcs_in(dir, options.git_backend_preference, options.diff_options())
        .ok()
        .and_then(|vcs| vcs.info().branch_name.clone())
        .filter(|branch| !branch.is_empty())
}

/// The checkout root a `tuicr pr` launch directory belongs to, or `None`
/// outside any checkout. Local sessions are scoped by this root, so a
/// subdirectory launch must not narrow them and a non-checkout must not
/// scope the tab to the directory.
pub(in crate::app) fn checkout_root_for_launch_dir(
    dir: &std::path::Path,
    options: &VcsOpenOptions,
) -> Option<PathBuf> {
    crate::vcs::detect_vcs_in(dir, options.git_backend_preference, options.diff_options())
        .ok()
        .map(|vcs| vcs.info().root_path.clone())
}

/// `--all-files` paths under `cwd` and their `pristine:{head}:{path_hash}`
/// session key. `path_hash` is FNV-1a over each absolute path followed by a
/// newline, so a launch from a subdirectory keys its own session. A backend
/// without the capability keeps the `NotARepository` exit path.
pub(in crate::app) fn pristine_paths_and_session_key(
    cwd: &std::path::Path,
    git_backend_preference: GitBackendPreference,
    diff_options: crate::vcs::VcsDiffOptions,
) -> Result<(Vec<PathBuf>, String)> {
    let vcs = crate::vcs::detect_tracked_paths_vcs(cwd, git_backend_preference, diff_options)?;
    let paths = vcs.list_tracked_paths(cwd).map_err(|error| match error {
        TuicrError::UnsupportedOperation(_) => TuicrError::NotARepository,
        other => other,
    })?;

    let mut joined = Vec::new();
    for path in &paths {
        joined.extend_from_slice(path.as_os_str().as_encoded_bytes());
        joined.push(b'\n');
    }
    let path_hash = crate::hash::fnv1a_64(&joined);
    let head_or_none = vcs.short_head_id();
    Ok((paths, format!("pristine:{head_or_none}:{path_hash:016x}")))
}
