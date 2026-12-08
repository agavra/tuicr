//! The readline keys of the default comment editor, pressed through [`handle_key`].

use super::render_perf_tests::{app_with, file};
use crate::app::*;
use crate::handler::handle_key;
use crate::model::LineSide;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

/// An open comment holding `text`, with the cursor at byte `cursor`.
fn comment(text: &str, cursor: usize) -> App {
    let mut app = app_with(vec![file("a.rs", 6)]);
    app.focused_panel = FocusedPanel::Diff;
    app.go_to_source_line(3, LineSide::New);
    app.enter_comment_mode(false, Some((3, LineSide::New)));
    app.comment_buffer = text.to_string();
    app.comment_cursor = cursor;
    app
}

fn ctrl(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
}

fn alt(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), KeyModifiers::ALT)
}

fn press(app: &mut App, key: KeyEvent) {
    handle_key(app, key);
}

#[test]
fn should_kill_to_the_end_of_the_line_on_ctrl_k() {
    let mut app = comment("keep drop\nnext", 4);

    press(&mut app, ctrl('k'));

    assert_eq!(app.comment_buffer, "keep\nnext");
    assert_eq!(app.comment_cursor, 4);
}

#[test]
fn should_join_the_next_line_on_ctrl_k_at_the_end_of_a_line() {
    let mut app = comment("keep\nnext", 4);

    press(&mut app, ctrl('k'));

    assert_eq!(app.comment_buffer, "keepnext");
    assert_eq!(app.comment_cursor, 4);
}

#[test]
fn should_do_nothing_on_ctrl_k_at_the_end_of_the_comment() {
    let mut app = comment("keep", 4);

    press(&mut app, ctrl('k'));

    assert_eq!(app.comment_buffer, "keep");
}

#[test]
fn should_delete_the_character_under_the_cursor_on_ctrl_d_and_delete() {
    for key in [
        ctrl('d'),
        KeyEvent::new(KeyCode::Delete, KeyModifiers::NONE),
    ] {
        let mut app = comment("a日b", 1);

        press(&mut app, key);

        assert_eq!(app.comment_buffer, "ab", "{key:?}");
        assert_eq!(app.comment_cursor, 1, "{key:?}");
    }
}

#[test]
fn should_do_nothing_on_ctrl_d_at_the_end_of_the_comment() {
    let mut app = comment("ab", 2);

    press(&mut app, ctrl('d'));

    assert_eq!(app.comment_buffer, "ab");
}

#[test]
fn should_delete_the_next_word_on_alt_d() {
    let mut app = comment("keep drop me", 4);

    press(&mut app, alt('d'));

    assert_eq!(app.comment_buffer, "keep me");
    assert_eq!(app.comment_cursor, 4);
}

#[test]
fn should_move_by_character_on_ctrl_b_and_ctrl_f() {
    let mut app = comment("a日b", 1);

    press(&mut app, ctrl('f'));
    assert_eq!(app.comment_cursor, 4);

    press(&mut app, ctrl('b'));
    press(&mut app, ctrl('b'));
    assert_eq!(app.comment_cursor, 0);
}

#[test]
fn should_move_by_line_on_ctrl_p_and_ctrl_n() {
    let mut app = comment("one\ntwo", 5);

    press(&mut app, ctrl('p'));
    assert_eq!(app.comment_cursor, 1);

    press(&mut app, ctrl('n'));
    assert_eq!(app.comment_cursor, 5);
}

#[test]
fn should_delete_the_previous_character_on_ctrl_h() {
    let mut app = comment("ab", 2);

    press(&mut app, ctrl('h'));

    assert_eq!(app.comment_buffer, "a");
}

#[test]
fn should_kill_to_the_start_of_the_line_on_ctrl_u() {
    let mut app = comment("first\ndrop me", 11);

    press(&mut app, ctrl('u'));

    assert_eq!(app.comment_buffer, "first\nme");
    assert_eq!(app.comment_cursor, 6);
}

#[test]
fn should_join_the_previous_line_on_ctrl_u_at_the_start_of_a_line() {
    let mut app = comment("first\nnext", 6);

    press(&mut app, ctrl('u'));

    assert_eq!(app.comment_buffer, "firstnext");
    assert_eq!(app.comment_cursor, 5);
}

#[test]
fn should_do_nothing_on_ctrl_u_at_the_start_of_the_comment() {
    let mut app = comment("keep", 0);

    press(&mut app, ctrl('u'));

    assert_eq!(app.comment_buffer, "keep");
    assert_eq!(app.comment_cursor, 0);
}
