//! The comment box's emoji completion popup, driven through [`handle_key`].

use super::render_perf_tests::{app_with, file};
use crate::app::*;
use crate::handler::handle_key;
use crate::model::LineSide;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

fn comment(vim: bool) -> App {
    let mut app = app_with(vec![file("a.rs", 6)]);
    app.comment_vim_enabled = vim;
    app.focused_panel = FocusedPanel::Diff;
    app.go_to_source_line(3, LineSide::New);
    app.enter_comment_mode(false, Some((3, LineSide::New)));
    app
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn ctrl(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
}

fn typed(app: &mut App, text: &str) {
    for c in text.chars() {
        handle_key(app, key(KeyCode::Char(c)));
    }
}

fn selected(app: &App) -> &str {
    let completion = app.comment_completion.as_ref().expect("popup open");
    &completion.items[completion.selected].insert
}

#[test]
fn should_open_after_two_shortcode_characters_and_filter_while_typing() {
    let mut app = comment(false);

    typed(&mut app, "ok :t");
    assert!(app.comment_completion.is_none());

    typed(&mut app, "humbs");
    let items = &app.comment_completion.as_ref().unwrap().items;
    assert_eq!(items[0].insert, ":thumbsup:");
    assert_eq!(items[0].glyph, Some("👍"));
}

#[test]
fn should_move_with_arrows_and_ctrl_n_p_and_wrap() {
    let mut app = comment(false);
    typed(&mut app, ":thumbs");

    handle_key(&mut app, key(KeyCode::Down));
    assert_eq!(selected(&app), ":thumbsdown:");
    handle_key(&mut app, ctrl('n'));
    assert_eq!(selected(&app), ":thumbsup:");
    handle_key(&mut app, ctrl('p'));
    assert_eq!(selected(&app), ":thumbsdown:");
    handle_key(&mut app, key(KeyCode::Up));
    assert_eq!(selected(&app), ":thumbsup:");
    assert_eq!(
        app.comment_buffer, ":thumbs",
        "moving never edits the buffer"
    );
}

#[test]
fn should_accept_on_tab_and_enter_without_saving_or_cycling_the_type() {
    for accept in [KeyCode::Tab, KeyCode::Enter] {
        let mut app = comment(false);
        typed(&mut app, "ship :tad");

        handle_key(&mut app, key(accept));

        assert_eq!(app.input_mode, InputMode::Comment, "{accept:?}");
        assert_eq!(app.comment_buffer, "ship :tada:", "{accept:?}");
        assert_eq!(app.comment_cursor, app.comment_buffer.len(), "{accept:?}");
        assert!(app.comment_completion.is_none(), "{accept:?}");
    }
}

#[test]
fn should_close_only_the_popup_on_esc_until_the_fragment_ends() {
    let mut app = comment(false);
    typed(&mut app, ":tad");

    handle_key(&mut app, key(KeyCode::Esc));
    assert_eq!(app.input_mode, InputMode::Comment);
    assert!(app.comment_completion.is_none());

    typed(&mut app, "a");
    assert!(
        app.comment_completion.is_none(),
        "stays closed in this fragment"
    );

    typed(&mut app, ": :ro");
    assert!(
        app.comment_completion.is_some(),
        "a new fragment reopens it"
    );
}

#[test]
fn should_close_when_a_non_shortcode_character_is_typed() {
    let mut app = comment(false);
    typed(&mut app, ":tad");

    typed(&mut app, " ");

    assert!(app.comment_completion.is_none());
}

#[test]
fn should_complete_in_vim_insert_mode_and_keep_insert_on_esc() {
    let mut app = comment(true);
    typed(&mut app, "nice :tad");
    assert!(app.comment_completion.is_some());

    handle_key(&mut app, key(KeyCode::Esc));
    assert!(app.comment_completion.is_none());
    assert!(
        !app.comment_vim_in_normal_mode(),
        "Esc closed the popup, not Insert"
    );

    typed(&mut app, "a: :thumbsu");
    handle_key(&mut app, key(KeyCode::Enter));

    assert_eq!(app.comment_buffer, "nice :tada: :thumbsup:");
    assert!(!app.comment_vim_in_normal_mode());
    typed(&mut app, "!");
    assert_eq!(
        app.comment_buffer, "nice :tada: :thumbsup:!",
        "editor cursor follows"
    );
}

#[test]
fn should_not_open_in_vim_normal_mode() {
    let mut app = comment(true);
    typed(&mut app, "x :ta");
    handle_key(&mut app, key(KeyCode::Esc));
    handle_key(&mut app, key(KeyCode::Esc));
    assert!(app.comment_completion.is_none());
    assert!(app.comment_vim_in_normal_mode());
}

#[test]
fn should_clear_the_popup_when_the_comment_closes() {
    let mut app = comment(false);
    typed(&mut app, ":tad");

    handle_key(&mut app, ctrl('c'));

    assert_eq!(app.input_mode, InputMode::Normal);
    assert!(app.comment_completion.is_none());
}
