//! Pressing `c` on a comment row starts a new reply anchored to that comment's location.

use super::render_perf_tests::{app_with, file};
use crate::app::*;
use crate::forge::remote_comments::{RemoteCommentSide, RemoteReviewComment, RemoteReviewThread};
use crate::handler::{handle_diff_action, handle_paste};
use crate::input::Action;
use crate::model::{Comment, CommentType, LineRange, LineSide};
use std::path::PathBuf;

const NO_DIFF_LINE_MESSAGE: &str = "Move cursor to a diff line to add a line comment";

fn add_line_comment(app: &mut App, line: u32, comment: Comment) {
    let path = PathBuf::from("a.rs");
    let side = comment.side.unwrap_or(LineSide::New);
    let in_diff = app
        .diff_files
        .iter()
        .find(|file| file.display_path() == path.as_path())
        .expect("file in diff")
        .hunks
        .iter()
        .flat_map(|hunk| &hunk.lines)
        .any(|diff_line| match side {
            LineSide::Old => diff_line.old_lineno == Some(line),
            LineSide::New => diff_line.new_lineno == Some(line),
        });
    assert!(in_diff, "line {line} on {side:?} is not in the diff");
    app.session
        .get_file_mut(&path)
        .expect("file in session")
        .add_line_comment(line, comment);
}

fn cursor_on(app: &mut App, matches: impl Fn(&AnnotatedLine) -> bool) {
    app.rebuild_annotations();
    let idx = app
        .line_annotations
        .iter()
        .position(matches)
        .expect("expected annotation under cursor");
    app.diff_state.cursor_line = idx;
}

fn message(app: &App) -> &Message {
    app.message.as_ref().expect("a status message")
}

#[test]
fn should_reply_to_range_comment() {
    let mut app = app_with(vec![file("a.rs", 5)]);
    let comment = Comment::new_with_range(
        "comment text 1".to_string(),
        CommentType::from_id("issue"),
        Some(LineSide::New),
        LineRange::new(2, 4),
    );
    add_line_comment(&mut app, 4, comment);
    cursor_on(&mut app, |annotation| {
        matches!(annotation, AnnotatedLine::LineComment { .. })
    });

    handle_diff_action(&mut app, Action::AddLineComment);

    assert_eq!(app.input_mode, InputMode::Comment);
    assert!(!app.comment_is_file_level);
    assert!(!app.comment_is_review_level);
    assert_eq!(app.comment_line, Some((4, LineSide::New)));
    assert_eq!(
        app.comment_line_range,
        Some((LineRange::new(2, 4), LineSide::New))
    );
    assert_eq!(app.comment_type, CommentType::None);
}

#[test]
fn should_reply_to_line_comment() {
    let mut app = app_with(vec![file("a.rs", 5)]);
    add_line_comment(
        &mut app,
        3,
        Comment::new(
            "comment text 1".to_string(),
            CommentType::from_id("issue"),
            Some(LineSide::New),
        ),
    );
    app.comment_line_range = Some((LineRange::new(1, 5), LineSide::Old));
    app.editing_comment_id = Some("missing-id".to_string());
    cursor_on(&mut app, |annotation| {
        matches!(annotation, AnnotatedLine::LineComment { .. })
    });

    handle_diff_action(&mut app, Action::AddLineComment);

    assert_eq!(app.input_mode, InputMode::Comment);
    assert!(!app.comment_is_file_level);
    assert_eq!(app.comment_line, Some((3, LineSide::New)));
    assert_eq!(app.comment_line_range, None);
    assert_eq!(app.editing_comment_id, None);
    assert_eq!(app.comment_type, CommentType::None);
}

#[test]
fn should_reply_to_file_comment() {
    let mut app = app_with(vec![file("a.rs", 5)]);
    let path = PathBuf::from("a.rs");
    let review = app.session.get_file_mut(&path).expect("file in session");
    review.add_file_comment(Comment::new(
        "comment text 1".to_string(),
        CommentType::from_id("note"),
        None,
    ));
    cursor_on(&mut app, |annotation| {
        matches!(annotation, AnnotatedLine::FileComment { .. })
    });
    app.update_current_file_from_cursor();

    handle_diff_action(&mut app, Action::AddLineComment);

    assert_eq!(app.input_mode, InputMode::Comment);
    assert!(app.comment_is_file_level);
    assert!(!app.comment_is_review_level);
    assert_eq!(app.comment_line, None);
    assert_eq!(app.comment_line_range, None);
    assert_eq!(app.comment_type, CommentType::None);
    assert_eq!(app.current_file_path(), Some(&path));
}

#[test]
fn should_reply_to_review_comment() {
    let mut app = app_with(vec![file("a.rs", 5)]);
    app.session.review_comments.push(Comment::new(
        "comment text 1".to_string(),
        CommentType::from_id("note"),
        None,
    ));
    cursor_on(&mut app, |annotation| {
        matches!(annotation, AnnotatedLine::ReviewComment { .. })
    });

    handle_diff_action(&mut app, Action::AddLineComment);

    assert_eq!(app.input_mode, InputMode::Comment);
    assert!(app.comment_is_review_level);
    assert!(!app.comment_is_file_level);
    assert_eq!(app.comment_line, None);
    assert_eq!(app.comment_line_range, None);
    assert_eq!(app.comment_type, CommentType::None);
}

#[test]
fn should_create_comment_on_a_diff_line() {
    let mut app = app_with(vec![file("a.rs", 5)]);
    cursor_on(&mut app, |annotation| {
        matches!(annotation, AnnotatedLine::DiffLine { .. })
    });

    assert!(app.find_comment_location_at_cursor().is_none());
    handle_diff_action(&mut app, Action::AddLineComment);

    assert_eq!(app.input_mode, InputMode::Comment);
    assert!(!app.comment_is_file_level);
    assert_eq!(app.comment_line, Some((1, LineSide::New)));
}

#[test]
fn should_reply_by_paste_on_a_line_comment() {
    let mut app = app_with(vec![file("a.rs", 5)]);
    add_line_comment(
        &mut app,
        3,
        Comment::new(
            "comment text 1".to_string(),
            CommentType::from_id("issue"),
            Some(LineSide::New),
        ),
    );
    cursor_on(&mut app, |annotation| {
        matches!(annotation, AnnotatedLine::LineComment { .. })
    });

    handle_paste(&mut app, "comment text 2".to_string());

    assert_eq!(app.input_mode, InputMode::Comment);
    assert_eq!(app.comment_line, Some((3, LineSide::New)));
    assert_eq!(app.comment_line_range, None);
    assert_eq!(app.comment_buffer, "comment text 2");
}

#[test]
fn should_reply_by_paste_on_a_range_comment() {
    let mut app = app_with(vec![file("a.rs", 5)]);
    add_line_comment(
        &mut app,
        4,
        Comment::new_with_range(
            "comment text 1".to_string(),
            CommentType::from_id("issue"),
            Some(LineSide::New),
            LineRange::new(2, 4),
        ),
    );
    cursor_on(&mut app, |annotation| {
        matches!(annotation, AnnotatedLine::LineComment { .. })
    });

    handle_paste(&mut app, "comment text 2".to_string());

    assert_eq!(app.input_mode, InputMode::Comment);
    assert_eq!(app.comment_line, Some((4, LineSide::New)));
    assert_eq!(
        app.comment_line_range,
        Some((LineRange::new(2, 4), LineSide::New))
    );
    assert_eq!(app.comment_buffer, "comment text 2");
}

#[test]
fn should_reply_by_paste_on_a_file_comment() {
    let mut app = app_with(vec![file("a.rs", 5)]);
    let path = PathBuf::from("a.rs");
    app.session
        .get_file_mut(&path)
        .expect("file in session")
        .add_file_comment(Comment::new(
            "comment text 1".to_string(),
            CommentType::from_id("note"),
            None,
        ));
    cursor_on(&mut app, |annotation| {
        matches!(annotation, AnnotatedLine::FileComment { .. })
    });
    app.update_current_file_from_cursor();

    handle_paste(&mut app, "comment text 2".to_string());

    assert_eq!(app.input_mode, InputMode::Comment);
    assert!(app.comment_is_file_level);
    assert_eq!(app.comment_line, None);
    assert_eq!(app.comment_line_range, None);
    assert_eq!(app.comment_buffer, "comment text 2");
    assert_eq!(app.current_file_path(), Some(&path));
}

#[test]
fn should_reply_by_paste_on_a_review_comment() {
    let mut app = app_with(vec![file("a.rs", 5)]);
    app.session.review_comments.push(Comment::new(
        "comment text 1".to_string(),
        CommentType::from_id("note"),
        None,
    ));
    cursor_on(&mut app, |annotation| {
        matches!(annotation, AnnotatedLine::ReviewComment { .. })
    });

    handle_paste(&mut app, "comment text 2".to_string());

    assert_eq!(app.input_mode, InputMode::Comment);
    assert!(app.comment_is_review_level);
    assert!(!app.comment_is_file_level);
    assert_eq!(app.comment_line, None);
    assert_eq!(app.comment_line_range, None);
    assert_eq!(app.comment_buffer, "comment text 2");
}

#[test]
fn should_not_open_comment_on_file_or_hunk_header() {
    let annotation_selectors: [fn(&AnnotatedLine) -> bool; 2] = [
        |annotation| matches!(annotation, AnnotatedLine::FileHeader { .. }),
        |annotation| matches!(annotation, AnnotatedLine::HunkHeader { .. }),
    ];
    for is_target in annotation_selectors {
        let mut app = app_with(vec![file("a.rs", 5)]);
        cursor_on(&mut app, is_target);

        handle_diff_action(&mut app, Action::AddLineComment);

        assert_eq!(app.input_mode, InputMode::Normal);
        assert!(app.find_comment_location_at_cursor().is_none());
        assert_eq!(message(&app).content, NO_DIFF_LINE_MESSAGE);
    }
}

#[test]
fn should_not_open_comment_on_remote_thread_line() {
    let mut app = app_with(vec![file("a.rs", 5)]);
    app.forge_review_threads = vec![RemoteReviewThread {
        id: "T1".into(),
        path: "a.rs".into(),
        line: Some(3),
        side: RemoteCommentSide::Right,
        is_resolved: false,
        is_outdated: false,
        comments: vec![RemoteReviewComment {
            id: "C1".into(),
            author: Some("alice".into()),
            body: "comment text 1".into(),
            url: "https://example.com/c1".into(),
            ..Default::default()
        }],
    }];
    cursor_on(&mut app, |annotation| {
        matches!(annotation, AnnotatedLine::RemoteThreadLine { .. })
    });

    handle_diff_action(&mut app, Action::AddLineComment);

    assert_eq!(app.input_mode, InputMode::Normal);
    assert!(app.find_comment_location_at_cursor().is_none());
    assert_eq!(message(&app).content, NO_DIFF_LINE_MESSAGE);
}
