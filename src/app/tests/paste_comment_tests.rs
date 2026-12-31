use super::render_perf_tests::{app_with, file};
use crate::app::*;
use crate::handler::{handle_key, handle_paste};
use crate::model::{LineRange, LineSide};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

/// An app with the diff focused and the cursor on new-side line 3 of `a.rs`.
fn app_on_line_3() -> App {
    let mut app = app_with(vec![file("a.rs", 6)]);
    app.focused_panel = FocusedPanel::Diff;
    app.go_to_source_line(3, LineSide::New);
    assert_eq!(app.get_line_at_cursor(), Some((3, LineSide::New)));
    app
}

#[test]
fn should_start_a_line_comment_with_the_pasted_text_on_a_diff_line() {
    let mut app = app_on_line_3();

    handle_paste(&mut app, "this should be a constant".to_string());

    assert_eq!(app.input_mode, InputMode::Comment);
    assert_eq!(app.comment_line, Some((3, LineSide::New)));
    assert_eq!(app.comment_line_range, None);
    assert!(!app.comment_is_file_level);
    assert_eq!(app.comment_buffer, "this should be a constant");
    assert_eq!(app.comment_cursor, app.comment_buffer.len());
}

#[test]
fn should_start_a_range_comment_with_the_pasted_text_on_a_selection() {
    let mut app = app_on_line_3();
    app.enter_visual_mode_at_cursor();
    app.cursor_down(2);
    app.extend_visual_to_cursor();

    handle_paste(&mut app, "extract these".to_string());

    assert_eq!(app.input_mode, InputMode::Comment);
    assert_eq!(
        app.comment_line_range,
        Some((LineRange { start: 3, end: 5 }, LineSide::New))
    );
    assert_eq!(app.comment_line, Some((5, LineSide::New)));
    assert_eq!(app.comment_buffer, "extract these");
    assert!(app.visual_selection.is_none());
}

#[test]
fn should_start_a_range_comment_on_a_mouse_selection() {
    // A mouse drag in the diff lands in VisualSelect with a selection that
    // need not start at column 0, which is the flow from the issue.
    let mut app = app_on_line_3();
    let anchor = app.diff_state.cursor_line;
    app.input_mode = InputMode::VisualSelect;
    app.visual_selection = Some(VisualSelection {
        anchor: SelPoint {
            annotation_idx: anchor,
            char_offset: 6,
            side: LineSide::New,
        },
        head: SelPoint {
            annotation_idx: anchor + 1,
            char_offset: 10,
            side: LineSide::New,
        },
    });

    handle_paste(&mut app, "rename".to_string());

    assert_eq!(app.input_mode, InputMode::Comment);
    assert_eq!(
        app.comment_line_range,
        Some((LineRange { start: 3, end: 4 }, LineSide::New))
    );
    assert_eq!(app.comment_buffer, "rename");
}

#[test]
fn should_keep_newlines_from_a_multi_line_paste() {
    let mut app = app_on_line_3();

    handle_paste(&mut app, "first point\r\nsecond point\nthird".to_string());

    assert_eq!(app.input_mode, InputMode::Comment);
    assert_eq!(app.comment_buffer, "first point\nsecond point\nthird");
}

#[test]
fn should_open_the_vim_comment_box_in_insert_mode_with_the_pasted_text() {
    let mut app = app_on_line_3();
    app.comment_vim_enabled = true;

    handle_paste(&mut app, "dictated".to_string());

    assert_eq!(app.input_mode, InputMode::Comment);
    assert_eq!(app.comment_buffer, "dictated");
    assert_eq!(
        app.comment_vim_mode_label(),
        Some(("INSERT".to_string(), false))
    );
    // Still in Insert mode: a typed character extends the text.
    app.comment_vim_feed_key(KeyEvent::new(KeyCode::Char('!'), KeyModifiers::NONE));
    assert_eq!(app.comment_buffer, "dictated!");
}

#[test]
fn should_ignore_a_paste_that_cannot_land() {
    enum Row {
        /// Row 0 is the file header, which `c` refuses as well.
        HeaderUnderCursor,
        BlankPaste,
        FileListFocused,
    }
    for row in [
        Row::HeaderUnderCursor,
        Row::BlankPaste,
        Row::FileListFocused,
    ] {
        let mut app = app_on_line_3();
        let (payload, check_empty_buffer, check_header_precondition) = match row {
            Row::HeaderUnderCursor => {
                app.diff_state.cursor_line = 0;
                ("lost".to_string(), true, true)
            }
            Row::BlankPaste => (" \n".to_string(), false, false),
            Row::FileListFocused => {
                app.focused_panel = FocusedPanel::FileList;
                ("not here".to_string(), true, false)
            }
        };
        if check_header_precondition {
            assert_eq!(app.get_line_at_cursor(), None);
        }

        handle_paste(&mut app, payload);

        assert_eq!(app.input_mode, InputMode::Normal);
        if check_empty_buffer {
            assert!(app.comment_buffer.is_empty());
        }
        if check_header_precondition {
            assert!(!app.session.has_comments());
        }
    }
}

#[test]
fn should_paste_into_an_open_file_tree_prompt() {
    let mut app = app_on_line_3();
    app.focused_panel = FocusedPanel::FileList;
    app.begin_file_tree_prompt(FileTreePrompt::Search);

    handle_paste(&mut app, "src/\nmain".to_string());

    assert_eq!(app.input_mode, InputMode::Normal);
    assert_eq!(app.file_tree_draft().unwrap().buffer, "src/main");
}

#[test]
fn should_keep_pasting_into_an_open_comment() {
    let mut app = app_on_line_3();
    app.enter_comment_mode(false, Some((3, LineSide::New)));
    app.comment_buffer = "typed ".to_string();
    app.comment_cursor = app.comment_buffer.len();

    handle_paste(&mut app, "then pasted".to_string());

    assert_eq!(app.comment_buffer, "typed then pasted");
    assert_eq!(app.comment_line, Some((3, LineSide::New)));
}

#[test]
fn should_cancel_a_pending_prefix_when_a_paste_opens_a_comment() {
    // The main loop's half of this (`Z`, paste, `Z` types into the comment)
    // is covered against the real binary in `tests/paste_comment.rs`.
    // `;` is the leader in these test apps.
    for prefix in ['z', 'Z', 'd', ';'] {
        let mut app = app_on_line_3();
        handle_key(
            &mut app,
            KeyEvent::new(KeyCode::Char(prefix), KeyModifiers::NONE),
        );
        assert!(!app.pending_keys.is_empty(), "{prefix} did not wait");

        handle_paste(&mut app, "dictated".to_string());

        assert_eq!(app.input_mode, InputMode::Comment);
        assert!(app.pending_keys.is_empty(), "{prefix} survived the paste");
    }
}

#[test]
fn should_drop_a_pending_count_when_a_paste_is_ignored() {
    let mut app = app_on_line_3();
    app.focused_panel = FocusedPanel::FileList;
    app.pending_count = Some(5);

    handle_paste(&mut app, "not here".to_string());

    assert_eq!(app.pending_count, None);
}

#[test]
fn should_not_cancel_the_vim_comment_when_a_paste_splits_esc_esc() {
    let mut app = app_on_line_3();
    app.comment_vim_enabled = true;
    handle_paste(&mut app, "dictated".to_string());
    app.comment_vim_feed_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    assert!(app.comment_vim_in_normal_mode());
    // In vim Normal mode a first Esc arms the cancel and a second confirms it.
    app.comment_vim_esc_normal();

    handle_paste(&mut app, " more".to_string());
    assert!(app.comment_vim_in_normal_mode());
    app.comment_vim_esc_normal();

    assert_eq!(app.input_mode, InputMode::Comment);
    assert_eq!(app.comment_buffer, "dictated more");
}

#[test]
fn should_leave_command_and_search_pastes_in_their_prompts() {
    let mut app = app_on_line_3();
    app.enter_command_mode();
    handle_paste(&mut app, "clip\n".to_string());
    assert_eq!(app.input_mode, InputMode::Command);
    assert_eq!(app.command_buffer, "clip");

    let mut app = app_on_line_3();
    app.enter_search_mode();
    handle_paste(&mut app, "needle".to_string());
    assert_eq!(app.input_mode, InputMode::Search);
    assert_eq!(app.search_buffer, "needle");
}

#[test]
fn should_ignore_a_paste_in_the_help_popup() {
    let mut app = app_on_line_3();
    app.toggle_help();
    assert_eq!(app.input_mode, InputMode::Help);

    handle_paste(&mut app, "ignored".to_string());

    assert_eq!(app.input_mode, InputMode::Help);
    assert!(app.comment_buffer.is_empty());
}
