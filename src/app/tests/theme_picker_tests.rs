use crate::app::tests::render_perf_tests::file;
use crate::app::*;
use crate::handler::handle_theme_picker_action;
use crate::input::Action;
use crate::model::{DiffFile, DiffHunk, DiffLine, FileStatus, LineOrigin};
use crate::vcs::traits::{VcsBackend, VcsInfo, VcsType};
use ratatui::buffer::Buffer;
use ratatui::style::{Color, Style};
use ratatui::{Terminal, backend::TestBackend};
use std::path::PathBuf;

struct StubVcs(VcsInfo);
impl VcsBackend for StubVcs {
    fn info(&self) -> &VcsInfo {
        &self.0
    }
    fn get_working_tree_diff(
        &self,
        _hl: &crate::syntax::SyntaxHighlighter,
    ) -> crate::error::Result<Vec<DiffFile>> {
        Ok(Vec::new())
    }
    fn fetch_context_lines(
        &self,
        _path: &std::path::Path,
        _status: FileStatus,
        _ref_commit: Option<&str>,
        _start: u32,
        _end: u32,
    ) -> crate::error::Result<Vec<DiffLine>> {
        Ok(Vec::new())
    }
    fn file_line_count(
        &self,
        _path: &std::path::Path,
        _status: FileStatus,
        _ref_commit: Option<&str>,
    ) -> crate::error::Result<u32> {
        Ok(0)
    }
}

fn app() -> App {
    app_with_files(Vec::new())
}

/// A diff file with one addition-line hunk whose `highlighted_spans` carry an
/// artificial marker background, standing in for "highlighted under whatever
/// theme was active at load time." Real syntax highlighters never produce
/// this exact color, so tests can tell a stale cached span apart from a
/// freshly rehighlighted one without depending on real syntect output.
fn diff_file_with_marker_bg(path: &str, marker_bg: Color) -> DiffFile {
    let hunk = DiffHunk {
        header: "@@ -0,0 +1,1 @@".to_string(),
        lines: vec![DiffLine {
            origin: LineOrigin::Addition,
            content: "let x = 1;".to_string(),
            old_lineno: None,
            new_lineno: Some(1),
            raw_content: None,
            highlighted_spans: Some(vec![(
                Style::default().bg(marker_bg),
                "let x = 1;".to_string(),
            )]),
            stage: None,
        }],
        old_start: 1,
        old_count: 0,
        new_start: 1,
        new_count: 1,
    };
    let content_hash = DiffFile::compute_content_hash(std::slice::from_ref(&hunk));
    DiffFile {
        old_path: None,
        new_path: Some(PathBuf::from(path)),
        status: FileStatus::Modified,
        hunks: vec![hunk],
        is_binary: false,
        is_too_large: false,
        is_commit_message: false,
        content_hash,
    }
}

/// The marker background stashed by `diff_file_with_marker_bg`, read back
/// from a file's first hunk/line, if still present.
fn addition_bg(file: &DiffFile) -> Option<Color> {
    file.hunks[0].lines[0]
        .highlighted_spans
        .as_ref()
        .and_then(|spans| spans.first())
        .and_then(|(style, _)| style.bg)
}

fn app_with_files(diff_files: Vec<DiffFile>) -> App {
    let vcs_info = VcsInfo {
        root_path: PathBuf::from("/tmp"),
        head_commit: "head".into(),
        branch_name: Some("main".into()),
        vcs_type: VcsType::Git,
    };
    let session = ReviewSession::new(
        vcs_info.root_path.clone(),
        vcs_info.head_commit.clone(),
        vcs_info.branch_name.clone(),
        SessionDiffSource::WorkingTree,
    );
    App::build(
        Box::new(StubVcs(vcs_info.clone())),
        vcs_info,
        crate::theme::Theme::dark(),
        None,
        false,
        diff_files,
        session,
        DiffSource::WorkingTree,
        InputMode::Normal,
        Vec::new(),
        None,
        None,
    )
    .expect("build app")
}

#[test]
fn entering_picker_populates_all_built_in_candidates_and_snapshots_original() {
    let mut app = app();
    app.theme = crate::theme::Theme::dark();

    app.enter_theme_picker_mode();

    assert_eq!(app.input_mode, InputMode::ThemePicker);
    assert!(app.theme_picker.candidates.contains(&"dark".to_string()));
    assert!(
        app.theme_picker
            .candidates
            .contains(&"catppuccin-mocha".to_string())
    );
    assert!(app.theme_picker.candidates.len() >= 24);
    assert!(app.theme_picker.original.is_some());
}

#[test]
fn navigation_previews_theme_live() {
    let mut app = app();
    app.enter_theme_picker_mode();
    let dark_panel_bg = app.theme.panel_bg;

    handle_theme_picker_action(&mut app, Action::CursorDown(1));

    // Selecting the next candidate ("light", index 1) must repaint app.theme.
    assert_eq!(app.theme_picker.selected(), 1);
    assert_eq!(app.theme_picker.selected_name(), Some("light"));
    assert_ne!(app.theme.panel_bg, dark_panel_bg);
}

/// The environment is read on every lookup, so the check runs in a child
/// process: unsetting `HOME` here would affect the other tests.
#[cfg(unix)]
#[test]
fn bundled_themes_apply_without_a_config_directory() {
    const CHILD_ENV: &str = "TUICR_TEST_THEME_WITHOUT_HOME";
    if std::env::var_os(CHILD_ENV).is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "app::tests::theme_picker_tests::bundled_themes_apply_without_a_config_directory",
            ])
            .env(CHILD_ENV, "1")
            .env_remove("HOME")
            .env_remove("XDG_CONFIG_HOME")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(output.status.success(), "{stdout}");
        assert!(stdout.contains("1 passed"), "{stdout}");
        return;
    }

    assert!(crate::config::themes_dir().is_err());
    let mut app = app();
    app.theme = crate::theme::Theme::dark();
    let dark = app.theme.fg_primary;
    app.preview_theme("light");
    assert_ne!(app.theme.fg_primary, dark, "{:?}", app.message);
    assert!(app.apply_theme("dark"), "{:?}", app.message);
    assert_eq!(app.theme.fg_primary, dark);

    assert!(!app.apply_theme("my-local-theme"));
    let message = app.message.expect("an error for a local theme").content;
    assert!(message.contains("theme directory"), "{message}");
}

#[test]
fn session_theme_announcement_does_not_overwrite_a_syntax_theme_fallback_warning() {
    let mut app = app();
    let warning = "Failed to load syntax theme; using bundled syntax theme";
    app.set_warning(warning);

    app.announce_session_theme("local-teal");

    let message = app.message.expect("syntax theme fallback warning");
    assert_eq!(message.message_type, MessageType::Warning);
    assert_eq!(message.content, warning);
}

#[test]
fn confirming_an_unresolvable_row_keeps_the_original_theme_and_does_not_announce() {
    let mut app = app();
    app.theme = crate::theme::Theme::light();
    app.enter_theme_picker_mode();
    app.theme_picker.candidates = vec!["no-such-theme-xyz".to_string()];
    app.theme_picker.select(0);

    app.confirm_theme_picker();

    assert_eq!(app.theme.panel_bg, crate::theme::Theme::light().panel_bg);
    let message = app.message.expect("error message");
    assert_eq!(message.message_type, MessageType::Error);
    assert!(!message.content.starts_with("Theme:"));
}

#[test]
fn cancelling_picker_restores_the_message_that_was_visible_before_preview() {
    let mut app = app();
    app.set_message("Message before opening picker");
    let original_message = app.message.clone();
    app.enter_theme_picker_mode();
    app.show_theme_preview_warnings(&[
        "Failed to load syntax theme; using bundled syntax theme".to_string()
    ]);

    app.cancel_theme_picker();

    assert_eq!(app.message, original_message);
}

#[test]
fn cancelling_picker_clears_a_fallback_warning_when_no_message_was_present() {
    let mut app = app();
    assert!(app.message.is_none());
    app.enter_theme_picker_mode();
    app.show_theme_preview_warnings(&[
        "Failed to load syntax theme; using bundled syntax theme".to_string()
    ]);

    app.cancel_theme_picker();

    assert!(app.message.is_none());
}

#[test]
fn session_theme_announcement_replaces_unrelated_warning() {
    let mut app = app();
    app.set_warning("An unrelated warning");

    app.announce_session_theme("light");

    let message = app.message.expect("session theme announcement");
    assert_eq!(message.message_type, MessageType::Info);
    assert!(message.content.starts_with("Theme: light"));
}

#[test]
fn picker_preview_prefers_syntax_theme_warnings_over_other_theme_warnings() {
    let mut app = app();
    let warnings = vec![
        "Warning: Unknown local theme key 'extra'".to_string(),
        "Warning: Invalid syntax_theme; using bundled syntax theme".to_string(),
    ];

    app.show_theme_preview_warnings(&warnings);

    let message = app.message.expect("syntax theme fallback warning");
    assert_eq!(message.message_type, MessageType::Warning);
    assert_eq!(message.content, warnings[1]);
}

#[test]
fn warning_free_picker_preview_clears_stale_syntax_fallback_warning() {
    let mut app = app();
    app.set_warning("Invalid syntax_theme; using bundled syntax theme");

    app.show_theme_preview_warnings(&[]);
    app.announce_session_theme("light");

    let message = app.message.expect("session theme announcement");
    assert_eq!(message.message_type, MessageType::Info);
    assert!(message.content.starts_with("Theme: light"));
}

#[test]
fn cursor_up_at_top_clamps_instead_of_wrapping() {
    let mut app = app();
    app.enter_theme_picker_mode();

    handle_theme_picker_action(&mut app, Action::CursorUp(1));

    assert_eq!(app.theme_picker.selected(), 0);
}

#[test]
fn esc_on_picker_reverts_preview_and_closes() {
    let mut app = app();
    app.enter_theme_picker_mode();
    let original_panel_bg = app.theme.panel_bg;
    handle_theme_picker_action(&mut app, Action::CursorDown(1));
    assert_ne!(app.theme.panel_bg, original_panel_bg);

    handle_theme_picker_action(&mut app, Action::ExitMode);

    assert_eq!(app.input_mode, InputMode::Normal);
    assert_eq!(app.theme.panel_bg, original_panel_bg);
    assert!(app.theme_picker.candidates.is_empty());
}

#[test]
fn slash_opens_filter_draft_and_typing_does_not_move_selection_until_committed() {
    let mut app = app();
    app.enter_theme_picker_mode();

    handle_theme_picker_action(&mut app, Action::EnterSearchMode);
    assert!(app.theme_picker_filtering());

    for ch in "gruvbox".chars() {
        handle_theme_picker_action(&mut app, Action::InsertChar(ch));
    }
    assert_eq!(app.theme_picker.draft.as_deref(), Some("gruvbox"));
    // Still filtering: the applied filter and selection haven't changed yet.
    assert_eq!(app.theme_picker.filter, None);
}

#[test]
fn committing_filter_narrows_candidates_and_previews_first_match() {
    let mut app = app();
    app.enter_theme_picker_mode();
    handle_theme_picker_action(&mut app, Action::EnterSearchMode);
    for ch in "gruvbox".chars() {
        handle_theme_picker_action(&mut app, Action::InsertChar(ch));
    }

    handle_theme_picker_action(&mut app, Action::SubmitInput);

    assert!(!app.theme_picker_filtering());
    assert_eq!(app.theme_picker.filter.as_deref(), Some("gruvbox"));
    let filtered = app.theme_picker.filtered_indices();
    assert!(
        filtered
            .iter()
            .all(|&idx| app.theme_picker.candidates[idx].contains("gruvbox"))
    );
    assert_eq!(app.theme_picker.selected(), 0);
    assert_eq!(app.theme_picker.selected_name(), Some("gruvbox-dark"));
}

#[test]
fn esc_while_filtering_discards_draft_without_changing_applied_filter() {
    let mut app = app();
    app.enter_theme_picker_mode();
    // Apply a filter first via the normal commit path.
    handle_theme_picker_action(&mut app, Action::EnterSearchMode);
    for ch in "nord".chars() {
        handle_theme_picker_action(&mut app, Action::InsertChar(ch));
    }
    handle_theme_picker_action(&mut app, Action::SubmitInput);
    assert_eq!(app.theme_picker.filter.as_deref(), Some("nord"));

    // Reopen the draft and abandon a different edit.
    handle_theme_picker_action(&mut app, Action::EnterSearchMode);
    handle_theme_picker_action(&mut app, Action::InsertChar('x'));
    handle_theme_picker_action(&mut app, Action::ExitMode);

    assert!(!app.theme_picker_filtering());
    assert_eq!(app.theme_picker.filter.as_deref(), Some("nord"));
    // The picker itself must still be open (Esc only closed the draft).
    assert_eq!(app.input_mode, InputMode::ThemePicker);
}

#[test]
fn empty_filter_commit_clears_the_filter() {
    let mut app = app();
    app.enter_theme_picker_mode();
    handle_theme_picker_action(&mut app, Action::EnterSearchMode);
    for ch in "nord".chars() {
        handle_theme_picker_action(&mut app, Action::InsertChar(ch));
    }
    handle_theme_picker_action(&mut app, Action::SubmitInput);
    assert!(app.theme_picker.filter.is_some());

    handle_theme_picker_action(&mut app, Action::EnterSearchMode);
    handle_theme_picker_action(&mut app, Action::ClearLine);
    handle_theme_picker_action(&mut app, Action::SubmitInput);

    assert_eq!(app.theme_picker.filter, None);
    assert_eq!(
        app.theme_picker.filtered_indices().len(),
        app.theme_picker.candidates.len()
    );
}

#[test]
fn list_scrolls_to_keep_selection_visible_in_a_short_viewport() {
    use ratatui::{Terminal, backend::TestBackend};

    let mut app = app();
    app.enter_theme_picker_mode();
    assert!(app.theme_picker.candidates.len() > 10);

    let mut terminal = Terminal::new(TestBackend::new(60, 12)).expect("terminal");
    terminal
        .draw(|frame| crate::ui::theme_picker::render_theme_picker(frame, &mut app))
        .expect("draw theme picker");
    assert_eq!(app.theme_picker.list_state.offset(), 0);

    // Move well past the first render's visible window.
    for _ in 0..15 {
        handle_theme_picker_action(&mut app, Action::CursorDown(1));
    }
    terminal
        .draw(|frame| crate::ui::theme_picker::render_theme_picker(frame, &mut app))
        .expect("draw theme picker");

    // The list must have scrolled so the far-down selection stayed visible.
    assert!(app.theme_picker.list_state.offset() > 0);
}

const MARKER_BG: Color = Color::Rgb(1, 2, 3);

fn render(app: &mut App) -> Buffer {
    let mut terminal = Terminal::new(TestBackend::new(120, 24)).expect("terminal");
    terminal
        .draw(|frame| crate::ui::render(frame, app))
        .expect("draw");
    terminal.backend().buffer().clone()
}

#[test]
fn runtime_theme_matches_eager_rendering_when_jumping_between_files() {
    let files: Vec<_> = (0..8).map(|n| file(&format!("f{n}.rs"), 40)).collect();
    for mode in [DiffViewMode::Unified, DiffViewMode::SideBySide] {
        let mut app = app_with_files(files.clone());
        let mut eager = app_with_files(files.clone());
        app.diff_view_mode = mode;
        eager.diff_view_mode = mode;
        app.rebuild_annotations();
        eager.rebuild_annotations();
        render(&mut app); // Populate the viewport's visited-hunk and word-diff caches.

        assert!(app.apply_theme("light"));
        assert!(
            app.diff_files[7].hunks[0].lines[0]
                .highlighted_spans
                .is_none(),
            "the theme change eagerly recolored a distant file"
        );
        eager.theme = Theme::light();
        eager.message = app.message.clone();
        for file in &mut eager.diff_files {
            eager
                .theme
                .syntax_highlighter()
                .rehighlight_file_in_place(file);
        }

        for idx in [0, 7] {
            app.jump_to_file(idx);
            eager.jump_to_file(idx);
            assert_eq!(render(&mut app), render(&mut eager), "{mode:?}, file {idx}");
        }
    }
}

#[test]
fn runtime_theme_updates_expanded_context_and_word_emphasis() {
    let mut file = diff_file_with_marker_bg("a.rs", MARKER_BG);
    let hunk = &mut file.hunks[0];
    hunk.header = "@@ -2,1 +2,1 @@".into();
    hunk.old_start = 2;
    hunk.old_count = 1;
    hunk.new_start = 2;
    hunk.lines[0].new_lineno = Some(2);
    hunk.lines.insert(
        0,
        DiffLine {
            origin: LineOrigin::Deletion,
            content: "let x = 7;".into(),
            old_lineno: Some(2),
            new_lineno: None,
            raw_content: None,
            highlighted_spans: None,
            stage: None,
        },
    );
    file.content_hash = DiffFile::compute_content_hash(&file.hunks);

    for mode in [DiffViewMode::Unified, DiffViewMode::SideBySide] {
        let mut app = app_with_files(vec![file.clone()]);
        app.diff_view_mode = mode;
        app.expanded_bottom.insert(
            GapId {
                file_idx: 0,
                hunk_idx: 0,
            },
            vec![DiffLine {
                origin: LineOrigin::Context,
                content: "// § Expanded context".into(),
                old_lineno: Some(1),
                new_lineno: Some(1),
                raw_content: None,
                highlighted_spans: None,
                stage: None,
            }],
        );
        app.rebuild_annotations();
        render(&mut app);

        assert!(app.apply_theme("light"));
        let buffer = render(&mut app);
        let context = buffer
            .content
            .iter()
            .find(|cell| cell.symbol() == "§")
            .unwrap();
        assert_eq!(context.fg, app.theme.expanded_context_fg, "{mode:?}");
        let changed_word = buffer
            .content
            .iter()
            .find(|cell| cell.symbol() == "7")
            .unwrap();
        let emphasis =
            crate::ui::styles::word_emphasis_style(&app.theme, LineOrigin::Deletion, true);
        assert_eq!(Some(changed_word.bg), emphasis.bg, "{mode:?}");
    }
}

#[test]
fn picker_preview_and_escape_recolor_syntax() {
    let mut app = app_with_files(vec![diff_file_with_marker_bg("a.rs", MARKER_BG)]);
    let highlighter = app.theme.syntax_highlighter();
    highlighter.rehighlight_file_in_place(&mut app.diff_files[0]);
    let original = render(&mut app);
    let original_add_bg = app.theme.syntax_add_bg;
    app.enter_theme_picker_mode();

    handle_theme_picker_action(&mut app, Action::CursorDown(1));
    assert_ne!(app.theme.syntax_add_bg, original_add_bg);
    assert_eq!(
        addition_bg(&app.diff_files[0]),
        None,
        "preview recolored eagerly"
    );
    render(&mut app);
    assert_eq!(
        addition_bg(&app.diff_files[0]),
        Some(app.theme.syntax_add_bg)
    );

    handle_theme_picker_action(&mut app, Action::ExitMode);
    assert_eq!(render(&mut app), original);
    assert_eq!(addition_bg(&app.diff_files[0]), Some(original_add_bg));
}

#[test]
fn runtime_theme_keeps_container_syntax_spans() {
    let mut app = app_with_files(vec![diff_file_with_marker_bg("index.php", MARKER_BG)]);

    assert!(app.apply_theme("light"));
    render(&mut app);

    assert_eq!(
        addition_bg(&app.diff_files[0]),
        Some(MARKER_BG),
        "theme changes must preserve the container's full-file syntax spans"
    );
}

#[test]
fn runtime_theme_invalidates_cached_commit_and_range_diffs() {
    let mut app = app();
    app.commit_diff_cache
        .insert((0, 0), vec![diff_file_with_marker_bg("a.rs", MARKER_BG)]);
    app.range_diff_files = Some(vec![diff_file_with_marker_bg("b.rs", MARKER_BG)]);

    assert!(app.apply_theme("light"));

    for files in [
        &app.commit_diff_cache[&(0, 0)],
        app.range_diff_files.as_ref().unwrap(),
    ] {
        assert!(files[0].hunks[0].lines[0].highlighted_spans.is_none());
    }
}

#[test]
fn watched_diff_uses_the_theme_selected_while_the_fetch_was_running() {
    let mut app = app_with_files(vec![diff_file_with_marker_bg("a.rs", MARKER_BG)]);
    let request = DiffWatchReloadRequest {
        diff_source: DiffSource::WorkingTree,
        commit_selection_range: None,
    };
    let (tx, rx) = std::sync::mpsc::channel();
    app.diff_watch_reload = Some(DiffWatchReload {
        request: request.clone(),
        rx,
    });
    let fetched = diff_file_with_marker_bg("b.rs", MARKER_BG);

    assert!(app.apply_theme("light"));
    tx.send(DiffWatchReloadEvent::Done {
        request,
        result: Ok(Some(vec![fetched])),
        commits: None,
        change_status: None,
        working_tree_rows: Vec::new(),
    })
    .expect("send watch result");

    assert!(app.poll_diff_watch_changes());
    render(&mut app);
    assert_eq!(
        addition_bg(&app.diff_files[0]),
        Some(app.theme.syntax_add_bg)
    );
}

#[test]
fn selection_marker_follows_the_theme_and_cancel_restores_it() {
    let mut app = app();
    let marker = Color::Rgb(36, 45, 56);
    app.theme.selection_marker = Some(marker);
    app.enter_theme_picker_mode();
    app.move_theme_picker_selection(1); // light has no marker override
    assert_eq!(app.theme.selection_marker, None);
    app.cancel_theme_picker();
    assert_eq!(app.theme.selection_marker, Some(marker));

    app.enter_theme_picker_mode();
    app.move_theme_picker_selection(1);
    app.confirm_theme_picker();
    assert_eq!(app.theme.selection_marker, None);
    app.theme.selection_marker = Some(marker);
    app.apply_theme("github-dark");
    assert_eq!(app.theme.selection_marker, None);
}

#[test]
fn should_paste_into_the_filter_draft_as_one_line() {
    let mut app = app();
    app.enter_theme_picker_mode();
    handle_theme_picker_action(&mut app, Action::EnterSearchMode);

    crate::handler::handle_paste(&mut app, "da\nrk".into());

    assert_eq!(app.theme_picker.draft.as_deref(), Some("dark"));
}

#[test]
fn should_drop_carriage_returns_when_pasting_into_the_filter_draft() {
    let mut app = app();
    app.enter_theme_picker_mode();
    handle_theme_picker_action(&mut app, Action::EnterSearchMode);

    crate::handler::handle_paste(&mut app, "da\r\nr\rk".into());

    assert_eq!(app.theme_picker.draft.as_deref(), Some("dark"));
}

#[test]
fn confirming_without_navigating_applies_the_selected_theme() {
    let mut app = app();
    app.theme = crate::theme::Theme::light();
    app.enter_theme_picker_mode();
    assert_eq!(app.theme_picker.selected_name(), Some("dark"));

    handle_theme_picker_action(&mut app, Action::Select);

    assert_eq!(app.theme.panel_bg, crate::theme::Theme::dark().panel_bg);
}

#[test]
fn runtime_theme_changes_keep_transparent_background() {
    let mut app = app();
    app.transparent_background = true;
    app.theme = crate::theme::Theme::dark().with_transparent_background();

    app.apply_theme("light");
    assert_eq!(app.theme.panel_bg, Color::Reset);

    app.enter_theme_picker_mode();
    handle_theme_picker_action(&mut app, Action::CursorDown(1));
    assert_eq!(app.theme.panel_bg, Color::Reset);
    handle_theme_picker_action(&mut app, Action::SubmitInput);
    assert_eq!(app.theme.panel_bg, Color::Reset);
}

#[test]
fn runtime_theme_changes_are_opaque_when_transparency_is_off() {
    let mut app = app();
    app.apply_theme("light");
    assert_eq!(app.theme.panel_bg, crate::theme::Theme::light().panel_bg);
}

#[test]
fn failed_confirm_after_preview_restores_original_theme_and_cached_syntax() {
    let mut app = app_with_files(vec![
        diff_file_with_marker_bg("a.rs", MARKER_BG),
        diff_file_with_marker_bg("b.rs", MARKER_BG),
    ]);
    app.diff_state.current_file_idx = 0;
    let original_panel_bg = app.theme.panel_bg;
    let original_add_bg = app.theme.syntax_add_bg;
    app.enter_theme_picker_mode();
    handle_theme_picker_action(&mut app, Action::CursorDown(1));
    assert_eq!(app.theme_picker.selected_name(), Some("light"));
    assert_ne!(app.theme.panel_bg, original_panel_bg);

    // The previewed row vanishes (e.g. a local theme file deleted) before Enter.
    app.theme_picker.candidates = vec!["deleted-local-theme".to_string()];
    app.theme_picker.select(0);
    handle_theme_picker_action(&mut app, Action::Select);

    assert_eq!(app.theme.panel_bg, original_panel_bg);
    assert_eq!(app.theme.syntax_add_bg, original_add_bg);
    render(&mut app);
    for file in &app.diff_files {
        assert_eq!(addition_bg(file), Some(original_add_bg));
    }
    assert!(matches!(
        app.message.as_ref().map(|m| &m.message_type),
        Some(MessageType::Error)
    ));
}
