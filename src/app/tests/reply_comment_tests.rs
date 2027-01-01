//! Pressing `c` on a comment row starts a new reply anchored to that comment's location.

use super::render_perf_tests::{app_with, file};
use crate::app::*;
use crate::forge::remote_comments::{RemoteCommentSide, RemoteReviewComment, RemoteReviewThread};
use crate::handler::{handle_diff_action, handle_paste};
use crate::input::Action;
use crate::model::{Comment, CommentType, LineRange, LineSide};
use std::path::PathBuf;

const NO_DIFF_LINE_MESSAGE: &str = "Move cursor to a diff line to add a line comment";
const OLDER_COMMIT: &str = "aaaaaaa";
const NEWER_COMMIT: &str = "bbbbbbb";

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

fn commit_info(id: &str) -> crate::vcs::CommitInfo {
    crate::vcs::CommitInfo {
        id: id.to_string(),
        short_id: id.to_string(),
        branch_name: None,
        summary: format!("commit {id}"),
        body: None,
        author: "tester".to_string(),
        time: chrono::Utc::now(),
    }
}

/// Redirects persisted-session storage to a temp dir for the current thread.
struct TestReviewsDir {
    _dir: tempfile::TempDir,
}

impl TestReviewsDir {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("failed to create test reviews dir");
        crate::persistence::storage::set_test_reviews_dir(Some(dir.path().to_path_buf()));
        Self { _dir: dir }
    }
}

impl Drop for TestReviewsDir {
    fn drop(&mut self) {
        crate::persistence::storage::set_test_reviews_dir(None);
    }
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
fn should_refuse_reply_on_remote_thread_line() {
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
    assert_eq!(message(&app).content, "forge thread — read-only in tuicr");
}

/// A reply inherits the parent's `commit_id` even when the selection widens
/// to the whole range, so it stays hidden exactly where the parent is hidden.
#[test]
fn should_inherit_parent_commit_id_when_selection_widens() {
    let _reviews = TestReviewsDir::new();
    let mut app = app_with(vec![file("a.rs", 5)]);
    app.diff_source =
        DiffSource::CommitRange(vec![OLDER_COMMIT.to_string(), NEWER_COMMIT.to_string()]);
    app.review_commits = vec![commit_info(NEWER_COMMIT), commit_info(OLDER_COMMIT)];
    app.commit_selection_range = Some((1, 1)); // only OLDER_COMMIT
    let parent = Comment::new(
        "comment text 1".to_string(),
        CommentType::from_id("issue"),
        Some(LineSide::New),
    )
    .with_commit_id(OLDER_COMMIT);
    add_line_comment(&mut app, 3, parent);
    cursor_on(&mut app, |annotation| {
        matches!(annotation, AnnotatedLine::LineComment { .. })
    });

    app.cycle_commit_next(); // OLDER_COMMIT alone → whole range
    assert_eq!(app.commit_id_for_new_comment(), None);
    handle_diff_action(&mut app, Action::AddLineComment);
    app.comment_buffer = "comment text 2".to_string();
    app.save_comment();

    let reply = app.session.files[&PathBuf::from("a.rs")].line_comments[&3]
        .iter()
        .find(|comment| comment.content == "comment text 2")
        .expect("reply saved")
        .clone();
    assert_eq!(reply.commit_id.as_deref(), Some(OLDER_COMMIT));
    app.commit_selection_range = Some((0, 0)); // only NEWER_COMMIT
    app.rebuild_annotations();
    assert!(!app.comment_visible(&reply));
}

/// A parent without a `commit_id` (made against the whole range) keeps its
/// reply without a `commit_id` even when the selection narrows to one commit at
/// reply time.
#[test]
fn should_keep_reply_without_commit_id_when_selection_narrows() {
    let _reviews = TestReviewsDir::new();
    let mut app = app_with(vec![file("a.rs", 5)]);
    app.diff_source =
        DiffSource::CommitRange(vec![OLDER_COMMIT.to_string(), NEWER_COMMIT.to_string()]);
    app.review_commits = vec![commit_info(NEWER_COMMIT), commit_info(OLDER_COMMIT)];
    app.commit_selection_range = Some((0, 1)); // whole range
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

    app.cycle_commit_next(); // whole range → OLDER_COMMIT alone
    assert_eq!(
        app.commit_id_for_new_comment(),
        Some(OLDER_COMMIT.to_string())
    );
    handle_diff_action(&mut app, Action::AddLineComment);
    app.comment_buffer = "comment text 2".to_string();
    app.save_comment();

    let reply = app.session.files[&PathBuf::from("a.rs")].line_comments[&3]
        .iter()
        .find(|comment| comment.content == "comment text 2")
        .expect("reply saved")
        .clone();
    assert_eq!(reply.commit_id, None);
    app.commit_selection_range = Some((0, 0)); // only NEWER_COMMIT
    app.rebuild_annotations();
    assert!(app.comment_visible(&reply));
}

/// The public entry point: a given line opens a line comment, no line opens a
/// file comment, and a pair asking for both kinds at once warns.
#[test]
fn should_warn_on_conflicting_comment_mode_args() {
    let mut app = app_with(vec![file("a.rs", 5)]);

    app.enter_comment_mode(false, Some((3, LineSide::New)));
    assert_eq!(app.input_mode, InputMode::Comment);
    assert!(!app.comment_is_file_level);
    assert_eq!(app.comment_line, Some((3, LineSide::New)));
    assert!(app.message.is_none());

    app.enter_comment_mode(true, None);
    assert_eq!(app.input_mode, InputMode::Comment);
    assert!(app.comment_is_file_level);
    assert_eq!(app.comment_line, None);
    assert!(app.message.is_none());

    app.enter_comment_mode(true, Some((3, LineSide::New)));
    assert!(!app.comment_is_file_level);
    assert_eq!(app.comment_line, Some((3, LineSide::New)));
    let warning = message(&app);
    assert_eq!(
        warning.content,
        "enter_comment_mode: conflicting args file_level=true and line=Some(..)"
    );
    assert_eq!(warning.message_type, MessageType::Warning);

    app.enter_comment_mode(false, None);
    assert!(app.comment_is_file_level);
    assert_eq!(app.comment_line, None);
    let warning = message(&app);
    assert_eq!(
        warning.content,
        "enter_comment_mode: conflicting args file_level=false and line=None"
    );
    assert_eq!(warning.message_type, MessageType::Warning);
}

/// Saving a comment whose state asks for a line comment but carries no line
/// anchor stores a file comment and warns about the conflicting state.
#[test]
fn should_warn_when_saving_a_comment_without_a_line_anchor() {
    let _reviews = TestReviewsDir::new();
    let mut app = app_with(vec![file("a.rs", 5)]);
    app.enter_line_comment_mode(3, LineSide::New);
    app.comment_line = None;
    app.comment_buffer = "comment text 1".to_string();

    app.save_comment();

    let review = app
        .session
        .files
        .get(&PathBuf::from("a.rs"))
        .expect("file in session");
    assert_eq!(review.file_comments.len(), 1);
    assert_eq!(review.file_comments[0].content, "comment text 1");
    assert!(review.line_comments.is_empty());
    let warning = message(&app);
    assert_eq!(
        warning.content,
        "save_comment: conflicting args comment_is_file_level=false and comment_line=None"
    );
    assert_eq!(warning.message_type, MessageType::Warning);
}

/// Saving a file-level comment that still carries a line anchor stores the file
/// comment and warns about the conflicting state.
#[test]
fn should_warn_when_saving_a_file_comment_with_a_line_anchor() {
    let _reviews = TestReviewsDir::new();
    let mut app = app_with(vec![file("a.rs", 5)]);
    app.enter_file_comment_mode();
    app.comment_line = Some((3, LineSide::New));
    app.comment_buffer = "comment text 1".to_string();

    app.save_comment();

    let review = app
        .session
        .files
        .get(&PathBuf::from("a.rs"))
        .expect("file in session");
    assert_eq!(review.file_comments.len(), 1);
    assert_eq!(review.file_comments[0].content, "comment text 1");
    assert!(review.line_comments.is_empty());
    let warning = message(&app);
    assert_eq!(
        warning.content,
        "save_comment: conflicting args comment_is_file_level=true and comment_line=Some(..)"
    );
    assert_eq!(warning.message_type, MessageType::Warning);
}
