//! Differential tests: a windowed frame must match, cell for cell, the frame
//! rendered from the full lines.

use std::cell::Cell;
use std::path::{Path, PathBuf};

use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;

use super::*;
use crate::app::{App, DiffSource, DiffViewMode, ExpandDirection, GapId, InputMode, WrapStyle};
use crate::error::{Result as TuicrResult, TuicrError};
use crate::model::{DiffFile, DiffHunk, FileStatus, LineOrigin, ReviewSession, SessionDiffSource};
use crate::syntax::SyntaxHighlighter;
use crate::theme::Theme;
use crate::vcs::traits::{VcsBackend, VcsChangeStatus, VcsInfo, VcsType};

thread_local! {
    pub(super) static WINDOWING_OFF: Cell<bool> = const { Cell::new(false) };
}

const WIDTH: u16 = 100;
const HEIGHT: u16 = 24;

/// Long contents covering each way a column can differ from a byte.
fn samples() -> Vec<(&'static str, String)> {
    let fill = |unit: &str| unit.repeat(2 * MAX_HIGHLIGHT_LINE_BYTES / unit.len() + 1);
    vec![
        ("ascii-words", fill("let needle = value_1 + other(2); ")),
        ("ascii-solid", fill("abcdefghijklmnopqrstuvwxyz0123456789;")),
        ("tabs", fill("a\tneedle\t\tb ")),
        ("multibyte", fill("héllo wörld ñeedle needle — ")),
        ("cjk", fill("漢字テキストneedle中文字符 ")),
        ("cjk-solid", fill("漢字中文a")),
        ("combining", fill("e\u{301}a\u{308} needle \u{200b}x ")),
        ("emoji", fill("👩‍👩‍👧 needle 🇸🇪 ok ")),
        ("controls", fill("a\u{1}b\r needle ")),
    ]
}

fn line(origin: LineOrigin, content: &str, old: Option<u32>, new: Option<u32>) -> DiffLine {
    DiffLine {
        origin,
        content: content.to_string(),
        raw_content: None,
        old_lineno: old,
        new_lineno: new,
        highlighted_spans: None,
        stage: None,
    }
}

struct LongVcs {
    info: VcsInfo,
    context: String,
}

impl VcsBackend for LongVcs {
    fn info(&self) -> &VcsInfo {
        &self.info
    }
    fn get_working_tree_diff(&self, _: &SyntaxHighlighter) -> TuicrResult<Vec<DiffFile>> {
        Err(TuicrError::NoChanges)
    }
    fn fetch_context_lines(
        &self,
        _: &Path,
        _: FileStatus,
        _: Option<&str>,
        start: u32,
        end: u32,
    ) -> TuicrResult<Vec<DiffLine>> {
        Ok((start..=end)
            .map(|n| line(LineOrigin::Context, &self.context, Some(n), Some(n)))
            .collect())
    }
    fn get_change_status(&self) -> TuicrResult<VcsChangeStatus> {
        Ok(VcsChangeStatus {
            staged: false,
            unstaged: false,
        })
    }
    fn file_line_count(&self, _: &Path, _: FileStatus, _: Option<&str>) -> TuicrResult<u32> {
        Ok(8)
    }
}

/// One file: an expandable line above the hunk, then a context line, a changed
/// pair, a standalone addition and a short line, all but the last one long.
fn app_with(content: &str) -> App {
    let changed = content.replacen("needle", "noodle", 2);
    let changed = if changed == content {
        format!("{content} tail")
    } else {
        changed
    };
    let lines = vec![
        line(LineOrigin::Context, content, Some(2), Some(2)),
        line(LineOrigin::Deletion, content, Some(3), None),
        line(LineOrigin::Addition, &changed, None, Some(3)),
        line(LineOrigin::Addition, content, None, Some(4)),
        line(LineOrigin::Context, "short needle", Some(4), Some(5)),
    ];
    let hunks = vec![DiffHunk {
        header: "@@ -2,3 +2,4 @@".to_string(),
        lines,
        old_start: 2,
        old_count: 3,
        new_start: 2,
        new_count: 4,
    }];
    let content_hash = DiffFile::compute_content_hash(&hunks);
    let file = DiffFile {
        old_path: Some(PathBuf::from("app.min.js")),
        new_path: Some(PathBuf::from("app.min.js")),
        status: FileStatus::Modified,
        hunks,
        is_binary: false,
        is_too_large: false,
        is_unavailable: false,
        is_commit_message: false,
        content_hash,
    };
    let info = VcsInfo {
        root_path: PathBuf::from("/nonexistent/long-lines"),
        head_commit: "head".to_string(),
        branch_name: Some("main".to_string()),
        vcs_type: VcsType::File,
    };
    let session = ReviewSession::new(
        info.root_path.clone(),
        "head".to_string(),
        Some("main".to_string()),
        SessionDiffSource::WorkingTree,
    );
    let mut app = App::build(
        Box::new(LongVcs {
            info: info.clone(),
            context: content.to_string(),
        }),
        info,
        Theme::dark(),
        None,
        false,
        vec![file],
        session,
        DiffSource::WorkingTree,
        InputMode::Normal,
        Vec::new(),
        None,
        None,
    )
    .expect("build app");
    app.expand_gap(
        GapId {
            file_idx: 0,
            hunk_idx: 0,
        },
        ExpandDirection::Both,
        None,
    )
    .expect("expand gap");
    app
}

#[derive(PartialEq, Debug)]
struct Frame {
    buffer: Buffer,
    scroll_x: usize,
    max_content_width: usize,
    visible_line_count: usize,
    row_to_annotation: Vec<usize>,
}

fn draw(app: &mut App, scroll_x: usize, scroll_offset: usize, windowed: bool) -> Frame {
    WINDOWING_OFF.set(!windowed);
    app.diff_state.scroll_x = scroll_x;
    app.diff_state.scroll_offset = scroll_offset;
    let mut terminal = Terminal::new(TestBackend::new(WIDTH, HEIGHT)).unwrap();
    terminal
        .draw(|frame| crate::ui::render(frame, app))
        .unwrap();
    WINDOWING_OFF.set(false);
    Frame {
        buffer: terminal.backend().buffer().clone(),
        scroll_x: app.diff_state.scroll_x,
        max_content_width: app.diff_state.max_content_width,
        visible_line_count: app.diff_state.visible_line_count,
        row_to_annotation: app.diff_row_to_annotation.clone(),
    }
}

fn first_long_row(app: &App) -> usize {
    (0..app.line_annotations.len())
        .find(|idx| {
            matches!(
                app.line_annotations[*idx],
                crate::app::AnnotatedLine::ExpandedContext { .. }
            )
        })
        .expect("expanded row")
}

fn assert_same_frames(app: &mut App, label: &str, scrolls: &[usize]) {
    let top = first_long_row(app);
    // From the file header, and from each of the first long rows.
    for offset in [0, top, top + 2, top + 4] {
        for &scroll_x in scrolls {
            let full = draw(app, scroll_x, offset, false);
            let windowed = draw(app, scroll_x, offset, true);
            assert!(
                windowed == full,
                "{label}: offset {offset}, scroll_x {scroll_x}"
            );
        }
    }
}

fn each_case(mut check: impl FnMut(&mut App, &str)) {
    for (name, content) in samples() {
        for mode in [DiffViewMode::Unified, DiffViewMode::SideBySide] {
            let mut app = app_with(&content);
            app.diff_view_mode = mode;
            app.rebuild_annotations();
            check(&mut app, &format!("{name} {mode:?}"));
        }
    }
}

/// Offsets around the start, the middle, the line end and past it.
fn scrolls(content_cols: usize) -> Vec<usize> {
    let mid = content_cols / 2;
    let mut out = vec![0, 1, 2, 3, 5, 6, 7, 8, 9, 10, 11, 12, 13, 37, mid, mid + 1];
    out.extend((content_cols - 120..content_cols + 20).step_by(17));
    out.push(usize::MAX / 4);
    out
}

#[test]
fn should_draw_the_same_cells_when_panning_long_lines() {
    each_case(|app, label| {
        app.set_diff_wrap(false);
        let cols = app.diff_files[0].hunks[0].lines[0].content.width();
        assert_same_frames(app, label, &scrolls(cols));
    });
}

#[test]
fn should_draw_the_same_cells_when_wrapping_long_lines() {
    each_case(|app, label| {
        app.set_diff_wrap(true);
        for style in [WrapStyle::Gutter, WrapStyle::Flow] {
            app.wrap_style = style;
            assert_same_frames(app, &format!("{label} {style:?}"), &[0]);
        }
    });
}

#[test]
fn should_draw_the_same_search_highlights_on_long_lines() {
    // A literal, a regex, end and start anchors, a match far longer than the
    // window, and a repetitive one whose matches depend on where they start.
    for pattern in [
        "needle",
        "ne+d\\w+",
        "tail$",
        "^let",
        "needle.*needle",
        "aa",
    ] {
        each_case(|app, label| {
            app.search_buffer = pattern.to_string();
            app.search_in_diff_from_cursor();
            let cols = app.diff_files[0].hunks[0].lines[0].content.width();
            app.set_diff_wrap(false);
            assert_same_frames(app, &format!("{label} /{pattern}"), &[0, 9, cols / 2, cols]);
            app.set_diff_wrap(true);
            assert_same_frames(app, &format!("{label} /{pattern} wrapped"), &[0]);
        });
    }
}

#[test]
fn should_keep_graphemes_whole_when_search_matches_part_of_one() {
    // `#` is only the first char of the two-cell keycap `#\u{fe0f}\u{20e3}`.
    let content = "#\u{fe0f}\u{20e3}".repeat(MAX_HIGHLIGHT_LINE_BYTES / 7 + 100);
    for mode in [DiffViewMode::Unified, DiffViewMode::SideBySide] {
        let mut app = app_with(&content);
        app.diff_view_mode = mode;
        app.rebuild_annotations();
        app.search_buffer = "#".to_string();
        app.search_in_diff_from_cursor();
        let cols = content.width();
        app.set_diff_wrap(false);
        assert_same_frames(&mut app, &format!("keycap {mode:?}"), &scrolls(cols));
        app.set_diff_wrap(true);
        for style in [WrapStyle::Gutter, WrapStyle::Flow] {
            app.wrap_style = style;
            assert_same_frames(&mut app, &format!("keycap {mode:?} {style:?}"), &[0]);
        }
    }
}

#[test]
fn should_measure_a_long_wrapped_line_as_taller_than_the_viewport() {
    each_case(|app, label| {
        app.set_diff_wrap(true);
        draw(app, 0, 0, true);
        let viewport = app.diff_state.viewport_height;
        for idx in 0..app.line_annotations.len() {
            let windowed = crate::ui::row_height::annotation_row_height(app, idx);
            WINDOWING_OFF.set(true);
            let full = crate::ui::row_height::annotation_row_height(app, idx);
            WINDOWING_OFF.set(false);
            if full <= viewport {
                assert_eq!(windowed, full, "{label}: row {idx}");
            } else {
                assert!(windowed > viewport, "{label}: row {idx}: {windowed}");
            }
        }
    });
}

#[test]
fn should_build_a_window_no_larger_than_the_viewport_needs() {
    let content = "word ".repeat(200_000);
    let source = line(LineOrigin::Addition, &content, None, Some(1));
    for scroll_x in [0, 500_000, content.len(), usize::MAX / 4] {
        let visible = Visible::new(Panner::Unified, false, scroll_x, 200, 50);
        let window = LineWindow::new(&source, visible);
        assert!(window.line.content.len() <= 200 + 4 * MARGIN_COLS);
        assert_eq!(window.line.content.len() + window.cut.total, content.len());
    }
    let window = LineWindow::new(&source, Visible::new(Panner::Unified, true, 0, 200, 50));
    assert!(window.line.content.len() <= 200 * (50 + MARGIN_ROWS) + 8);
}

#[test]
fn should_leave_huge_modified_lines_uncoloured_and_draw_only_a_window_of_them() {
    for bytes in [1 << 20, 4 << 20] {
        let content = "var needle=1;".repeat(bytes / 13);
        for mode in [DiffViewMode::Unified, DiffViewMode::SideBySide] {
            let mut app = app_with(&content);
            app.diff_view_mode = mode;
            app.rebuild_annotations();
            app.color_visible_hunks(HEIGHT as usize);
            let lines = &app.diff_files[0].hunks[0].lines;
            assert!(lines[1].highlighted_spans.is_none());
            assert!(lines[2].highlighted_spans.is_none());
            assert!(lines[4].highlighted_spans.is_some());
            let frame = draw(&mut app, 0, 0, true);
            assert!(frame.max_content_width >= content.len());
            let end = draw(&mut app, usize::MAX / 4, 0, true);
            assert!(end.scroll_x > content.len() - WIDTH as usize);
        }
    }
}
