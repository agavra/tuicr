use ratatui::{
    Frame,
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
};

use crate::app::{
    AnnotatedLine, App, DiffViewMode, ExpandDirection, FocusedPanel, GAP_EXPAND_BATCH, GapId,
    GapStub, GapStubs, VisualSelection,
};
use crate::model::{
    Comment, DiffFile, DiffHunk, DiffLine, FileStatus, LineOrigin, LineSide, StageState,
};
use crate::theme::Theme;
use crate::ui::comment_panel;
use crate::ui::diff_side_by_side::render_side_by_side_diff;
use crate::ui::diff_unified::render_unified_diff;
use crate::ui::scroll_position::{diff_position, render_border_position};
use crate::ui::styles;
use crate::ui::text_utils::{col_of_char, truncate_path_smart};
use crate::vcs::{eof_gap_after_hunk, gap_before_hunk};
use unicode_width::UnicodeWidthStr;

/// Static header rule used for file/section headers; avoids `"═".repeat(40)` per frame.
pub(super) const HEADER_RULE: &str = "════════════════════════════════════════";

/// Shared text before `HEADER_RULE` for the synthetic review-comments banner.
pub(super) const REVIEW_COMMENTS_HEADER_PREFIX: &str = "═══ Review Comments ";

/// Banner shown in single-file view when the focused file is marked reviewed.
/// Shared by both renderers and by `row_height` so the rendered row and its
/// measured height cannot drift apart.
pub(super) const REVIEWED_BANNER_TEXT: &str = "  Marked reviewed -- r to re-open";

/// Text portion of a per-file section header, without the trailing
/// `HEADER_RULE`. Callers concatenate `HEADER_RULE` themselves so the rule
/// can be styled as a separate span (both renderers) or absorbed into a
/// single width computation (`row_height`).
pub(super) fn file_header_prefix_text(app: &App, file_idx: usize, file: &DiffFile) -> String {
    let path = file.display_path();
    let is_reviewed = app.session.is_diff_reviewed(file);
    let review_mark = if is_reviewed { "✓ " } else { "" };
    // Shown whether or not the body is collapsed: once a generated file is
    // expanded the label is the only thing left saying why it was hidden.
    let generated_mark = if app.is_generated_file(path) {
        " [generated]"
    } else {
        ""
    };
    // A collapsed body hides its comments and remote threads, so the header
    // is the only place left to say they exist.
    let comment_mark = match app.collapsed_file_comment_count(file_idx) {
        0 => String::new(),
        1 => " \u{00b7} 1 comment".to_string(),
        n => format!(" \u{00b7} {n} comments"),
    };
    if file.is_commit_message || app.is_pristine_mode {
        format!(
            "═══ {}{}{}{} ",
            review_mark,
            path.display(),
            generated_mark,
            comment_mark
        )
    } else {
        format!(
            "═══ {}{} [{}]{}{} ",
            review_mark,
            path.display(),
            file.status.as_char(),
            generated_mark,
            comment_mark
        )
    }
}

/// Styled body text of the gap `expand (N lines)` row. Callers prepend a
/// two-cell cursor indicator.
pub(super) fn expander_body_text(direction: ExpandDirection, remaining: usize) -> String {
    let arrow = match direction {
        ExpandDirection::Down => "↓",
        ExpandDirection::Up => "↑",
        ExpandDirection::Both => "↕",
    };
    let count = remaining.min(GAP_EXPAND_BATCH);
    format!("       ... {arrow} expand ({count} lines) ...")
}

/// Styled body text of the `N lines hidden` row.
pub(super) fn hidden_lines_body_text(count: usize) -> String {
    format!("       ... {count} lines hidden ...")
}

/// Number the unified gutter shows for a diff line: the new side for additions
/// and context, the old side for deletions, mapped to the cursor distance under
/// relative numbering. `None` for commit-message prose and absent sides. Pair
/// with [`line_number_cell`], as side-by-side does with its own sides.
pub(super) fn unified_display_lineno(
    dl: &DiffLine,
    relative_line_numbers: bool,
    line_idx: usize,
    current_line_idx: usize,
    is_commit_message: bool,
) -> Option<u32> {
    if is_commit_message {
        return None;
    }
    if relative_line_numbers {
        return dl
            .new_lineno
            .or(dl.old_lineno)
            .map(|line| relative_line_number(line, line_idx, current_line_idx));
    }
    match dl.origin {
        LineOrigin::Addition => dl.new_lineno,
        LineOrigin::Deletion => dl.old_lineno,
        LineOrigin::Context => dl.new_lineno.or(dl.old_lineno),
    }
}

/// Line-number gutter cell for both layouts: the number right-aligned to `lw`
/// (blank when absent), then the one-cell stage marker ([`stage_cell`]).
pub(super) fn line_number_cell(lineno: Option<u32>, lw: usize, stage: char) -> String {
    match lineno {
        Some(n) => format!("{n:>lw$}{stage}"),
        None => format!("{:lw$}{stage}", ""),
    }
}

/// Gutter number for `source_line` under relative numbering: the rendered-row
/// distance from the cursor, except on the cursor row itself, which keeps its
/// source line number (Vim's `number` + `relativenumber`).
pub(super) fn relative_line_number(
    source_line: u32,
    line_idx: usize,
    current_line_idx: usize,
) -> u32 {
    if line_idx == current_line_idx {
        source_line
    } else {
        line_idx.abs_diff(current_line_idx) as u32
    }
}

pub(super) fn relative_line_number_field(
    source_line: Option<u32>,
    line_idx: usize,
    current_line_idx: usize,
    lw: usize,
) -> String {
    source_line
        .map(|line| {
            let n = relative_line_number(line, line_idx, current_line_idx);
            format!("{n:>lw$} ")
        })
        .unwrap_or_else(|| " ".repeat(lw + 1))
}

#[cfg(test)]
mod relative_line_number_tests {
    use super::{line_number_cell, relative_line_number_field, unified_display_lineno};
    use crate::model::{DiffLine, LineOrigin};

    fn line(origin: LineOrigin, old: Option<u32>, new: Option<u32>) -> DiffLine {
        DiffLine {
            origin,
            content: String::new(),
            old_lineno: old,
            new_lineno: new,
            raw_content: None,
            highlighted_spans: None,
            stage: None,
        }
    }

    #[test]
    fn uses_rendered_row_distance_and_preserves_missing_sides() {
        assert_eq!(relative_line_number_field(Some(100), 14, 10, 3), "  4 ");
        assert_eq!(relative_line_number_field(Some(100), 6, 10, 3), "  4 ");
        assert_eq!(relative_line_number_field(None, 14, 10, 3), "    ");
    }

    #[test]
    fn cursor_row_shows_its_source_line_number() {
        assert_eq!(relative_line_number_field(Some(100), 10, 10, 3), "100 ");
        assert_eq!(relative_line_number_field(None, 10, 10, 3), "    ");
    }

    #[test]
    fn unified_cursor_row_matches_absolute_numbering() {
        let cases = [
            line(LineOrigin::Addition, None, Some(52)),
            line(LineOrigin::Deletion, Some(42), None),
            line(LineOrigin::Context, Some(41), Some(51)),
        ];
        for dl in cases {
            assert_eq!(
                unified_display_lineno(&dl, true, 7, 7, false),
                unified_display_lineno(&dl, false, 7, 7, false),
                "{:?}",
                dl.origin
            );
            assert_eq!(unified_display_lineno(&dl, true, 9, 7, false), Some(2));
        }
    }

    #[test]
    fn line_number_cell_pads_the_number_and_appends_the_stage_marker() {
        assert_eq!(line_number_cell(Some(42), 3, '●'), " 42●");
        assert_eq!(line_number_cell(Some(1234), 3, '○'), "1234○");
        assert_eq!(line_number_cell(None, 3, ' '), "    ");
    }

    #[test]
    fn commit_message_rows_have_no_unified_number() {
        let dl = line(LineOrigin::Addition, None, Some(3));
        assert_eq!(unified_display_lineno(&dl, false, 0, 0, true), None);
        assert_eq!(unified_display_lineno(&dl, true, 0, 0, true), None);
    }
}

/// Gutter cell after the line number: `●` staged, `○` unstaged, else blank.
pub(super) fn stage_cell(dl: &DiffLine) -> char {
    match dl.stage {
        Some(StageState::Staged) => '●',
        Some(StageState::Unstaged) => '○',
        None => ' ',
    }
}

/// Single-cell origin marker for a unified diff line (`▌` for add/del,
/// space for context). Callers append a trailing space of their own.
pub(super) fn unified_line_origin_marker(dl: &DiffLine) -> &'static str {
    match dl.origin {
        LineOrigin::Addition | LineOrigin::Deletion => "▌",
        LineOrigin::Context => " ",
    }
}

/// Next visible file after `app.diff_state.current_file_idx` in `app.diff_files`,
/// skipping files hidden by the active file-tree filter.
pub(super) fn next_visible_file_path(app: &App) -> Option<String> {
    app.diff_files
        .get(app.diff_state.current_file_idx + 1..)?
        .iter()
        .find(|f| app.file_passes_filter(f))
        .map(|f| f.display_path().display().to_string())
}

/// Body text of the `Spacing` inter-file row in unified single-file view —
/// a hint naming the key that moves into the next file. Where the terminal
/// reports key releases, `j`/Down walks on after a release, so the hint is
/// `↓`. Elsewhere `j` stops at the file's last line and only `}` moves on.
/// Callers prepend the one-cell cursor indicator. Multi-file view and
/// side-by-side always emit a bare indicator instead, so this builder is only
/// used by the unified single-file branch (and by `row_height` mirroring it).
pub(super) fn spacing_next_file_hint_text(
    next_path: &str,
    supports_keyboard_enhancement: bool,
) -> String {
    let key = if supports_keyboard_enhancement {
        '\u{2193}'
    } else {
        '}'
    };
    format!("  {key}  {next_path}")
}

/// Label text for a `BinaryOrEmpty` row (unified & SBS both render this
/// verbatim after the two-cell cursor indicator). Empty string means the
/// file has displayable hunks.
pub(super) fn binary_or_empty_label(file: &DiffFile) -> &'static str {
    if file.is_too_large {
        "(file too large to display)"
    } else if file.is_binary {
        "(binary file)"
    } else if file.is_unavailable {
        "(diff unavailable)"
    } else if file.hunks.is_empty() {
        "(no changes)"
    } else {
        ""
    }
}

/// Line-number gutter field for an expanded-context row (uses new-side
/// numbers only).
pub(super) fn expanded_context_lineno_field(
    dl: &DiffLine,
    lw: usize,
    relative_line_numbers: bool,
    line_idx: usize,
    current_line_idx: usize,
) -> String {
    if relative_line_numbers {
        return relative_line_number_field(dl.new_lineno, line_idx, current_line_idx, lw);
    }
    dl.new_lineno
        .map(|n| format!("{n:>lw$} "))
        .unwrap_or_else(|| " ".repeat(lw + 1))
}

/// Shared empty map so we can borrow `line_comments` without cloning per file per frame.
pub(super) static EMPTY_LINE_COMMENTS: std::sync::LazyLock<
    std::collections::HashMap<u32, Vec<Comment>>,
> = std::sync::LazyLock::new(std::collections::HashMap::new);

/// Compute the half-open `line_idx` range whose diff-line spans must be fully
/// built this frame. Outside this range the hot loops push `Line::default()`
/// placeholders so the bulk of per-line allocations are skipped.
///
/// In Comment mode the scroll offset may still be adjusted after building (to
/// keep the inline input box visible), so fall back to building everything.
pub(super) fn diff_visible_range(app: &App, inner: Rect) -> (usize, usize) {
    if app.input_mode == crate::app::InputMode::Comment {
        (0, usize::MAX)
    } else {
        let start = app.diff_state.scroll_offset;
        (start, start.saturating_add(inner.height as usize))
    }
}

pub(super) fn render_diff_view(frame: &mut Frame, app: &mut App, area: Rect) {
    let offset_before_render = app.diff_state.scroll_offset;
    render_diff_view_once(frame, app, area);
    if app.diff_state.scroll_offset == offset_before_render {
        return;
    }
    app.color_visible_hunks(frame.area().height as usize);
    render_diff_view_once(frame, app, area);
}

fn render_diff_view_once(frame: &mut Frame, app: &mut App, area: Rect) {
    match app.diff_view_mode {
        DiffViewMode::Unified => render_unified_diff(frame, app, area),
        DiffViewMode::SideBySide => render_side_by_side_diff(frame, app, area),
    }
    render_empty_review_placeholder(frame, app, area);
    if !app.hide_diff_frame() {
        render_border_position(
            frame,
            area,
            diff_position(app),
            styles::border_style(&app.theme, app.focused_panel == FocusedPanel::Diff),
            0,
        );
    }
}

/// Draws the dimmed "No staged changes" line centred in an empty staged or
/// unstaged review, after either renderer has drawn the (empty) pane. The
/// message bar only holds its copy for a few seconds; this one stays for as
/// long as the review is empty.
fn render_empty_review_placeholder(frame: &mut Frame, app: &App, area: Rect) {
    let Some(text) = app.empty_review_placeholder() else {
        return;
    };
    if !app.line_annotations.is_empty() || app.input_mode == crate::app::InputMode::Comment {
        return;
    }
    // Inside the pane's border, on its middle row.
    if area.width <= 2 || area.height <= 2 {
        return;
    }
    let row = Rect {
        x: area.x + 1,
        y: area.y + area.height / 2,
        width: area.width - 2,
        height: 1,
    };
    frame.render_widget(
        ratatui::widgets::Paragraph::new(Line::from(Span::styled(
            text,
            styles::dim_style(&app.theme),
        )))
        .alignment(ratatui::layout::Alignment::Center),
        row,
    );
}

/// Build the diff view's left title: ` <path> ` when a file is in view, or
/// ` Overview ` in overview mode. Long paths are prefix-truncated so the
/// most-informative tail (closest to the filename) survives.
pub(super) fn diff_title(app: &App, area_width: u16) -> String {
    if crate::ui::pr_info_panel::is_cursor_in_issue_comments(app) {
        return " PR Comments ".to_string();
    }
    if crate::ui::pr_info_panel::is_cursor_in_pr_info(app) {
        return " PR Description ".to_string();
    }
    if app.is_cursor_in_overview() || app.current_file_path().is_none() {
        return " Overview ".to_string();
    }
    let path = app
        .current_file_path()
        .map(|p| p.display().to_string())
        .unwrap_or_default();

    // Reserve room for the title's own spacing (` <path> `), the stats title
    // on the right, and the two corner glyphs. We deliberately under-reserve
    // — the precise stats width depends on the file's add/del counts, so the
    // worst case is a few-char overshoot that ratatui will truncate cleanly.
    let stats_reserve = 16; // ` +DDDD -DDDD ` plus padding
    let chrome_reserve = 4; // corners + leading/trailing space around title
    let max_path_width = (area_width as usize)
        .saturating_sub(stats_reserve + chrome_reserve)
        .max(8);

    format!(" {} ", truncate_path_smart(&path, max_path_width))
}

/// Build a right-aligned title showing diff stats for the current scope.
/// In overview: total stats across all files. In a file: that file's stats.
pub(super) fn diff_stat_title(app: &App) -> Line<'static> {
    let (additions, deletions) = if app.is_cursor_in_overview() || app.current_file_path().is_none()
    {
        let (_, a, d) = app.diff_stat();
        (a, d)
    } else {
        app.diff_files[app.diff_state.current_file_idx].stat()
    };

    let theme = &app.theme;
    Line::from(vec![
        Span::styled(
            format!(" +{additions}"),
            Style::default().fg(theme.diff_add),
        ),
        Span::raw(" "),
        Span::styled(
            format!("-{deletions} "),
            Style::default().fg(theme.diff_del),
        ),
    ])
}

pub(super) fn cursor_indicator(line_idx: usize, current_line_idx: usize) -> &'static str {
    if line_idx == current_line_idx {
        "▶"
    } else {
        " "
    }
}

/// Render the remote threads of `file` that have no row in any hunk (see
/// `App::remote_threads_outside_hunks`). Both renderers call this right
/// after the file-level comments, matching where `rebuild_annotations`
/// emits their rows. No comment bar is drawn: there is no diff row above
/// the box to connect to; the box header carries the `L<n>` label instead.
pub(super) fn render_remote_threads_outside_hunks(
    lines: &mut Vec<Line<'_>>,
    line_idx: &mut usize,
    current_line_idx: usize,
    app: &App,
    file: &DiffFile,
) {
    let visibility = app.session.remote_comments_visibility;
    for thread_idx in app.remote_threads_outside_hunks(file) {
        let thread = &app.forge_review_threads[thread_idx];
        let Some(muted) = visibility.render_decision(thread) else {
            continue;
        };
        for mut comment_line in
            comment_panel::format_remote_thread_lines(&app.theme, thread, muted, app.forge_kind())
        {
            let indicator = cursor_indicator(*line_idx, current_line_idx);
            comment_line.spans.insert(
                0,
                Span::styled(indicator, styles::current_line_indicator_style(&app.theme)),
            );
            lines.push(comment_line);
            *line_idx += 1;
        }
    }
}

/// Get cursor indicator with spacing (two characters for line prefixes)
pub(super) fn cursor_indicator_spaced(line_idx: usize, current_line_idx: usize) -> &'static str {
    if line_idx == current_line_idx {
        "▶ "
    } else {
        "  "
    }
}

pub(super) fn hunk_header_text_and_style(
    theme: &Theme,
    hunk: &DiffHunk,
    is_hunk_reviewed: bool,
) -> (String, Style) {
    if is_hunk_reviewed {
        (format!("✓ {}", hunk.header), styles::reviewed_style(theme))
    } else {
        (
            hunk.header.to_string(),
            styles::diff_hunk_header_style(theme),
        )
    }
}

/// Render an expander line with direction arrow
pub(super) fn render_expander_line(
    lines: &mut Vec<Line<'_>>,
    line_idx: &mut usize,
    current_line_idx: usize,
    direction: ExpandDirection,
    remaining: usize,
    theme: &Theme,
) {
    let indicator = cursor_indicator_spaced(*line_idx, current_line_idx);
    lines.push(Line::from(vec![
        Span::styled(indicator, styles::current_line_indicator_style(theme)),
        Span::styled(
            expander_body_text(direction, remaining),
            styles::dim_style(theme),
        ),
    ]));
    *line_idx += 1;
}

/// Render a "N lines hidden" informational line
pub(super) fn render_hidden_lines(
    lines: &mut Vec<Line<'_>>,
    line_idx: &mut usize,
    current_line_idx: usize,
    count: usize,
    theme: &Theme,
) {
    let indicator = cursor_indicator_spaced(*line_idx, current_line_idx);
    lines.push(Line::from(vec![
        Span::styled(indicator, styles::current_line_indicator_style(theme)),
        Span::styled(hidden_lines_body_text(count), styles::dim_style(theme)),
    ]));
    *line_idx += 1;
}

pub(super) fn comment_type_presentation(
    app: &App,
    comment_type: &crate::model::CommentType,
) -> comment_panel::CommentTypePresentation {
    comment_panel::CommentTypePresentation {
        label: app.comment_type_label(comment_type),
        color: app.comment_type_color(comment_type),
    }
}

/// Adjust scroll_offset so the comment input box is visible in the viewport.
///
/// The input box is rendered inline in the diff view, so without this
/// adjustment it can end up below (or above) the visible area when a
/// comment is started near the viewport edge or when typing a multi-line
/// comment grows the box past the bottom. If the box is taller than the
/// viewport we fall back to keeping just the text cursor line visible.
pub(super) fn scroll_comment_input_into_view(
    scroll_offset: &mut usize,
    box_range: Option<(usize, usize)>,
    cursor_line: Option<usize>,
    viewport_height: usize,
    total_lines: usize,
    row_height: impl Fn(usize) -> usize,
) {
    let Some((box_start, box_end)) = box_range else {
        return;
    };
    if viewport_height == 0 {
        return;
    }

    let topmost_offset_showing = |last: usize| {
        let mut offset = last;
        let mut rows = row_height(last).max(1);
        while offset > 0 {
            let rows_of_line_above = row_height(offset - 1).max(1);
            if rows + rows_of_line_above > viewport_height {
                break;
            }
            rows += rows_of_line_above;
            offset -= 1;
        }
        offset
    };

    let offset_showing_box_end = topmost_offset_showing(box_end);
    let box_fits_in_viewport = offset_showing_box_end <= box_start;

    let offsets_keeping_the_input_visible = if box_fits_in_viewport {
        Some((offset_showing_box_end, box_start))
    } else {
        cursor_line.map(|cursor| (topmost_offset_showing(cursor), cursor))
    };

    if let Some((topmost, bottommost)) = offsets_keeping_the_input_visible {
        *scroll_offset = (*scroll_offset).clamp(topmost, bottommost);
    }

    // Clamp so we never scroll past the last line. This must match
    // `App::max_scroll_offset`, which allows empty space below the content:
    // clamping to `total_lines - viewport_height` instead would undo a `zz`
    // centering near EOF every frame the input box is rendered.
    let max_scroll = total_lines.saturating_sub(1);
    if *scroll_offset > max_scroll {
        *scroll_offset = max_scroll;
    }
}

/// Populates `out` with the visual-row -> annotation-index map for the diff
/// viewport and returns how many logical lines fit. Reuses the buffer's
/// capacity to avoid per-frame allocations.
pub(super) fn populate_row_to_annotation(
    out: &mut Vec<usize>,
    row_heights: &[usize],
    viewport_width: usize,
    viewport_height: usize,
    wrap: bool,
    scroll_offset: usize,
) -> usize {
    out.clear();
    out.reserve(viewport_height);
    if wrap && viewport_width > 0 {
        let mut visual_rows_used = 0;
        let mut logical_lines_visible = 0;
        for (i, &rows_for_line) in row_heights.iter().enumerate() {
            if visual_rows_used + rows_for_line > viewport_height {
                // The partly visible line is still drawn: map its rows too.
                out.resize(viewport_height, scroll_offset + i);
                break;
            }
            for _ in 0..rows_for_line {
                out.push(scroll_offset + i);
            }
            visual_rows_used += rows_for_line;
            logical_lines_visible += 1;
        }
        logical_lines_visible.max(1)
    } else {
        for i in 0..row_heights.len().min(viewport_height) {
            out.push(scroll_offset + i);
        }
        viewport_height
    }
}

struct OverlayPaint {
    sel: VisualSelection,
    geom: crate::app::PaneGeom,
    inner_left: u16,
    inner_right: u16,
    style: Style,
}

pub(super) fn paint_visual_selection_overlay(
    frame: &mut Frame,
    inner: Rect,
    app: &App,
    sel: VisualSelection,
    theme: &Theme,
) {
    let (start, end) = sel.ordered();
    let paint = OverlayPaint {
        sel,
        geom: app.pane_geometry(inner, sel.anchor.side),
        inner_left: inner.x,
        inner_right: inner.x + inner.width.saturating_sub(1),
        style: styles::visual_selection_style(theme),
    };

    let mut current: Option<(usize, u16, u16)> = None;
    for rel in 0..app.diff_row_to_annotation.len() {
        let ann_idx = app.diff_row_to_annotation[rel];
        if ann_idx < start.annotation_idx {
            continue;
        }
        if ann_idx > end.annotation_idx {
            break;
        }
        let row = inner.y + rel as u16;
        match current {
            Some((cur, first, _)) if cur == ann_idx => {
                current = Some((cur, first, row));
            }
            _ => {
                if let Some(group) = current.take() {
                    paint_annotation_group(frame, app, group, &paint);
                }
                current = Some((ann_idx, row, row));
            }
        }
    }
    if let Some(group) = current.take() {
        paint_annotation_group(frame, app, group, &paint);
    }
}

fn paint_annotation_group(
    frame: &mut Frame,
    app: &App,
    group: (usize, u16, u16),
    paint: &OverlayPaint,
) {
    let (ann_idx, first_row, last_row) = group;
    // Commit-message SBS rows are full-width prose: use per-row full-pane
    // geometry so selection covers wrapped continuation rows and panned text.
    let sbs_cm_inner = if app.sbs_commit_message_at(ann_idx) {
        app.diff_inner_area
    } else {
        None
    };
    let geom = match sbs_cm_inner {
        Some(inner) => app.sbs_commit_message_row_geometry(inner, 0),
        None => paint.geom,
    };
    if geom.content_width == 0 && sbs_cm_inner.is_none() {
        return;
    }

    let side = paint.sel.anchor.side;
    let group_height = (last_row - first_row) as usize + 1;

    let Some(content) = app.content_for_side(ann_idx, side) else {
        // A side-by-side row can be empty on the selection's side; nothing
        // there to tint.
        if matches!(
            app.line_annotations.get(ann_idx),
            Some(AnnotatedLine::SideBySideLine { .. })
        ) {
            return;
        }
        // Headers and other non-content rows aren't bound by the pane
        // gutter; tint the full inner width.
        for which_row in 0..group_height {
            let rect = Rect {
                x: paint.inner_left,
                y: first_row + which_row as u16,
                width: paint.inner_right - paint.inner_left + 1,
                height: 1,
            };
            frame.buffer_mut().set_style(rect, paint.style);
        }
        return;
    };

    let total_chars = content.chars().count();
    let (lo, hi) = paint.sel.char_range(ann_idx, total_chars);
    if hi <= lo {
        return;
    }

    let row_ranges = match sbs_cm_inner {
        Some(inner) => app.sbs_commit_message_row_ranges(content, inner.width as usize),
        None => app.content_row_char_ranges(content, geom.content_width),
    };
    for which_row in 0..group_height {
        let row_geom = match sbs_cm_inner {
            Some(inner) => app.sbs_commit_message_row_geometry(inner, which_row),
            None => geom,
        };
        if row_geom.content_width == 0 {
            continue;
        }
        let pane_last_col = row_geom
            .content_x_end
            .saturating_sub(1)
            .min(paint.inner_right);
        let (row_char_start, row_char_end) = row_ranges
            .get(which_row)
            .copied()
            .unwrap_or((total_chars, total_chars));
        let isect_lo = lo.max(row_char_start);
        let isect_hi = hi.min(row_char_end);
        if isect_hi <= isect_lo {
            continue;
        }
        let col_lo_off = col_of_char(content, row_char_start, isect_lo) as u16;
        let col_hi_off = col_of_char(content, row_char_start, isect_hi) as u16;
        let col_lo = (row_geom.content_x_start + col_lo_off).min(pane_last_col);
        let col_hi_excl = row_geom.content_x_start + col_hi_off;
        if col_hi_excl == 0 {
            continue;
        }
        let col_hi = col_hi_excl.saturating_sub(1).min(pane_last_col);
        if col_lo > col_hi {
            continue;
        }
        let rect = Rect {
            x: col_lo,
            y: first_row + which_row as u16,
            width: col_hi - col_lo + 1,
            height: 1,
        };
        frame.buffer_mut().set_style(rect, paint.style);
    }
}

pub(super) fn is_line_highlighted(app: &App, viewport_idx: usize) -> bool {
    if !app.cursor_line_highlight {
        return false;
    }

    let abs_idx = viewport_idx + app.diff_state.scroll_offset;

    // Cursor line
    if abs_idx == app.diff_state.cursor_line {
        return true;
    }

    // Carryover from V → c: keep the comment-input box lit. The visual
    // selection itself paints via the cell-precise overlay.
    let Some((range, sel_side)) = app.comment_line_range else {
        return false;
    };

    // Adjust the annotation index to account for the comment input box, which
    // may have a different line count than what line_annotations expects.
    let annotation_idx =
        if let Some((box_start, box_len, replaced)) = app.comment_input_annotation_offset {
            if abs_idx < box_start {
                abs_idx
            } else if abs_idx < box_start + box_len {
                // Inside the comment input box - only highlight the portion that
                // maps to annotation entries being replaced (edited comment lines)
                let offset_in_box = abs_idx - box_start;
                if offset_in_box < replaced {
                    box_start + offset_in_box
                } else {
                    return false;
                }
            } else {
                // After the box: shift by the difference between rendered and annotation counts
                // box_len > replaced: input box added extra lines → shift back
                // box_len < replaced: input box is shorter → shift forward
                abs_idx + replaced - box_len
            }
        } else {
            abs_idx
        };

    let Some(annotation) = app.line_annotations.get(annotation_idx) else {
        return false;
    };
    let (file_idx, lineno) = match annotation {
        AnnotatedLine::DiffLine {
            file_idx,
            old_lineno,
            new_lineno,
            ..
        }
        | AnnotatedLine::SideBySideLine {
            file_idx,
            old_lineno,
            new_lineno,
            ..
        } => {
            let ln = match sel_side {
                LineSide::New => *new_lineno,
                LineSide::Old => *old_lineno,
            };
            (*file_idx, ln)
        }
        _ => return false,
    };
    file_idx == app.diff_state.current_file_idx && lineno.is_some_and(|ln| range.contains(ln))
}

pub(super) fn unified_line_bg_style(line: &Line, theme: &Theme) -> Option<Style> {
    let prefix_span = line.spans.get(2)?;
    // Only diff add/del rows get a solid row background. The prefix span's
    // first glyph is the one-cell diff marker (`▌`) on those rows; comment
    // boxes, section headers and the review header can share the span's fg
    // (e.g. `comment_issue` == `diff_del`) but never start with `▌`.
    if !prefix_span.content.starts_with('▌') {
        return None;
    }
    let default_bg = match prefix_span.style.fg {
        Some(fg) if fg == theme.diff_add => theme.diff_add_bg,
        Some(fg) if fg == theme.diff_del => theme.diff_del_bg,
        _ => return None,
    };

    let bg = line
        .spans
        .last()
        .and_then(|span| span.style.bg)
        .unwrap_or(default_bg);

    Some(Style::default().bg(bg))
}

/// Paint the cursor-line background across visible logical lines, expanding
/// each highlighted line to cover all of its wrapped visual rows. Shared by
/// unified and side-by-side views so they can't drift out of sync — mismatched
/// logical/visual indexing was the exact bug this helper prevents.
pub(super) fn paint_cursor_line_highlight(
    frame: &mut Frame,
    inner: Rect,
    visible_lines_unscrolled: &[Line],
    row_heights: &[usize],
    app: &App,
) {
    if !app.cursor_line_highlight {
        return;
    }
    let preserve_bg = app
        .search_paint_at(app.diff_state.cursor_line)
        .map(|_| app.theme.search_match_bg);
    let cursor_style = Style::default().bg(app.theme.cursor_line_bg);
    let buf = frame.buffer_mut();
    for_each_styled_row(
        inner,
        visible_lines_unscrolled,
        row_heights,
        |idx, _line| is_line_highlighted(app, idx).then_some(cursor_style),
        |row_rect, row_style| match preserve_bg {
            None => buf.set_style(row_rect, row_style),
            Some(keep) => {
                for y in row_rect.top()..row_rect.bottom() {
                    for x in row_rect.left()..row_rect.right() {
                        let cell = &mut buf[(x, y)];
                        if cell.bg != keep {
                            cell.set_style(row_style);
                        }
                    }
                }
            }
        },
    );
}

pub(super) fn paint_unified_diff_rows_with<F>(
    frame: &mut Frame,
    inner: Rect,
    visible_lines_unscrolled: &[Line],
    row_heights: &[usize],
    style_for: F,
) where
    F: Fn(usize, &Line) -> Option<Style>,
{
    for_each_styled_row(
        inner,
        visible_lines_unscrolled,
        row_heights,
        style_for,
        |row_rect, row_style| frame.buffer_mut().set_style(row_rect, row_style),
    );
}

fn for_each_styled_row<F, P>(
    inner: Rect,
    visible_lines_unscrolled: &[Line],
    row_heights: &[usize],
    style_for: F,
    mut paint: P,
) where
    F: Fn(usize, &Line) -> Option<Style>,
    P: FnMut(Rect, Style),
{
    let mut visual_row: usize = 0;

    for (idx, line) in visible_lines_unscrolled.iter().enumerate() {
        if visual_row >= inner.height as usize {
            break;
        }

        let rows_for_line = visual_rows_for_line(row_heights, idx);

        if let Some(row_style) = style_for(idx, line) {
            for _ in 0..rows_for_line {
                if visual_row >= inner.height as usize {
                    break;
                }
                let row_rect = Rect {
                    x: inner.x,
                    y: inner.y + visual_row as u16,
                    width: inner.width,
                    height: 1,
                };
                paint(row_rect, row_style);
                visual_row += 1;
            }
        } else {
            visual_row += rows_for_line;
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum CommentBoxRow {
    Top,
    Divider,
    Middle,
    Bottom,
}

/// Detect whether a logical diff line is part of an inline comment box and,
/// if so, which row of the box (top border, reply divider, content, or
/// bottom border). Inspected on unscrolled lines so we match the original
/// border-prefix span before any horizontal-scroll trimming.
///
/// Both `╭` (no line range) and `├` (line range present, bar joins from
/// above) appear at the prefix's corner slot; reply dividers in remote
/// threads also use `├`. We disambiguate Divider from Top by looking at the
/// next span's content — replies start with `↳`.
pub(super) fn comment_box_row(line: &Line) -> Option<CommentBoxRow> {
    let prefix = line.spans.get(1)?.content.as_ref();
    if !prefix.starts_with("    ") {
        return None;
    }
    let glyph = prefix.trim_start_matches(' ');
    if glyph.starts_with('╭') {
        Some(CommentBoxRow::Top)
    } else if glyph.starts_with('├') {
        let next = line.spans.get(2).map(|s| s.content.as_ref()).unwrap_or("");
        if next.starts_with("↳") {
            Some(CommentBoxRow::Divider)
        } else {
            Some(CommentBoxRow::Top)
        }
    } else if glyph.starts_with('│') {
        Some(CommentBoxRow::Middle)
    } else if glyph.starts_with('╰') {
        Some(CommentBoxRow::Bottom)
    } else {
        None
    }
}

/// Shift a formatted comment-box line right by `extra` spaces so its `├`/`│`/`╰`
/// connector aligns with the dynamic gutter column when `lineno_width > 4`,
/// trimming `extra` trailing `─` rule characters from border lines so total
/// width stays within the viewport without narrowing body text wrapping (which
/// must remain identical to `App::comment_display_lines`).
/// Must be called BEFORE inserting the 1-column cursor indicator at `spans[0]`.
pub(super) fn indent_comment_box_line(line: &mut Line<'_>, extra: usize) {
    if extra == 0 {
        return;
    }
    if let Some(first) = line.spans.first_mut() {
        let mut s = " ".repeat(extra);
        s.push_str(first.content.as_ref());
        first.content = std::borrow::Cow::Owned(s);
    }
    if let Some(last) = line.spans.last_mut()
        && last.content.ends_with('─')
    {
        let mut trimmed = last.content.as_ref();
        for _ in 0..extra {
            let Some(rest) = trimmed.strip_suffix('─') else {
                break;
            };
            trimmed = rest;
        }
        last.content = std::borrow::Cow::Owned(trimmed.to_string());
    }
}

pub(super) struct DiffOverlayPaint<'a> {
    pub inner: Rect,
    pub visible_lines_unscrolled: &'a [Line<'a>],
    /// Display width of every visual row as drawn (after wrapping and
    /// horizontal scroll), indexed by visual row from the top of the viewport.
    pub row_widths: &'a [usize],
    /// Visual row count per logical line (word-wrap aware); see
    /// [`compute_row_heights`].
    pub row_heights: &'a [usize],
    pub viewport_width: usize,
    pub scroll_x: usize,
    pub scroll_offset: usize,
    pub theme: &'a Theme,
    pub comment_bars: &'a [CommentBarAnchor],
    /// Side-by-side scrolls within each content cell, leaving its gutters fixed.
    pub fixed_gutters: bool,
    /// Line-number column width used to size the gutter; the comment-box bar
    /// sits in the stage-cell column (`inner.x + lineno_width + 1`) so wider
    /// line numbers aren't overwritten by its glyph.
    pub lineno_width: usize,
    /// Whether wrapped continuation rows keep a gutter in the bar column. True
    /// for side-by-side (sbs_blank_prefixes) and unified gutter-wrap; false
    /// for unified flow-wrap (content starts at column 0 on continuations).
    pub continuation_rows_have_gutter: bool,
}

/// Records that an inline comment box anchors to one or more source lines.
/// `bar_top_row` is the exact logical row of `range.start` on the comment's
/// own side (resolved from the hunk's per-side line-number map so opposite-side
/// rows and intervening comment boxes are never miscounted), and
/// `bar_bottom_row` is the logical row of `range.end`.
#[derive(Clone, Copy, Debug)]
pub(super) struct CommentBarAnchor {
    pub bar_top_row: usize,
    pub bar_bottom_row: usize,
}

/// Whether a comment box `rows` tall starting at logical row `top` overlaps the
/// range being fully built this frame.
pub(super) fn comment_box_visible(top: usize, rows: usize, visible: (usize, usize)) -> bool {
    let (visible_start, visible_end) = visible;
    top < visible_end && top.saturating_add(rows) > visible_start
}

/// Stand in for an off-screen comment box with `rows` blank rows, so
/// `lines.len()` and `line_idx` stay exact without paying for its spans.
///
/// `rows` comes from `App::comment_display_lines`, the same mirror the
/// annotation builder uses to keep `line_annotations` aligned with the rendered
/// document — if it were ever wrong, navigation would already be broken.
pub(super) fn skip_comment_box(lines: &mut Vec<Line<'_>>, line_idx: &mut usize, rows: usize) {
    lines.extend(std::iter::repeat_with(Line::default).take(rows));
    *line_idx += rows;
}

/// Per-call-site helper: record a bar anchor if the comment has a line
/// range. No-op for file-level / review-level comments which don't anchor
/// to a covered line span. `side_rows` maps source line numbers on the
/// comment's own side to their emitted logical row indices so `range.start`
/// resolves directly to its true row without counting opposite-side diff rows
/// or intervening comment boxes.
pub(super) fn push_comment_bar(
    bars: &mut Vec<CommentBarAnchor>,
    source_line_row: usize,
    line_range: Option<crate::model::LineRange>,
    side_rows: &std::collections::HashMap<u32, usize>,
) {
    if let Some(range) = line_range {
        let bar_top_row = side_rows
            .get(&range.start)
            .copied()
            .unwrap_or(source_line_row)
            .min(source_line_row);
        bars.push(CommentBarAnchor {
            bar_top_row,
            bar_bottom_row: source_line_row,
        });
    }
}

/// Stamp the right-edge border glyph at the viewport's rightmost column for
/// each comment-box line so the box closes flush with the panel width. For
/// horizontal-rule rows (top/divider/bottom) the gap between the existing
/// dash content and the right corner is filled with `─` so the box reads as
/// one continuous frame. Runs after the paragraph and any cursor-line /
/// selection overlays so it always wins on the cells it writes.
pub(super) fn paint_comment_box_right_border(frame: &mut Frame, ctx: &DiffOverlayPaint) {
    if ctx.inner.width == 0 || ctx.viewport_width == 0 {
        return;
    }
    let bg = ctx.theme.panel_bg;
    let right_x = ctx.inner.x + ctx.inner.width - 1;
    let mut visual_row: usize = 0;
    for (idx, line) in ctx.visible_lines_unscrolled.iter().enumerate() {
        if visual_row >= ctx.inner.height as usize {
            break;
        }
        let rows = visual_rows_for_line(ctx.row_heights, idx);
        if let Some(pos) = comment_box_row(line) {
            let fg = line
                .spans
                .get(1)
                .and_then(|s| s.style.fg)
                .unwrap_or(ctx.theme.fg_primary);

            for r in 0..rows {
                if visual_row + r >= ctx.inner.height as usize {
                    break;
                }
                let y = ctx.inner.y + (visual_row + r) as u16;
                let is_last_visual_row = r + 1 == rows;

                // For horizontal-rule rows the right border + dash fill only
                // belongs on the last visual row; the corner sits at the
                // logical line's true end. Middle rows close on every wrap
                // row since each is its own "content" line visually.
                let stamp_here = match pos {
                    CommentBoxRow::Top | CommentBoxRow::Divider | CommentBoxRow::Bottom => {
                        is_last_visual_row
                    }
                    CommentBoxRow::Middle => true,
                };
                if !stamp_here {
                    continue;
                }

                if matches!(
                    pos,
                    CommentBoxRow::Top | CommentBoxRow::Divider | CommentBoxRow::Bottom
                ) {
                    // Width of the visible content on this visual row.
                    let content_w = ctx
                        .row_widths
                        .get(visual_row + r)
                        .copied()
                        .unwrap_or(0)
                        .min(ctx.viewport_width);
                    let fill_start = ctx.inner.x + content_w as u16;
                    let mut x = fill_start;
                    while x < right_x {
                        let cell = &mut frame.buffer_mut()[(x, y)];
                        cell.set_char('─');
                        cell.set_fg(fg);
                        cell.set_bg(bg);
                        x += 1;
                    }
                }

                let glyph = match pos {
                    CommentBoxRow::Top => '╮',
                    CommentBoxRow::Divider => '┤',
                    CommentBoxRow::Middle => '│',
                    CommentBoxRow::Bottom => '╯',
                };
                let cell = &mut frame.buffer_mut()[(right_x, y)];
                cell.set_char(glyph);
                cell.set_fg(fg);
                cell.set_bg(bg);
            }
        }
        visual_row += rows;
    }
}

/// Inline comment-box "bar" overlay: for each tracked comment box that has
/// a line range, draw a vertical bar in the stage-cell column of the visible
/// diff rows the comment covers, capped with a `╭` at the topmost covered
/// source row. Skips rows that are themselves comment-box borders so a
/// second box stacked on the same anchor cannot overwrite the first box's
/// corners. Painted after the paragraph so the glyphs win on their one cell.
pub(super) fn paint_comment_box_bar(frame: &mut Frame, ctx: &DiffOverlayPaint) {
    if ctx.inner.width == 0 || ctx.viewport_width == 0 || ctx.comment_bars.is_empty() {
        return;
    }
    // Place the bar at the stage-cell column: indicator(1) + lineno(lw).
    let gutter_col = (ctx.lineno_width + 1) as u16;
    if !ctx.fixed_gutters && ctx.scroll_x >= gutter_col as usize {
        return;
    }
    let bar_screen_col = if ctx.fixed_gutters {
        ctx.inner.x + gutter_col
    } else {
        ctx.inner.x + gutter_col - ctx.scroll_x as u16
    };
    if bar_screen_col >= ctx.inner.x + ctx.inner.width {
        return;
    }
    // Bar style matches the box border (which is the file-header style),
    // so the bar reads as the same structural divider element.
    let style = styles::file_header_style(ctx.theme);
    let fg = style.fg.unwrap_or(ctx.theme.fg_primary);

    // Walk visible logical rows once, mapping each to its first visual row
    // and its visual row count so wrapped rows also get the bar glyph.
    let mut row_visual: Vec<(usize, u16, usize)> =
        Vec::with_capacity(ctx.visible_lines_unscrolled.len());
    let mut visual_row: usize = 0;
    for (idx, _) in ctx.visible_lines_unscrolled.iter().enumerate() {
        if visual_row >= ctx.inner.height as usize {
            break;
        }
        let logical = ctx.scroll_offset + idx;
        let rows = visual_rows_for_line(ctx.row_heights, idx);
        row_visual.push((logical, ctx.inner.y + visual_row as u16, rows));
        visual_row += rows;
    }

    let is_box_at = |logical: usize| -> bool {
        logical
            .checked_sub(ctx.scroll_offset)
            .and_then(|i| ctx.visible_lines_unscrolled.get(i))
            .and_then(comment_box_row)
            .is_some()
    };
    for anchor in ctx.comment_bars {
        let bar_top = anchor.bar_top_row;
        let bar_bottom = anchor.bar_bottom_row;
        for (logical, y, rows) in &row_visual {
            if *logical > bar_bottom {
                break;
            }
            if *logical < bar_top {
                continue;
            }
            // Skip rows that are themselves comment-box borders: stacked boxes
            // already own their gutter glyph, and overwriting it with `│`
            // would destroy `├`/`╰` corners.
            if is_box_at(*logical) {
                continue;
            }
            // Fill every visual row of this logical row when the bar column
            // is in the gutter on continuations too (side-by-side's blank
            // prefix, unified gutter-wrap). Under unified flow-wrap the
            // continuation rows start content at column 0, so stamping the
            // bar column there would overwrite source text — limit to r == 0.
            let max_r = if ctx.continuation_rows_have_gutter {
                *rows
            } else {
                1
            };
            for r in 0..max_r {
                let y = *y + r as u16;
                if y >= ctx.inner.y + ctx.inner.height {
                    break;
                }
                let glyph = if *logical == bar_top && r == 0 {
                    '╭'
                } else {
                    '│'
                };
                let cell = &mut frame.buffer_mut()[(bar_screen_col, y)];
                cell.set_char(glyph);
                cell.set_fg(fg);
                if let Some(bg) = style.bg {
                    cell.set_bg(bg);
                }
            }
        }
    }
}

/// Hunk headers (`@@ … @@`), gap expanders (`... ↓ expand (N) ...`), and
/// hidden-line stubs (`... N lines hidden ...`) all read as structural
/// section markers in the diff stream — fill their row with a subtle bg
/// tint so they're easy to spot without using a loud accent colour. Painted
/// before the paragraph so cursor-line and selection overlays still win on
/// the active row.
pub(super) fn paint_section_highlight(frame: &mut Frame, ctx: &DiffOverlayPaint) {
    if ctx.inner.width == 0 || ctx.viewport_width == 0 {
        return;
    }
    let bg = ctx.theme.section_highlight_bg();
    let mut visual_row: usize = 0;
    for (idx, line) in ctx.visible_lines_unscrolled.iter().enumerate() {
        if visual_row >= ctx.inner.height as usize {
            break;
        }
        let rows = visual_rows_for_line(ctx.row_heights, idx);
        if is_section_highlight_line(line) {
            for r in 0..rows {
                if visual_row + r >= ctx.inner.height as usize {
                    break;
                }
                let row_rect = Rect {
                    x: ctx.inner.x,
                    y: ctx.inner.y + (visual_row + r) as u16,
                    width: ctx.inner.width,
                    height: 1,
                };
                frame
                    .buffer_mut()
                    .set_style(row_rect, Style::default().bg(bg));
            }
        }
        visual_row += rows;
    }
}

fn is_section_highlight_line(line: &Line) -> bool {
    let Some(content) = line.spans.get(1).map(|s| s.content.as_ref()) else {
        return false;
    };
    content.starts_with("@@") || content.starts_with("       ... ")
}

/// File-section header lines (the `═══ path/to/file [M] …══════` rows that
/// separate files in the diff stream) emit a fixed trailing run of `═`. Fill
/// any gap between that content and the right edge with `═` so the header
/// rule reads as one continuous bar across the viewport, regardless of how
/// wide the panel is.
pub(super) fn paint_file_header_fill(frame: &mut Frame, ctx: &DiffOverlayPaint) {
    if ctx.inner.width == 0 || ctx.viewport_width == 0 {
        return;
    }
    let panel_bg = ctx.theme.panel_bg;
    let right_x = ctx.inner.x + ctx.inner.width - 1;
    let mut visual_row: usize = 0;
    for (idx, line) in ctx.visible_lines_unscrolled.iter().enumerate() {
        if visual_row >= ctx.inner.height as usize {
            break;
        }
        let rows = visual_rows_for_line(ctx.row_heights, idx);
        if is_file_header_line(line) {
            let fg = line
                .spans
                .iter()
                .find(|s| s.content.starts_with('═'))
                .or_else(|| line.spans.get(1))
                .and_then(|s| s.style.fg)
                .unwrap_or(ctx.theme.fg_primary);
            // Only fill the trailing edge of the last visual row of the header
            // — wrapped intermediate rows of an unusually long header path are
            // already entirely covered by content.
            let last_row = rows.saturating_sub(1);
            if visual_row + last_row >= ctx.inner.height as usize {
                visual_row += rows;
                continue;
            }
            let y = ctx.inner.y + (visual_row + last_row) as u16;
            let content_w = ctx
                .row_widths
                .get(visual_row + last_row)
                .copied()
                .unwrap_or(0)
                .min(ctx.viewport_width);
            let mut x = ctx.inner.x + content_w as u16;
            while x <= right_x {
                let cell = &mut frame.buffer_mut()[(x, y)];
                cell.set_char('═');
                cell.set_fg(fg);
                cell.set_bg(panel_bg);
                x += 1;
            }
        }
        visual_row += rows;
    }
}

/// A file-section header is a line whose first content span (after the
/// cursor indicator) begins with `═══ ` — covers both per-file headers and
/// the synthetic "Review Comments" section header.
fn is_file_header_line(line: &Line) -> bool {
    line.spans
        .get(1)
        .map(|s| s.content.starts_with("═══ "))
        .unwrap_or(false)
}

fn visual_rows_for_line(row_heights: &[usize], idx: usize) -> usize {
    row_heights.get(idx).copied().unwrap_or(1)
}

/// Apply horizontal scroll to a line while preserving the first span (cursor indicator)
pub(super) fn apply_horizontal_scroll(line: Line, scroll_x: usize) -> Line {
    if scroll_x == 0 || line.spans.is_empty() {
        return line;
    }

    let mut spans = line.spans;
    let indicator = spans.remove(0);
    let mut new_spans = vec![indicator];
    new_spans.extend(scroll_spans_by_width(Line::from(spans), scroll_x).spans);
    Line::from(new_spans)
}

/// Drop the first `columns` terminal cells of a line, preserving grapheme
/// clusters. A wide glyph cut by the boundary leaves blank cells for its
/// visible remainder so the rest of the row stays aligned.
pub(super) fn scroll_spans_by_width(line: Line<'_>, mut columns: usize) -> Line<'_> {
    if columns == 0 {
        return line;
    }
    let spans = line
        .spans
        .into_iter()
        .map(|span| {
            let mut text = String::new();
            for grapheme in span.styled_graphemes(Style::default()) {
                let width = grapheme.symbol.width();
                if columns == 0 {
                    text.push_str(grapheme.symbol);
                } else if columns >= width {
                    columns -= width;
                } else {
                    text.push_str(&" ".repeat(width - columns));
                    columns = 0;
                }
            }
            Span::styled(text, span.style)
        })
        .collect::<Vec<_>>();
    Line::from(spans)
}

/// Cursor/IME bookkeeping produced while building the review-level section.
#[derive(Default)]
pub(super) struct ReviewSectionState {
    pub cursor_logical_line: Option<usize>,
    pub cursor_column: u16,
    pub input_box_range: Option<(usize, usize)>,
    /// `(line_idx, input rows, annotation rows replaced)`.
    pub annotation_offset: Option<(usize, usize, usize)>,
}

/// Prefix each row with the cursor gutter marker and append it.
pub(super) fn push_with_indicator<'a>(
    lines: &mut Vec<Line<'a>>,
    line_idx: &mut usize,
    current_line_idx: usize,
    theme: &Theme,
    rows: Vec<Line<'a>>,
) {
    for mut row in rows {
        let indicator = cursor_indicator(*line_idx, current_line_idx);
        row.spans.insert(
            0,
            Span::styled(indicator, styles::current_line_indicator_style(theme)),
        );
        lines.push(row);
        *line_idx += 1;
    }
}

/// Build the review-level comment section shared by both renderers: the
/// `Review Comments` header, forge review summaries, review comments (or the
/// inline editor replacing one), general remote threads and the new-comment
/// input box. `comment_width` is the text width of comment boxes.
pub(super) fn append_review_comments_section<'a>(
    app: &App,
    lines: &mut Vec<Line<'a>>,
    line_idx: &mut usize,
    current_line_idx: usize,
    panel_width: usize,
    visible: (usize, usize),
) -> ReviewSectionState {
    use crate::app::InputMode;
    use crate::forge::remote_comments::PrCommentsVisibility;
    let comment_width = panel_width.saturating_sub(1);
    let mut state = ReviewSectionState::default();
    let is_review_comment_mode =
        app.input_mode == InputMode::Comment && app.comment_is_review_level;

    // Redundant in single-file view (see `show_review_comments_header`).
    if app.show_review_comments_header() {
        let general_indicator = cursor_indicator_spaced(*line_idx, current_line_idx);
        lines.push(Line::from(vec![
            Span::styled(
                general_indicator,
                styles::current_line_indicator_style(&app.theme),
            ),
            Span::styled(
                REVIEW_COMMENTS_HEADER_PREFIX,
                styles::file_header_style(&app.theme),
            ),
            Span::styled(HEADER_RULE, styles::file_header_style(&app.theme)),
        ]));
        *line_idx += 1;
    }

    for summary in &app.forge_review_summaries {
        let rows = comment_panel::format_remote_review_summary_lines(
            &app.theme,
            summary,
            app.forge_kind(),
        );
        push_with_indicator(lines, line_idx, current_line_idx, &app.theme, rows);
    }

    let input_lines = |is_editing: bool| {
        comment_panel::format_comment_input_lines(
            &app.theme,
            comment_type_presentation(app, &app.comment_type),
            &app.comment_buffer,
            app.comment_cursor,
            None,
            is_editing,
            comment_width,
            app.comment_vim_mode_label()
                .as_ref()
                .map(|(t, w)| (t.as_str(), *w)),
            app.supports_keyboard_enhancement,
        )
    };

    for comment in &app.session.review_comments {
        let is_being_edited =
            app.editing_comment_id.as_ref() == Some(&comment.id) && is_review_comment_mode;
        let replaced = App::comment_display_lines(comment, panel_width);

        if is_being_edited {
            let (rows, cursor_info) = input_lines(true);
            state.cursor_logical_line = Some(*line_idx + cursor_info.line_offset);
            state.cursor_column = 1 + cursor_info.column;
            state.input_box_range = Some((*line_idx, *line_idx + rows.len().saturating_sub(1)));
            state.annotation_offset = Some((*line_idx, rows.len(), replaced));
            push_with_indicator(lines, line_idx, current_line_idx, &app.theme, rows);
        } else {
            if !comment_box_visible(*line_idx, replaced, visible) {
                skip_comment_box(lines, line_idx, replaced);
                continue;
            }
            let rows = comment_panel::format_comment_lines(
                &app.theme,
                comment_type_presentation(app, &comment.comment_type),
                &comment.content,
                None,
                comment_width,
                (comment.author != app.username).then_some(comment.author.as_str()),
            );
            push_with_indicator(lines, line_idx, current_line_idx, &app.theme, rows);
        }
    }

    // General MR notes (line: None); inline threads are rendered in-diff.
    let visibility = app.session.remote_comments_visibility;
    if !matches!(visibility, PrCommentsVisibility::Hide) {
        for thread in &app.forge_review_threads {
            if thread.line.is_some() {
                continue;
            }
            let Some(muted) = visibility.render_decision(thread) else {
                continue;
            };
            let rows = comment_panel::format_remote_thread_lines(
                &app.theme,
                thread,
                muted,
                app.forge_kind(),
            );
            push_with_indicator(lines, line_idx, current_line_idx, &app.theme, rows);
        }
    }

    if is_review_comment_mode && app.editing_comment_id.is_none() {
        let (rows, cursor_info) = input_lines(false);
        state.cursor_logical_line = Some(*line_idx + cursor_info.line_offset);
        state.cursor_column = 1 + cursor_info.column;
        state.input_box_range = Some((*line_idx, *line_idx + rows.len().saturating_sub(1)));
        state.annotation_offset = Some((*line_idx, rows.len(), 0));
        push_with_indicator(lines, line_idx, current_line_idx, &app.theme, rows);
    }

    state
}

/// What follows a file's preamble in the continuous/single-file diff.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum FileBody {
    /// A reviewed file collapsed to its header: no body and no spacing row.
    Collapsed,
    /// Binary, too large or empty: the preamble already pushed a label row.
    NoHunks,
    /// The caller renders the hunks.
    Hunks,
}

/// Build the per-file preamble shared by both renderers: the file header
/// (continuous view), the reviewed banner (single-file view), file-level
/// comments or their inline editor, remote threads outside hunks and the
/// binary/empty label. `panel_width` is the inner diff width.
#[allow(clippy::too_many_arguments)]
pub(super) fn append_file_preamble<'a>(
    app: &App,
    lines: &mut Vec<Line<'a>>,
    line_idx: &mut usize,
    current_line_idx: usize,
    file_idx: usize,
    file: &DiffFile,
    panel_width: usize,
    visible: (usize, usize),
    input: &mut ReviewSectionState,
) -> FileBody {
    use crate::app::InputMode;
    let path = file.display_path();
    let comment_width = panel_width.saturating_sub(1);

    // The `═══ filename ═══` separator is redundant in single-file view: the
    // status bar and file list already name the file, and the wide bar of `═`
    // characters confuses horizontal scrolling.
    if !app.is_single_file_view {
        let indicator = cursor_indicator_spaced(*line_idx, current_line_idx);
        let header_text = file_header_prefix_text(app, file_idx, file);
        lines.push(Line::from(vec![
            Span::styled(indicator, styles::current_line_indicator_style(&app.theme)),
            Span::styled(header_text, styles::file_header_style(&app.theme)),
            Span::styled(HEADER_RULE, styles::file_header_style(&app.theme)),
        ]));
        *line_idx += 1;
    }

    // Reviewed files normally collapse in continuous view. A summary jump
    // may reveal one target body without changing its reviewed marker.
    if app.should_collapse_file(file_idx) {
        return FileBody::Collapsed;
    }
    if app.session.is_diff_reviewed(file) && app.is_single_file_view {
        let indicator = cursor_indicator(*line_idx, current_line_idx);
        lines.push(Line::from(vec![
            Span::styled(indicator, styles::current_line_indicator_style(&app.theme)),
            Span::styled(
                REVIEWED_BANNER_TEXT,
                Style::default()
                    .fg(app.theme.fg_secondary)
                    .add_modifier(Modifier::DIM),
            ),
        ]));
        *line_idx += 1;
    }

    // Are we editing/adding a file-level comment for this file?
    let is_file_comment_mode = app.input_mode == InputMode::Comment
        && app.comment_is_file_level
        && file_idx == app.diff_state.current_file_idx;
    let input_lines = |is_editing: bool| {
        comment_panel::format_comment_input_lines(
            &app.theme,
            comment_type_presentation(app, &app.comment_type),
            &app.comment_buffer,
            app.comment_cursor,
            None,
            is_editing,
            comment_width,
            app.comment_vim_mode_label()
                .as_ref()
                .map(|(t, w)| (t.as_str(), *w)),
            app.supports_keyboard_enhancement,
        )
    };

    if let Some(review) = app.session.files.get(path) {
        for comment in &review.file_comments {
            if !app.comment_visible(comment) {
                continue;
            }
            let is_being_edited =
                app.editing_comment_id.as_ref() == Some(&comment.id) && is_file_comment_mode;
            let replaced = App::comment_display_lines(comment, panel_width);

            if is_being_edited {
                // Render the inline input instead
                let (rows, cursor_info) = input_lines(true);
                input.cursor_logical_line = Some(*line_idx + cursor_info.line_offset);
                input.cursor_column = 1 + cursor_info.column;
                input.input_box_range = Some((*line_idx, *line_idx + rows.len().saturating_sub(1)));
                input.annotation_offset = Some((*line_idx, rows.len(), replaced));
                push_with_indicator(lines, line_idx, current_line_idx, &app.theme, rows);
            } else {
                if !comment_box_visible(*line_idx, replaced, visible) {
                    skip_comment_box(lines, line_idx, replaced);
                    continue;
                }
                let rows = comment_panel::format_comment_lines(
                    &app.theme,
                    comment_type_presentation(app, &comment.comment_type),
                    &comment.content,
                    None,
                    comment_width,
                    (comment.author != app.username).then_some(comment.author.as_str()),
                );
                push_with_indicator(lines, line_idx, current_line_idx, &app.theme, rows);
            }
        }
    }

    // Inline input for a new file-level comment
    if is_file_comment_mode && app.editing_comment_id.is_none() {
        let (rows, cursor_info) = input_lines(false);
        input.cursor_logical_line = Some(*line_idx + cursor_info.line_offset);
        input.cursor_column = 1 + cursor_info.column;
        input.input_box_range = Some((*line_idx, *line_idx + rows.len().saturating_sub(1)));
        input.annotation_offset = Some((*line_idx, rows.len(), 0));
        push_with_indicator(lines, line_idx, current_line_idx, &app.theme, rows);
    }

    render_remote_threads_outside_hunks(lines, line_idx, current_line_idx, app, file);

    if file.is_too_large || file.is_binary || file.hunks.is_empty() {
        let indicator = cursor_indicator_spaced(*line_idx, current_line_idx);
        lines.push(Line::from(vec![
            Span::styled(indicator, styles::current_line_indicator_style(&app.theme)),
            Span::styled(binary_or_empty_label(file), styles::dim_style(&app.theme)),
        ]));
        *line_idx += 1;
        return FileBody::NoHunks;
    }
    FileBody::Hunks
}

/// Emit one gap's expander/hidden-lines stubs between its expanded runs.
/// `render` builds one expanded context line (renderer-specific).
#[allow(clippy::too_many_arguments)]
fn append_gap_runs<'a>(
    app: &App,
    lines: &mut Vec<Line<'a>>,
    line_idx: &mut usize,
    current_line_idx: usize,
    visible: (usize, usize),
    gap_id: GapId,
    gap: usize,
    stubs: GapStubs,
    render: &mut impl FnMut(&mut Vec<Line<'a>>, &mut usize, &DiffLine),
) {
    let top_lines = app.expanded_top.get(&gap_id);
    let bot_lines = app.expanded_bottom.get(&gap_id);
    let top_len = top_lines.map_or(0, |v| v.len());
    let bot_len = bot_lines.map_or(0, |v| v.len());
    let remaining = gap.saturating_sub(top_len + bot_len);
    let theme = &app.theme;

    if let Some(top) = top_lines {
        render_culled_run(lines, line_idx, top, visible, &mut *render);
    }

    for stub in stubs.rows(remaining) {
        match *stub {
            GapStub::Expander(direction) => render_expander_line(
                lines,
                line_idx,
                current_line_idx,
                direction,
                remaining,
                theme,
            ),
            GapStub::HiddenLines => {
                render_hidden_lines(lines, line_idx, current_line_idx, remaining, theme)
            }
        }
    }

    if let Some(bot) = bot_lines {
        render_culled_run(lines, line_idx, bot, visible, &mut *render);
    }
}

/// Build the gap before `hunk` (if any is shown) and the hunk header row,
/// shared by both renderers. Returns `true` when the hunk is collapsed and
/// its body must be skipped.
#[allow(clippy::too_many_arguments)]
pub(super) fn append_gap_and_hunk_header<'a>(
    app: &App,
    lines: &mut Vec<Line<'a>>,
    line_idx: &mut usize,
    current_line_idx: usize,
    visible: (usize, usize),
    file: &DiffFile,
    file_idx: usize,
    hunk_idx: usize,
    mut render: impl FnMut(&mut Vec<Line<'a>>, &mut usize, &DiffLine),
) -> bool {
    let hunk = &file.hunks[hunk_idx];
    let prev_hunk = hunk_idx.checked_sub(1).and_then(|i| file.hunks.get(i));
    let gap = gap_before_hunk(prev_hunk, hunk);

    let gap_id = GapId { file_idx, hunk_idx };
    if gap > 0
        && let Some(stubs) = app.gap_stubs(&gap_id)
    {
        append_gap_runs(
            app,
            lines,
            line_idx,
            current_line_idx,
            visible,
            gap_id,
            gap as usize,
            stubs,
            &mut render,
        );
    }

    let is_hunk_reviewed = app.is_hunk_reviewed(file_idx, hunk_idx);
    let (hunk_header_text, hunk_header_style) =
        hunk_header_text_and_style(&app.theme, hunk, is_hunk_reviewed);
    let indicator = cursor_indicator_spaced(*line_idx, current_line_idx);
    lines.push(Line::from(vec![
        Span::styled(indicator, styles::current_line_indicator_style(&app.theme)),
        Span::styled(hunk_header_text, hunk_header_style),
    ]));
    *line_idx += 1;
    app.should_collapse_hunk(file_idx, hunk_idx)
}

/// Build the end-of-file gap (after all hunks, never for deleted files),
/// shared by both renderers.
#[allow(clippy::too_many_arguments)]
pub(super) fn append_eof_gap<'a>(
    app: &App,
    lines: &mut Vec<Line<'a>>,
    line_idx: &mut usize,
    current_line_idx: usize,
    visible: (usize, usize),
    file: &DiffFile,
    file_idx: usize,
    mut render: impl FnMut(&mut Vec<Line<'a>>, &mut usize, &DiffLine),
) {
    if file.status == FileStatus::Deleted || !app.eof_gap_enabled() {
        return;
    }
    let Some(last_hunk) = file.hunks.last() else {
        return;
    };
    let Some(&total) = app.file_line_count_cache.get(&file_idx) else {
        return;
    };
    let gap = eof_gap_after_hunk(last_hunk, total);
    if gap == 0 {
        return;
    }
    let gap_id = GapId {
        file_idx,
        hunk_idx: file.hunks.len(),
    };
    if let Some(stubs) = app.gap_stubs(&gap_id) {
        append_gap_runs(
            app,
            lines,
            line_idx,
            current_line_idx,
            visible,
            gap_id,
            gap as usize,
            stubs,
            &mut render,
        );
    }
}

/// Render a run of one-row-per-item lines, building only the rows inside
/// `visible` (`start..end` in logical line indices). Rows outside it become
/// blank placeholders in bulk, so a huge expansion costs O(viewport).
pub(super) fn render_culled_run<'a, T>(
    lines: &mut Vec<Line<'a>>,
    line_idx: &mut usize,
    items: &[T],
    visible: (usize, usize),
    mut render: impl FnMut(&mut Vec<Line<'a>>, &mut usize, &T),
) {
    let end = *line_idx + items.len();
    let first = visible.0.clamp(*line_idx, end) - *line_idx;
    let last = visible.1.clamp(*line_idx + first, end) - *line_idx;
    lines.resize(lines.len() + first, Line::default());
    *line_idx += first;
    for item in &items[first..last] {
        render(lines, line_idx, item);
    }
    lines.resize(lines.len() + items.len() - last, Line::default());
    *line_idx = end;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comment_box_top_row_is_not_classified_as_add_or_del() {
        use crate::theme::Theme;
        // A comment-box top row shares `comment_issue == diff_del` fg in the dark
        // theme; the painter must still refuse it a solid del-row background.
        let theme = Theme::dark();
        let box_top = Line::from(vec![
            Span::raw(" "),
            Span::styled("    ╭── ", Style::default().fg(theme.diff_del)),
            Span::styled("[ISSUE] ", Style::default().fg(theme.diff_del)),
        ]);
        assert!(unified_line_bg_style(&box_top, &theme).is_none());
        // A real deletion row has `▌` in span 2 — classified as a deletion.
        let del_row = Line::from(vec![
            Span::raw(" "),
            Span::styled("   4 ", Style::default()),
            Span::styled("▌ ", Style::default().fg(theme.diff_del)),
            Span::styled("- gone", Style::default().fg(theme.diff_del)),
        ]);
        assert_eq!(
            unified_line_bg_style(&del_row, &theme).and_then(|s| s.bg),
            Some(theme.diff_del_bg),
        );
    }

    #[test]
    fn stacked_comment_bars_share_source_row_and_single_cap() {
        let mut bars = Vec::new();
        let mut side_rows = std::collections::HashMap::new();
        side_rows.insert(1, 5);
        side_rows.insert(2, 7); // row 6 is an opposite-side deletion
        side_rows.insert(3, 12); // rows 8..=11 are an intervening comment box on L2
        side_rows.insert(4, 15);
        let range = Some(crate::model::LineRange::single(4));
        push_comment_bar(&mut bars, 15, range, &side_rows);
        push_comment_bar(&mut bars, 15, range, &side_rows);
        assert_eq!(bars.len(), 2);
        assert!(
            bars.iter()
                .all(|b| b.bar_top_row == 15 && b.bar_bottom_row == 15)
        );

        // Range L1-L3 with both an opposite-side deletion (row 6) and a comment box (rows 8..=11)
        // still resolves its cap directly to L1's row (5).
        let span = Some(crate::model::LineRange { start: 1, end: 3 });
        push_comment_bar(&mut bars, 12, span, &side_rows);
        assert_eq!(bars[2].bar_top_row, 5);
        assert_eq!(bars[2].bar_bottom_row, 12);
    }

    #[test]
    fn file_level_comment_does_not_push_a_bar() {
        let mut bars = Vec::new();
        let side_rows = std::collections::HashMap::new();
        push_comment_bar(&mut bars, 3, None, &side_rows);
        assert!(bars.is_empty());
    }

    #[test]
    fn should_build_only_visible_rows_of_a_culled_run() {
        // given - 10 rows starting at logical line 2, viewport 5..8
        let mut lines: Vec<Line> = vec![Line::default(); 2];
        let mut line_idx = 2;
        let mut built = Vec::new();
        // when
        render_culled_run(
            &mut lines,
            &mut line_idx,
            &[0; 10],
            (5, 8),
            |lines, idx, _| {
                built.push(*idx);
                lines.push(Line::from("x"));
                *idx += 1;
            },
        );
        // then
        assert_eq!(built, vec![5, 6, 7]);
        assert_eq!(lines.len(), 12);
        assert_eq!(line_idx, 12);
        assert_eq!(lines[5].spans.len(), 1);
        assert!(lines[4].spans.is_empty() && lines[8].spans.is_empty());
    }

    #[test]
    fn should_build_nothing_for_a_run_outside_the_viewport() {
        let mut lines: Vec<Line> = Vec::new();
        let mut line_idx = 0;
        let mut calls = 0;
        render_culled_run(&mut lines, &mut line_idx, &[0; 4], (10, 20), |_, _, _| {
            calls += 1
        });
        assert_eq!((calls, lines.len(), line_idx), (0, 4, 4));
        render_culled_run(&mut lines, &mut line_idx, &[0; 4], (0, 2), |_, _, _| {
            calls += 1
        });
        assert_eq!((calls, lines.len(), line_idx), (0, 8, 8));
    }

    #[test]
    fn row_map_covers_partly_visible_wrapped_lines() {
        let mut out = Vec::new();
        populate_row_to_annotation(&mut out, &[1, 1, 6], 60, 6, true, 0);
        assert_eq!(out, vec![0, 1, 2, 2, 2, 2]);

        // A first line taller than the viewport still maps every row.
        populate_row_to_annotation(&mut out, &[10, 1], 60, 6, true, 3);
        assert_eq!(out, vec![3; 6]);
    }

    #[test]
    fn patchless_github_fallback_is_not_labelled_unchanged() {
        let row: crate::forge::github::models::GhPullRequestFile =
            serde_json::from_str(r#"{"filename":"logo.png","status":"modified"}"#).unwrap();
        let patches = vec![row.into_file_patch().unwrap()];
        let files = crate::vcs::diff_parser::parse_file_patches(patches).unwrap();

        assert_eq!(binary_or_empty_label(&files[0]), "(diff unavailable)");
    }

    fn unwrapped(_line: usize) -> usize {
        1
    }

    fn two_rows_per_line(_line: usize) -> usize {
        2
    }

    #[test]
    fn should_scroll_by_display_width_and_pad_split_wide_glyphs() {
        let line = Line::from(vec![Span::raw(">"), Span::raw("界B")]);
        assert_eq!(apply_horizontal_scroll(line.clone(), 1).to_string(), "> B");
        assert_eq!(apply_horizontal_scroll(line, 2).to_string(), ">B");
    }

    #[test]
    fn should_not_scroll_when_comment_box_already_visible() {
        // given: box at lines 5-7, viewport shows lines 0-9
        let mut scroll = 0;
        // when
        scroll_comment_input_into_view(&mut scroll, Some((5, 7)), Some(6), 10, 100, unwrapped);
        // then
        assert_eq!(scroll, 0);
    }

    #[test]
    fn should_scroll_down_when_comment_box_below_viewport() {
        // given: box at lines 20-22, viewport shows lines 0-9
        let mut scroll = 0;
        // when
        scroll_comment_input_into_view(&mut scroll, Some((20, 22)), Some(21), 10, 100, unwrapped);
        // then: scroll so box_end (22) is the last visible line => scroll = 22 - 10 + 1 = 13
        assert_eq!(scroll, 13);
    }

    #[test]
    fn should_scroll_up_when_comment_box_above_viewport() {
        // given: box at lines 5-7, viewport shows lines 20-29
        let mut scroll = 20;
        // when
        scroll_comment_input_into_view(&mut scroll, Some((5, 7)), Some(6), 10, 100, unwrapped);
        // then: scroll so box_start (5) is the first visible line
        assert_eq!(scroll, 5);
    }

    #[test]
    fn should_scroll_to_cursor_when_box_taller_than_viewport() {
        // given: box spans 20 lines, viewport only 10 lines
        let mut scroll = 0;
        // when
        scroll_comment_input_into_view(&mut scroll, Some((30, 49)), Some(45), 10, 100, unwrapped);
        // then: scroll so cursor (45) is the last visible line => scroll = 45 - 10 + 1 = 36
        assert_eq!(scroll, 36);
    }

    #[test]
    fn should_not_scroll_past_end_of_content() {
        // given: scroll already past max (e.g., content shrank)
        let mut scroll = 200;
        // when
        scroll_comment_input_into_view(&mut scroll, Some((95, 97)), Some(96), 10, 100, unwrapped);
        // then: pulled back so the box is the first visible line
        assert_eq!(scroll, 95);
    }

    #[test]
    fn should_clamp_to_last_line_when_box_sits_past_the_content() {
        // given: a box range beyond the rendered content
        let mut scroll = 0;
        // when
        scroll_comment_input_into_view(
            &mut scroll,
            Some((150, 152)),
            Some(151),
            10,
            100,
            unwrapped,
        );
        // then: clamped to max_scroll = 100 - 1 = 99, matching App::max_scroll_offset
        assert_eq!(scroll, 99);
    }

    #[test]
    fn should_keep_cursor_centered_when_opening_comment_near_eof() {
        // given: `zz` centered line 98 of a 100-line diff in a 40-row viewport,
        // leaving blank rows below the content, then a 4-line input box opened
        let mut scroll = 78;
        // when
        scroll_comment_input_into_view(&mut scroll, Some((99, 102)), Some(100), 40, 104, unwrapped);
        // then: the box is already visible, so the centering must survive
        assert_eq!(scroll, 78);
    }

    #[test]
    fn should_count_wrapped_rows_when_pulling_the_box_into_view() {
        let mut scroll = 0;

        scroll_comment_input_into_view(
            &mut scroll,
            Some((20, 22)),
            Some(21),
            10,
            100,
            two_rows_per_line,
        );

        assert_eq!(scroll, 18);
    }

    #[test]
    fn should_keep_the_text_cursor_visible_when_wrapping_makes_the_box_too_tall() {
        let mut scroll = 0;

        scroll_comment_input_into_view(
            &mut scroll,
            Some((20, 23)),
            Some(22),
            6,
            100,
            two_rows_per_line,
        );

        assert_eq!(scroll, 20);
    }

    #[test]
    fn should_not_scroll_when_no_comment_box() {
        // given
        let mut scroll = 42;
        // when
        scroll_comment_input_into_view(&mut scroll, None, None, 10, 100, unwrapped);
        // then
        assert_eq!(scroll, 42);
    }

    #[test]
    fn should_handle_box_partially_below_viewport() {
        // given: viewport shows 0-9, box starts at 8 and ends at 10 (footer off-screen)
        let mut scroll = 0;
        // when
        scroll_comment_input_into_view(&mut scroll, Some((8, 10)), Some(9), 10, 100, unwrapped);
        // then: scroll so box_end (10) is visible => scroll = 10 - 10 + 1 = 1
        assert_eq!(scroll, 1);
    }
}

#[cfg(test)]
std::thread_local! {
    pub(super) static EXPANDED_ROWS_BUILT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}
