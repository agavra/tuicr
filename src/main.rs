use std::fs::File;
use std::io::{self, IsTerminal, Read, Write};
use std::sync::mpsc;
use std::time::Duration;

use crossterm::{
    event::{self, Event, KeyEventKind, MouseEventKind},
    execute, queue,
    terminal::{BeginSynchronizedUpdate, EndSynchronizedUpdate},
};

use tuicr::app::{self, App, AppStartupOptions, FocusedPanel};
use tuicr::cli::{SkillCommand, parse_cli_args};
use tuicr::config::IgnoreWhitespaceConfig;
use tuicr::editor::{EditorCommand, EditorError, EditorLaunch, EditorSurface, EditorTarget};
use tuicr::handler::{handle_mouse_event, handle_paste};
use tuicr::resume::ResumeReporter;
use tuicr::terminal_state::{TerminalFeatures, TerminalSession};
use tuicr::theme::{is_syntax_theme_fallback_warning, resolve_theme_with_config};
use tuicr::vcs::{DiffWhitespaceMode, GitBackendPreference, WhitespaceAutoPolicy};
use tuicr::{config, handler, profile, syntax, ui, update};

mod skill;

/// Hide the file list by default on narrow terminals.
const MIN_WIDTH_FOR_FILE_LIST: u16 = 100;

/// Upper bound on events consumed between two repaints. High enough that a whole
/// trackpad gesture collapses into one frame, low enough that held-key
/// auto-repeat still shows progress instead of sitting on a stale frame.
const EVENT_DRAIN_LIMIT: usize = 32;

fn preferred_startup_warning(warnings: &[String]) -> Option<&str> {
    warnings
        .iter()
        .find(|warning| is_syntax_theme_fallback_warning(warning))
        .or_else(|| warnings.first())
        .map(String::as_str)
}

/// How long the loop may wait for the next event after already consuming
/// `drained` of them: the first blocks so an idle TUI costs nothing, later ones
/// are only taken if already queued. `None` ends the burst.
fn event_drain_timeout(drained: usize) -> Option<Duration> {
    match drained {
        0 => Some(Duration::from_millis(50)),
        n if n < EVENT_DRAIN_LIMIT => Some(Duration::ZERO),
        _ => None,
    }
}

/// Room for a full repaint of a large terminal, so a frame leaves in one write.
const TTY_WRITE_BUFFER: usize = 1 << 16;

/// The `/dev/tty` writer under `--stdout`, buffered like `io::stdout()` is.
/// ratatui queues every cell's escape sequences separately, so a bare `File`
/// turns one frame into thousands of write(2) calls. Frames then take long
/// enough that zellij, which does not present a pane mid synchronized update,
/// shows nothing while a wheel scroll keeps tuicr redrawing. `terminal.draw`
/// and the `execute!` that ends each frame flush it.
fn buffered_tty<W: Write>(tty: W) -> io::BufWriter<W> {
    io::BufWriter::with_capacity(TTY_WRITE_BUFFER, tty)
}

fn should_probe_keyboard_enhancement(output_to_stdout: bool, stdin_is_terminal: bool) -> bool {
    !output_to_stdout && stdin_is_terminal
}

// Panic hooks run on every thread. Workers may unwind while the main
// thread continues drawing on the same terminal.
fn on_current_thread(restore: impl Fn()) -> impl Fn() {
    let owner = std::thread::current().id();
    move || {
        if std::thread::current().id() == owner {
            restore();
        }
    }
}

fn main() -> anyhow::Result<()> {
    // SAFETY: first thing in `main`, before any other thread exists.
    let mut resume = unsafe { ResumeReporter::take_from_env() };
    profile::init_from_env();

    let restore_terminal = on_current_thread(tuicr::terminal_state::restore_stdio_best_effort);
    let original_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic_info| {
        restore_terminal();
        original_hook(panic_info);
    }));

    // Parse CLI arguments and resolve theme
    // This also configures syntax highlighting colors before diff parsing
    let mut cli_args = profile::time("startup.parse_cli_args", parse_cli_args);
    if cli_args.update_command {
        let outcome = match cli_args.update_version.as_ref() {
            Some(version) => update::update_to_version(version)?,
            None => update::update_installed()?,
        };
        println!("{outcome}");
        return Ok(());
    }
    if let Some(review_command) = cli_args.review_command.take() {
        tuicr::review_cli::run(review_command)?;
        return Ok(());
    }
    if let Some(SkillCommand::Export { dir, force }) = cli_args.skill_command.take() {
        return skill::export(&dir, force);
    }

    // Check keyboard enhancement support before enabling raw mode.
    // Skip when --stdout is used because the probe writes escape sequences to stdout,
    // which would leak into the captured export output.
    let keyboard_enhancement_supported = if should_probe_keyboard_enhancement(
        cli_args.output_to_stdout,
        io::stdin().is_terminal(),
    ) {
        tuicr::terminal_state::supports_keyboard_enhancement()
    } else {
        false
    };

    // --path implies --working-tree unless -r is explicitly provided
    if cli_args.path_filter.is_some() && !cli_args.working_tree && cli_args.revisions.is_none() {
        cli_args.working_tree = true;
    }

    // Piped diff: only on explicit --stdin.
    let stdin_diff = if cli_args.stdin {
        if io::stdin().is_terminal() {
            eprintln!(
                "Error: --stdin expects a diff piped on stdin, e.g. `git diff | tuicr --stdin`"
            );
            std::process::exit(2);
        }
        let mut buf = Vec::new();
        io::stdin().read_to_end(&mut buf)?;
        Some(String::from_utf8_lossy(&buf).into_owned())
    } else {
        None
    };

    let mut startup_warnings = Vec::new();
    let config_outcome = profile::time("startup.load_config", || match config::load_config() {
        Ok(outcome) => outcome,
        Err(e) => {
            startup_warnings.push(format!("Failed to load config: {e}"));
            config::ConfigLoadOutcome::default()
        }
    });
    startup_warnings.extend(config_outcome.warnings);
    let (mut theme, theme_warnings) = profile::time("startup.resolve_theme", || {
        resolve_theme_with_config(
            cli_args.theme,
            cli_args.appearance,
            config_outcome
                .config
                .as_ref()
                .and_then(|cfg| cfg.theme.as_deref()),
            config_outcome
                .config
                .as_ref()
                .and_then(|cfg| cfg.theme_dark.as_deref()),
            config_outcome
                .config
                .as_ref()
                .and_then(|cfg| cfg.theme_light.as_deref()),
            config_outcome
                .config
                .as_ref()
                .and_then(|cfg| cfg.appearance.as_deref()),
        )
    })
    .unwrap_or_else(|err| {
        eprintln!("Error: {err}");
        std::process::exit(2);
    });
    startup_warnings.extend(theme_warnings);
    if let Ok(dir) = config::syntaxes_dir() {
        startup_warnings.extend(profile::time("startup.load_user_syntaxes", || {
            syntax::load_user_syntaxes(&dir)
        }));
    }

    let transparent = config_outcome
        .config
        .as_ref()
        .and_then(|cfg| cfg.transparent_background)
        .unwrap_or(true);
    if transparent {
        theme = theme.with_transparent_background();
    }

    let no_update_check = cli_args.no_update_check
        || config_outcome
            .config
            .as_ref()
            .and_then(|cfg| cfg.no_update_check)
            .unwrap_or(false);

    // Start update check in background (non-blocking)
    let update_rx = if !no_update_check {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let result = update::check_for_updates();
            let _ = tx.send(result); // Ignore send error if receiver dropped
        });
        Some(rx)
    } else {
        None
    };

    // Initialize app
    let git_backend_preference = GitBackendPreference::from_config(
        config_outcome
            .config
            .as_ref()
            .and_then(|cfg| cfg.backend.as_deref()),
    );
    let diff_whitespace_mode = match config_outcome.config.as_ref() {
        Some(cfg) => match cfg.ignore_whitespace {
            Some(IgnoreWhitespaceConfig::Auto) => DiffWhitespaceMode::Auto(
                WhitespaceAutoPolicy::with_overrides(cfg.ignore_whitespace_overrides.clone()),
            ),
            Some(IgnoreWhitespaceConfig::Bool(true)) => DiffWhitespaceMode::IgnoreAll,
            Some(IgnoreWhitespaceConfig::Bool(false)) | None => DiffWhitespaceMode::Normal,
        },
        None => DiffWhitespaceMode::Normal,
    };

    let include_untracked = config_outcome
        .config
        .as_ref()
        .and_then(|cfg| cfg.include_untracked)
        .unwrap_or(true);

    let resolve_remote = |name: &str| {
        let vcs = tuicr::vcs::GitBackend::discover(
            git_backend_preference,
            tuicr::vcs::VcsDiffOptions {
                whitespace_mode: diff_whitespace_mode.clone(),
                include_untracked,
            },
        )?;
        tuicr::forge::resolve_remote_repository(&vcs, name)
    };
    let repo_url_override = match (cli_args.remote.as_deref(), cli_args.repo_url.as_deref()) {
        (Some(name), _) => Some(resolve_remote(name)?),
        (None, Some(url)) => tuicr::forge::parse_any_remote_url(url),
        // The config applies to every checkout, so one without this remote
        // keeps the default repository instead of failing to start.
        (None, None) => config_outcome
            .config
            .as_ref()
            .and_then(|cfg| cfg.remote.as_deref())
            .and_then(|name| resolve_remote(name).ok()),
    };

    let commit_order = match config_outcome
        .config
        .as_ref()
        .and_then(|cfg| cfg.commit_order.as_deref())
    {
        Some("ascending") => app::CommitOrder::Ascending,
        _ => app::CommitOrder::Descending,
    };
    let commit_selection = match config_outcome
        .config
        .as_ref()
        .and_then(|cfg| cfg.initial_commit_selection.as_deref())
    {
        Some("oldest") => app::CommitSelectionStart::Oldest,
        _ => app::CommitSelectionStart::All,
    };
    let pr_comments_visibility = match config_outcome
        .config
        .as_ref()
        .and_then(|cfg| cfg.pr_comments_visibility.as_deref())
    {
        Some("all") => Some(tuicr::forge::remote_comments::PrCommentsVisibility::All),
        Some("hide") => Some(tuicr::forge::remote_comments::PrCommentsVisibility::Hide),
        _ => None,
    };
    // Built once here: the backend that loads a PR named on the command line
    // is created inside `App::new`, before the rest of the config is applied.
    let forge_backend_options = {
        let defaults = app::ForgeBackendOptions::default();
        let cfg = config_outcome.config.as_ref();
        app::ForgeBackendOptions {
            show_pr_checks: cfg
                .and_then(|cfg| cfg.show_pr_checks)
                .unwrap_or(defaults.show_pr_checks),
            show_pr_comments: cfg
                .and_then(|cfg| cfg.show_pr_comments)
                .unwrap_or(defaults.show_pr_comments),
            gitlab_diff_page_size: cfg
                .and_then(|cfg| cfg.forge.as_ref())
                .map_or(defaults.gitlab_diff_page_size, |forge| {
                    forge.gitlab_diff_page_size
                }),
        }
    };

    let mut app = match profile::time("startup.app_init", || {
        App::new_with_revision_drafts(
            theme,
            config_outcome
                .config
                .as_ref()
                .and_then(|cfg| cfg.comment_types.clone()),
            cli_args.output_to_stdout,
            AppStartupOptions {
                revisions: cli_args.revisions.as_deref(),
                working_tree: cli_args.working_tree,
                path_filter: cli_args.path_filter.as_deref(),
                file_path: if cli_args.revisions.is_none() {
                    cli_args.file_paths.first().map(String::as_str)
                } else {
                    None
                },
                all_files: cli_args.all_files,
                forge_backend_options,
                pr_comments_visibility,
                git_backend_preference,
                diff_whitespace_mode,
                include_untracked,
                staged_markers: config_outcome
                    .config
                    .as_ref()
                    .and_then(|cfg| cfg.staged_markers)
                    .unwrap_or(false),
                commit_selection,
                pr_target: cli_args.pr_target.as_deref(),
                pr_current_branch: cli_args.pr_current_branch,
                repo_url_override,
                stdin_diff: stdin_diff.as_deref(),
            },
            if cli_args.revisions.is_some() {
                &cli_args.file_paths
            } else {
                &[]
            },
        )
    }) {
        Ok(mut app) => {
            app.supports_keyboard_enhancement = keyboard_enhancement_supported;
            app.transparent_background = transparent;
            startup_warnings.extend(app.vcs.startup_warnings());
            if let Some(cfg) = config_outcome.config.as_ref() {
                if let Some(forge_cfg) = cfg.forge.clone() {
                    app.forge_config = forge_cfg;
                }
                if let Some(leader) = cfg.leader {
                    app.leader_key = leader;
                }
                let (keymap, keymap_warnings) =
                    tuicr::input::Keymap::build(app.leader_key, &cfg.keys);
                app.keymap = keymap;
                startup_warnings.extend(keymap_warnings);
                app.comment_vim_enabled = cfg.comment_vim.unwrap_or(false);
                app.q_quits = cfg.q_quits.unwrap_or(false);
                app.advance_on_reviewed = cfg.advance_on_reviewed.unwrap_or(false);
                app.complete_file_on_hunks = cfg.complete_file_on_hunks.unwrap_or(false);
                app.copy_on_quit = cfg
                    .copy_on_quit
                    .as_deref()
                    .and_then(app::CopyOnQuit::from_config)
                    .unwrap_or_default();
                app.editor_override = cfg.editor.clone();
                if let Some(w) = cfg.comment_tab_width {
                    app.comment_tab_width = w;
                }
                if let Some(username) = cfg
                    .username
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    app.username = username.to_string();
                }
            }
            app
        }
        Err(e) => {
            eprintln!("Error: {e}");
            // The "you need to be in a git repo" hint is only meaningful
            // when the failure was the absence of a repo. For other
            // startup errors — `tuicr pr <bad-url>`, forge auth issues,
            // missing PR, `--file <missing-path>` — the hint is wrong.
            if matches!(e, tuicr::error::TuicrError::NotARepository) {
                if cli_args.all_files {
                    eprintln!(
                        "\ntuicr --all-files requires a git repository with tracked files. Run `git init && git add -A` to bootstrap one."
                    );
                } else {
                    eprintln!(
                        "\nMake sure you're in a git, jujutsu, or mercurial repository with commits or staged/unstaged changes."
                    );
                }
            }
            std::process::exit(1);
        }
    };

    // Commit selector presentation/behavior prefs. `initial_commit_selection`
    // also fed `App::new` for the initial `-r`/PR range; keep it on the app so
    // re-selections during the session (target selector, PR reload) honor it.
    app.commit_order = commit_order;
    app.commit_selection_start = commit_selection;
    app.pending_start_line = cli_args.start_line;

    if let Err(e) = app.ensure_ephemeral_session_file() {
        startup_warnings.push(format!("Failed to initialize review session file: {e}"));
    }

    // Announce the slug for the active session so agents and wrapper scripts
    // can discover it without parsing the markdown export. This is emitted to
    // stderr before the alt-screen swap so the line stays on the user's
    // scrollback after tuicr exits.
    if let Some(slug) = app.session_slug() {
        eprintln!("tuicr-session: {slug}");
    }

    // When --stdout is used, render TUI to /dev/tty so stdout is free for export output
    let tty_output: Box<dyn Write> = if cli_args.output_to_stdout {
        Box::new(buffered_tty(File::options().write(true).open("/dev/tty")?))
    } else {
        Box::new(io::stdout())
    };
    let mouse_enabled = config_outcome
        .config
        .as_ref()
        .and_then(|cfg| cfg.mouse)
        .unwrap_or(true);
    let mut terminal = TerminalFeatures::new()
        .mouse_enabled(mouse_enabled)
        .keyboard_enhancements_supported(keyboard_enhancement_supported)
        .use_dev_tty(cli_args.output_to_stdout)
        .enter(tty_output)?;
    if let Some(resume) = &mut resume {
        // A rerun cannot get back a piped diff, nor the reader of `--stdout`.
        if cli_args.stdin || cli_args.output_to_stdout {
            resume.forget_command();
        }
        let _ = resume.report(terminal.backend_mut());
    }

    // Apply config-driven defaults
    if let Some(ref cfg) = config_outcome.config {
        app.forge_backend_options = forge_backend_options;
        app.initial_comments_visibility = pr_comments_visibility;
        app.set_compact_folders(cfg.compact_folders.unwrap_or(false));
        match cfg.file_list_position.as_deref() {
            Some("right") => app.file_list_position = app::FileListPosition::Right,
            Some("top") => app.file_list_position = app::FileListPosition::Top,
            _ => {}
        }
        if cfg.show_file_list == Some(false) {
            app.show_file_list = false;
            app.focused_panel = FocusedPanel::Diff;
        }
        if cfg.minimal_ui == Some(true) {
            app.minimal_ui = true;
        }
        // Keep the commit selector pane hidden for every multi-commit review,
        // including ones opened later from the selector or a PR. `(` / `)`
        // still cycle the selected commit while hidden; `<leader>s` /
        // `:set commits!` reveal it for the current review.
        if let Some(show) = cfg.show_commits {
            app.apply_show_commits_config(show);
        }
        // Start with files already marked reviewed hidden. `init_` rather than
        // `set_` so startup leaves no status message behind; `H` /
        // `:set reviewed!` toggle from here.
        if cfg.show_reviewed == Some(false) {
            app.init_show_reviewed(false);
        }
        // Pristine mode has no diff, so side-by-side would render two
        // identical panes. Honor the config for every other mode.
        if cfg.diff_view.as_deref() == Some("side-by-side") && !app.is_pristine_mode {
            app.diff_view_mode = app::DiffViewMode::SideBySide;
        }
        if let Some(wrap) = cfg.wrap {
            app.diff_state.wrap_lines = wrap;
        }
        if cfg.wrap_style.as_deref() == Some("gutter") {
            app.wrap_style = app::WrapStyle::Gutter;
        }
        app.relative_line_numbers = cfg.relative_line_numbers.unwrap_or(false);
        app.word_diff = cfg.word_diff.unwrap_or(true);
        // Open in single-file view when the user opts in. Pristine
        // `--all-files` already turned it on inside `App::new`, so we
        // only toggle if it's still off.
        if cfg.single_file_view == Some(true) && !app.is_single_file_view {
            app.toggle_single_file_view();
        }
        // Build ran before this flag existed on the app, so the opening
        // cursor is still the overview landing. Queue the move onto the
        // first file; it lands after the first render measures the viewport.
        if app.minimal_ui {
            app.apply_minimal_ui_start();
        }
        app.export = cfg.resolved_export();
        startup_warnings.extend(app.apply_clipboard_config(cfg.clipboard.as_deref()));
        app.clipboard_command = cfg.clipboard_command.clone();
        app.apply_generated_config(&cfg.generated.clone().unwrap_or_default());
        if cfg.cursor_line == Some(false) {
            app.cursor_line_highlight = false;
        }
        let foldopen = cfg
            .foldopen
            .as_ref()
            .is_some_and(|values| values.iter().any(|value| value == "search"));
        app.set_search_foldopen(foldopen);
        if cfg.search_highlight == Some(false) {
            app.search_highlight_enabled = false;
        }
        if let Some(scroll_offset) = cfg.scroll_offset {
            app.scroll_offset = scroll_offset;
        }
        match cfg.hunk_jump_align.as_deref() {
            Some("top") => app.hunk_jump_align = app::HunkJumpAlign::Top,
            Some("center") => app.hunk_jump_align = app::HunkJumpAlign::Center,
            _ => {}
        }
        if let Some(lines) = cfg.mouse_scroll_lines {
            app.mouse_scroll_lines = lines;
        }
        if let Some(interval_ms) = cfg.review_watch_interval_ms {
            app.set_review_watch_interval_ms(interval_ms as u64);
        }
        if let Some(interval_ms) = cfg.diff_watch_interval_ms {
            app.set_diff_watch_interval_ms(interval_ms as u64);
        }
    }

    // On narrow terminals, start with only the diff panel visible unless the
    // file list is stacked on top (which does not consume diff columns).
    if app.file_list_position != app::FileListPosition::Top
        && let Ok((width, _)) = crossterm::terminal::size()
        && width < MIN_WIDTH_FOR_FILE_LIST
    {
        app.show_file_list = false;
        app.focused_panel = FocusedPanel::Diff;
    }

    if let Some(message) = preferred_startup_warning(&startup_warnings) {
        app.set_warning(message);
    }

    // Only re-render when state actually changed; the diff renderer rebuilds
    // every line on each draw, so idle redraws are expensive on large diffs.
    let mut needs_redraw = true;

    // Main loop
    loop {
        // Check for update result (non-blocking)
        if let Some(ref rx) = update_rx
            && let Ok(
                update::UpdateCheckResult::UpdateAvailable(info)
                | update::UpdateCheckResult::AheadOfRelease(info),
            ) = rx.try_recv()
        {
            app.update_info = Some(info);
            needs_redraw = true;
        }

        // Auto-clear expired pending Ctrl+C state and message
        needs_redraw |= handler::clear_expired_ctrl_c(&mut app);

        needs_redraw |= app.clear_expired_message();

        // Snapshot before polling so the tick that drains a channel (clearing
        // its rx) still triggers a redraw with the applied result. While work
        // is pending we redraw every tick anyway so spinners animate.
        let pr_pending = app.has_pending_pr_work();
        app.poll_pr_load_events();
        app.poll_pr_open_events();
        app.poll_pr_reload_events();
        app.poll_pr_range_reload_events();
        needs_redraw |= app.poll_pr_line_counts();
        app.poll_pr_threads_events();
        app.poll_pr_submit_events();
        app.poll_pr_draft_delete_events();
        app.poll_pr_draft_state_events();
        needs_redraw |= app.poll_editor_launches();
        needs_redraw |= app.poll_persisted_session_changes();
        needs_redraw |= app.poll_active_session_heartbeat();
        needs_redraw |= app.poll_diff_watch_changes();
        needs_redraw |= app.poll_clipboard_copies(terminal.backend_mut());
        needs_redraw |= pr_pending;

        if needs_redraw {
            // Bracket the frame in a synchronized-output pair (CSI ?2026h/l)
            // so terminals (and zellij) buffer the whole repaint and present
            // it atomically. Without this, scrolling over a slow link visibly
            // tears as escape sequences arrive in chunks. Terminals that do
            // not support DEC 2026 ignore it.
            queue!(terminal.backend_mut(), BeginSynchronizedUpdate)?;
            // `Ctrl-l` or a resize asked for every cell to be rewritten. The
            // clear lands inside the synchronized update, so it never flashes.
            if app.take_full_redraw() {
                terminal.repaint_from_scratch()?;
            }
            terminal.draw(|frame| {
                ui::render(frame, &mut app);
            })?;
            // Minimal mode's first-file landing and `--line` both need the
            // viewport measured by the render above. When either moves the
            // cursor, repaint inside the same synchronized update so the
            // unpositioned frame is never presented. `--line` runs second so
            // an explicit target wins.
            let landed = app.apply_pending_minimal_ui_start();
            if app.apply_pending_start_line() || landed {
                terminal.draw(|frame| {
                    ui::render(frame, &mut app);
                })?;
            }
            execute!(terminal.backend_mut(), EndSynchronizedUpdate)?;
            needs_redraw = false;
        }

        // Handle events. Every already-queued event is consumed before the next
        // repaint: a trackpad gesture or held key delivers events faster than a
        // terminal presents frames, and the intermediate frames are never seen.
        // `drained` caps a burst so continuous input still repaints.
        let mut drained = 0;
        while !app.should_quit
            && let Some(timeout) = event_drain_timeout(drained)
            && event::poll(timeout)?
        {
            drained += 1;
            let event = event::read()?;
            // Set before dispatching so every such event schedules a redraw,
            // including a key that `handle_key` returns early on.
            needs_redraw |= event_needs_redraw(&event);
            if let Event::Key(key) = &event
                && key.kind == KeyEventKind::Release
            {
                handler::handle_key_release(&mut app, *key);
            }
            match event {
                Event::Key(key)
                    if matches!(key.kind, KeyEventKind::Press | KeyEventKind::Repeat) =>
                {
                    if handler::handle_key(&mut app, key) {
                        // The frame is drawn before the next queued key is read.
                        break;
                    }
                    if let Some(target) = app.take_pending_editor_target() {
                        match run_editor_from_tui(
                            &mut terminal,
                            &target,
                            app.editor_override.as_deref(),
                            app.output_to_stdout,
                        ) {
                            // The editor is still open, so there is nothing to
                            // pick up yet; the user reloads once they are done.
                            Ok(Ok(EditorOutcome::Detached(launch))) => {
                                app.track_editor_launch(launch);
                                let hint = if app.diff_source.includes_worktree_changes() {
                                    " (:e to reload)"
                                } else {
                                    ""
                                };
                                app.set_message(format!("Opened {}{hint}", target.label));
                            }
                            Ok(Ok(EditorOutcome::Finished)) => {
                                app.reload_after_editor(&target.label);
                            }
                            Ok(Err(err)) => app.set_error(err.to_string()),
                            Err(err) => app.set_error(format!("Failed to restore terminal: {err}")),
                        }
                    }
                }
                Event::Mouse(mouse_event) => handle_mouse_event(&mut app, mouse_event),
                // ratatui clears on its own only when the size changed. A
                // font change, or a resize that lands back on the same size,
                // can leave stale cells it would never rewrite.
                Event::Resize(..) => app.request_full_redraw(),
                Event::Paste(text) => {
                    handle_paste(&mut app, text);
                }
                _ => {}
            }
        }

        if app.should_quit {
            if let Some(resume) = &resume {
                let _ = resume.clear(terminal.backend_mut());
            }
            break;
        }
    }

    // While the TUI still owns the terminal: a copy still running must land,
    // and may write OSC 52 or add an exit warning.
    app.flush_clipboard_copies(terminal.backend_mut());
    terminal.restore()?;

    if let Err(e) = app.cleanup_empty_ephemeral_sessions() {
        eprintln!("Warning: failed to clean up empty review session: {e}");
    }
    if let Err(e) = app.clear_active_session_marker() {
        eprintln!("Warning: failed to clear active review session marker: {e}");
    }
    if let Some(warning) = &app.pending_exit_warning {
        eprintln!("Warning: {warning}");
    }

    // Always report how the review ended, even with zero comments, so a
    // human or agent watching the pane can tell "reviewed everything, had
    // nothing to flag" apart from "quit without looking".
    let reviewed = app.session.reviewed_count();
    let total = app.session.files.len();
    let comments = app.session.comment_count();
    let comment_word = if comments == 1 { "comment" } else { "comments" };
    eprintln!("tuicr-summary: reviewed {reviewed}/{total} files, {comments} {comment_word} added");

    // Print pending stdout output if --stdout was used
    if let Some(output) = app.pending_stdout_output {
        print!("{output}");
    }

    Ok(())
}

/// Whether an event can change what is on screen. A pointer moving with no
/// button held changes nothing; tuicr does not ask for those reports, but a
/// terminal or the Windows console may send them anyway.
fn event_needs_redraw(event: &Event) -> bool {
    !matches!(event, Event::Mouse(mouse) if mouse.kind == MouseEventKind::Moved)
}

/// How the editor handoff ended, so the caller knows whether the file could
/// already have been edited.
enum EditorOutcome {
    /// A terminal editor ran to completion.
    Finished,
    /// A windowed editor was launched and is still open.
    Detached(EditorLaunch),
}

fn run_editor_from_tui<W: Write>(
    terminal: &mut TerminalSession<W>,
    target: &EditorTarget,
    editor_override: Option<&str>,
    output_to_stdout: bool,
) -> anyhow::Result<Result<EditorOutcome, EditorError>> {
    let command = EditorCommand::from_env(editor_override, target);
    // Windowed editors never draw on our terminal, so suspending would only
    // blank the TUI for as long as the editor takes to come up.
    if command.surface() == EditorSurface::Gui {
        return Ok(tuicr::editor::launch_editor(&command).map(EditorOutcome::Detached));
    }
    let suspension = terminal.suspend()?;
    // When tuicr was launched with `--stdout`, its own stdout is a file or
    // pipe. A terminal editor spawned via `.status()` would inherit that
    // non-TTY stdout and refuse to render (e.g. `vim: Output is not to a
    // terminal`). Re-attach the editor's stdio to `/dev/tty` — the same
    // device tuicr already renders the TUI on in this mode.
    let editor_result = if output_to_stdout {
        tuicr::editor::run_editor_on_tty(&command)
    } else {
        tuicr::editor::run_editor(&command)
    };
    suspension.resume()?;
    Ok(editor_result.map(|()| EditorOutcome::Finished))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_panic_restore_only_runs_on_the_owner_thread() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let restores = AtomicUsize::new(0);
        let restore = on_current_thread(|| {
            restores.fetch_add(1, Ordering::Relaxed);
        });
        std::thread::scope(|scope| scope.spawn(&restore).join().unwrap());
        assert_eq!(restores.load(Ordering::Relaxed), 0);
        restore();
        assert_eq!(restores.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn only_bare_mouse_motion_skips_the_redraw() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent};

        let mouse = |kind| {
            Event::Mouse(MouseEvent {
                kind,
                column: 1,
                row: 1,
                modifiers: KeyModifiers::NONE,
            })
        };
        assert!(!event_needs_redraw(&mouse(MouseEventKind::Moved)));
        for event in [
            mouse(MouseEventKind::Down(MouseButton::Left)),
            mouse(MouseEventKind::Drag(MouseButton::Left)),
            mouse(MouseEventKind::Up(MouseButton::Left)),
            mouse(MouseEventKind::ScrollUp),
            mouse(MouseEventKind::ScrollDown),
            mouse(MouseEventKind::ScrollLeft),
            mouse(MouseEventKind::ScrollRight),
            Event::Key(KeyEvent::from(KeyCode::Char('j'))),
            Event::Paste(String::new()),
            Event::Resize(80, 24),
        ] {
            assert!(event_needs_redraw(&event), "{event:?}");
        }
    }

    #[test]
    fn startup_warning_prefers_syntax_theme_fallback() {
        let warnings = vec![
            "Warning: Unknown local theme key 'extra'".to_string(),
            "Warning: Failed to load syntax theme; using bundled syntax theme".to_string(),
        ];

        assert_eq!(
            preferred_startup_warning(&warnings),
            Some(warnings[1].as_str())
        );
    }

    #[test]
    fn drain_blocks_once_then_takes_only_queued_events() {
        assert_eq!(
            event_drain_timeout(0),
            Some(Duration::from_millis(50)),
            "the first poll must block, or an idle TUI spins"
        );
        assert_eq!(event_drain_timeout(1), Some(Duration::ZERO));
        assert_eq!(
            event_drain_timeout(EVENT_DRAIN_LIMIT - 1),
            Some(Duration::ZERO)
        );
        assert_eq!(
            event_drain_timeout(EVENT_DRAIN_LIMIT),
            None,
            "a capped burst must repaint instead of draining forever"
        );
    }

    /// A tty stand-in that keeps each write it receives, one entry per write(2).
    #[derive(Clone, Default)]
    struct RecordingTty(std::rc::Rc<std::cell::RefCell<Vec<Vec<u8>>>>);

    impl Write for RecordingTty {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.0.borrow_mut().push(buf.to_vec());
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn stdout_mode_frame_reaches_the_tty_whole() {
        use ratatui::layout::Rect;
        use ratatui::{Terminal, TerminalOptions, Viewport, backend::CrosstermBackend};

        let tty = RecordingTty::default();
        let mut terminal = Terminal::with_options(
            CrosstermBackend::new(buffered_tty(tty.clone())),
            TerminalOptions {
                viewport: Viewport::Fixed(Rect::new(0, 0, 160, 45)),
            },
        )
        .unwrap();
        let rows = vec![ratatui::text::Line::from("x".repeat(160)); 45];

        // The main loop's frame: every cell changes, as when a scroll moves the diff.
        queue!(terminal.backend_mut(), BeginSynchronizedUpdate).unwrap();
        terminal
            .draw(|frame| {
                frame.render_widget(ratatui::widgets::Paragraph::new(rows), frame.area());
            })
            .unwrap();
        execute!(terminal.backend_mut(), EndSynchronizedUpdate).unwrap();

        let writes = tty.0.borrow();
        let frame = &writes[0];
        assert!(
            frame.starts_with(b"\x1b[?2026h")
                && frame.iter().filter(|b| **b == b'x').count() == 160 * 45,
            "the first write must carry the whole repaint ({} writes in total)",
            writes.len()
        );
        assert_eq!(
            writes.last().map(Vec::as_slice),
            Some(b"\x1b[?2026l".as_slice()),
            "the frame must end with the synchronized-update close"
        );
    }

    #[test]
    fn keyboard_enhancement_probe_requires_interactive_stdin() {
        assert!(should_probe_keyboard_enhancement(false, true));
        assert!(!should_probe_keyboard_enhancement(false, false));
        assert!(!should_probe_keyboard_enhancement(true, true));
    }
}
