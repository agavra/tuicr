//! Both diff renderers look remote threads up in a per-frame anchor index.
//! These tests render every case through the index and through the old linear
//! scan over all threads, and require identical terminal cells.

use std::path::{Path, PathBuf};

use ratatui::{Terminal, backend::TestBackend, buffer::Buffer};

use crate::app::{App, DiffSource, DiffViewMode, InputMode, LINEAR_REMOTE_THREAD_SCAN};
use crate::error::{Result, TuicrError};
use crate::forge::remote_comments::{
    PrCommentsVisibility, RemoteCommentSide, RemoteReviewComment, RemoteReviewThread,
};
use crate::model::{
    Comment, CommentType, DiffFile, DiffHunk, DiffLine, FileStatus, LineOrigin, LineRange,
    LineSide, ReviewSession, SessionDiffSource,
};
use crate::theme::Theme;
use crate::vcs::traits::{VcsBackend, VcsInfo, VcsType};

struct NoopVcs(VcsInfo);

impl VcsBackend for NoopVcs {
    fn info(&self) -> &VcsInfo {
        &self.0
    }
    fn get_working_tree_diff(&self, _: &crate::syntax::SyntaxHighlighter) -> Result<Vec<DiffFile>> {
        Err(TuicrError::NoChanges)
    }
    fn fetch_context_lines(
        &self,
        _: &Path,
        _: FileStatus,
        _: Option<&str>,
        _: u32,
        _: u32,
    ) -> Result<Vec<DiffLine>> {
        Ok(Vec::new())
    }
    fn file_line_count(&self, _: &Path, _: FileStatus, _: Option<&str>) -> Result<u32> {
        Ok(100)
    }
}

fn line(origin: LineOrigin, old: Option<u32>, new: Option<u32>) -> DiffLine {
    DiffLine {
        origin,
        content: format!("code {old:?} {new:?}"),
        old_lineno: old,
        new_lineno: new,
        raw_content: None,
        highlighted_spans: None,
        stage: None,
    }
}

fn file(path: &str) -> DiffFile {
    use LineOrigin::{Addition, Context, Deletion};
    let hunk = |start: u32, lines: Vec<DiffLine>| DiffHunk {
        header: format!("@@ -{start} +{start} @@"),
        lines,
        old_start: start,
        old_count: 3,
        new_start: start,
        new_count: 3,
    };
    let hunks = vec![
        hunk(
            1,
            vec![
                line(Context, Some(1), Some(1)),
                line(Deletion, Some(2), None),
                line(Addition, None, Some(2)),
                line(Context, Some(3), Some(3)),
            ],
        ),
        hunk(
            20,
            vec![
                line(Context, Some(20), Some(20)),
                line(Deletion, Some(21), None),
                line(Deletion, Some(22), None),
                line(Addition, None, Some(21)),
            ],
        ),
    ];
    DiffFile {
        old_path: Some(PathBuf::from(path)),
        new_path: Some(PathBuf::from(path)),
        status: FileStatus::Modified,
        content_hash: DiffFile::compute_content_hash(&hunks),
        hunks,
        is_binary: false,
        is_too_large: false,
        is_unavailable: false,
        is_commit_message: false,
    }
}

fn thread(id: &str, path: &str, line: Option<u32>, side: RemoteCommentSide) -> RemoteReviewThread {
    RemoteReviewThread {
        id: id.to_string(),
        path: path.to_string(),
        line,
        side,
        is_resolved: false,
        is_outdated: false,
        comments: vec![RemoteReviewComment {
            id: format!("{id}-root"),
            author: Some("alice".to_string()),
            body: format!("body-{id}"),
            ..Default::default()
        }],
    }
}

fn threads() -> Vec<RemoteReviewThread> {
    use RemoteCommentSide::{Left, Right};
    let lib = "src/lib.rs";
    let mut replied = thread("new-first", lib, Some(2), Right);
    replied.comments.push(RemoteReviewComment {
        id: "reply".to_string(),
        body: "a long reply that has to wrap ".repeat(8),
        ..Default::default()
    });
    let mut resolved = thread("resolved", lib, Some(1), Right);
    resolved.is_resolved = true;
    let mut outdated = thread("outdated", lib, Some(20), Right);
    outdated.is_outdated = true;
    vec![
        replied,
        thread("old", lib, Some(2), Left),
        thread("other-file", "src/other.rs", Some(2), Right),
        thread("new-second", lib, Some(2), Right),
        thread("context-old", lib, Some(3), Left),
        thread("context-new", lib, Some(3), Right),
        resolved,
        outdated,
        thread("second-hunk-old", lib, Some(22), Left),
        thread("second-hunk-new", lib, Some(21), Right),
        thread("outside-hunks", lib, Some(90), Right),
        thread("review-level", "", None, Right),
        thread("file-level", lib, None, Right),
        thread("unknown-path", "src/gone.rs", Some(2), Right),
    ]
}

fn app() -> App {
    let info = VcsInfo {
        root_path: PathBuf::from("/tmp/tuicr-parity"),
        head_commit: "head".to_string(),
        branch_name: None,
        vcs_type: VcsType::Git,
    };
    let session = ReviewSession::new(
        info.root_path.clone(),
        "head".to_string(),
        None,
        SessionDiffSource::CommitRange,
    );
    let mut app = App::build(
        Box::new(NoopVcs(info.clone())),
        info,
        Theme::dark(),
        None,
        false,
        vec![file("src/lib.rs"), file("src/other.rs")],
        session,
        DiffSource::CommitRange(vec!["HEAD".to_string()]),
        InputMode::Normal,
        Vec::new(),
        None,
        None,
    )
    .expect("build app");
    app.forge_review_threads = threads();
    // A local range comment, so its comment bar crosses the thread boxes.
    let mut ranged = Comment::new(
        "local range".to_string(),
        CommentType::from_id("note"),
        Some(LineSide::New),
    );
    ranged.line_range = Some(LineRange::new(1, 3));
    app.session
        .get_file_mut(&PathBuf::from("src/lib.rs"))
        .expect("registered file")
        .add_line_comment(3, ranged);
    app
}

fn draw(app: &mut App, width: u16, height: u16, linear: bool) -> Buffer {
    LINEAR_REMOTE_THREAD_SCAN.set(linear);
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal
        .draw(|frame| crate::ui::render(frame, app))
        .expect("draw frame");
    LINEAR_REMOTE_THREAD_SCAN.set(false);
    terminal.backend().buffer().clone()
}

fn text(buffer: &Buffer) -> String {
    buffer.content.iter().map(|cell| cell.symbol()).collect()
}

/// Compare a frame holding the whole diff, then small frames at every scroll
/// offset so anchors above and below the viewport are covered. Returns the
/// text of the whole-diff frame.
fn assert_parity(mut setup: impl FnMut() -> App, case: &str) -> String {
    let mut whole = String::new();
    for mode in [DiffViewMode::Unified, DiffViewMode::SideBySide] {
        for wrap in [false, true] {
            let mut app = setup();
            app.diff_view_mode = mode;
            app.diff_state.wrap_lines = wrap;
            app.rebuild_annotations();
            let at = format!("{case} {mode:?} wrap={wrap}");

            let indexed = draw(&mut app, 160, 220, false);
            assert_eq!(indexed, draw(&mut app, 160, 220, true), "{at}");
            whole.push_str(&text(&indexed));

            for offset in 0..app.line_annotations.len() {
                app.diff_state.cursor_line = offset;
                app.diff_state.scroll_offset = offset;
                // The first draw settles the viewport size and scroll.
                draw(&mut app, 100, 14, false);
                let indexed = draw(&mut app, 100, 14, false);
                assert_eq!(
                    indexed,
                    draw(&mut app, 100, 14, true),
                    "{at} offset={offset}"
                );
            }
        }
    }
    whole
}

#[test]
fn should_match_linear_scan_for_every_visibility() {
    for visibility in [
        PrCommentsVisibility::Unresolved,
        PrCommentsVisibility::All,
        PrCommentsVisibility::Hide,
    ] {
        let frames = assert_parity(
            || {
                let mut app = app();
                app.session.remote_comments_visibility = visibility;
                app
            },
            &format!("{visibility:?}"),
        );

        // Guard against a vacuous pass: the frames must hold the threads.
        let shown = |id: &str| frames.contains(&format!("body-{id}"));
        let visible = visibility != PrCommentsVisibility::Hide;
        for id in [
            "new-first",
            "new-second",
            "old",
            "other-file",
            "context-old",
            "context-new",
            "second-hunk-old",
            "second-hunk-new",
            "outside-hunks",
            "review-level",
        ] {
            assert_eq!(shown(id), visible, "{visibility:?} {id}");
        }
        for id in ["resolved", "outdated"] {
            assert_eq!(
                shown(id),
                visibility == PrCommentsVisibility::All,
                "{visibility:?} {id}"
            );
        }
        assert!(!shown("unknown-path"), "{visibility:?}");
    }
}

#[test]
fn should_match_linear_scan_with_collapsed_and_hidden_bodies() {
    let reviewed_hunk = || {
        let mut app = app();
        let key = app.diff_files[0].hunk_review_keys()[0].clone();
        app.session
            .get_file_mut(&PathBuf::from("src/lib.rs"))
            .unwrap()
            .toggle_hunk_reviewed(key);
        app
    };
    let frames = assert_parity(reviewed_hunk, "reviewed hunk");
    assert!(!frames.contains("body-context-new"));
    assert!(frames.contains("body-second-hunk-new"));

    let reviewed_file = |show_reviewed: bool| {
        let mut app = app();
        let hash = app.diff_files[0].content_hash;
        app.session
            .get_file_mut(&PathBuf::from("src/lib.rs"))
            .unwrap()
            .toggle_diff_reviewed(hash);
        app.file_filter.show_reviewed = show_reviewed;
        app
    };
    for show_reviewed in [true, false] {
        let frames = assert_parity(
            || reviewed_file(show_reviewed),
            &format!("reviewed file, show_reviewed={show_reviewed}"),
        );
        assert!(!frames.contains("body-new-first"));
        assert!(frames.contains("body-other-file"));
    }
}

#[test]
fn should_match_linear_scan_while_typing_a_comment_on_a_threaded_line() {
    for anchor in [(2, LineSide::Old), (2, LineSide::New)] {
        let frames = assert_parity(
            || {
                let mut app = app();
                app.input_mode = InputMode::Comment;
                app.comment_line = Some(anchor);
                app.comment_buffer = "typing".to_string();
                app.comment_cursor = app.comment_buffer.len();
                app
            },
            &format!("comment input at {anchor:?}"),
        );
        assert!(frames.contains("typing"), "{anchor:?}");
    }
}
