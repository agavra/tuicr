use ratatui::{
    Frame,
    layout::Rect,
    style::Style,
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph},
};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use crate::app::{App, FocusedPanel, InputMode, RemoteThreadIndex};
use crate::model::{DiffLine, LineOrigin, LineRange, LineSide};
use crate::theme::Theme;
use crate::ui::comment_panel;
use crate::ui::diff_view::{
    FileBody, append_eof_gap, append_file_preamble, append_gap_and_hunk_header,
    apply_horizontal_scroll, comment_box_row, comment_type_presentation, cursor_indicator,
    diff_stat_title, line_number_cell, paint_cursor_line_highlight, paint_visual_selection_overlay,
    populate_row_to_annotation, scroll_comment_input_into_view, skip_comment_box, stage_cell,
};
use crate::ui::line_window::{Cut, LineWindow, Panner, Visible, as_matcher};
use crate::ui::styles;
use crate::ui::text_utils::{
    SearchMatcher, apply_search_highlight_pairs, apply_search_highlight_spans,
    apply_search_highlight_text, apply_word_emphasis_pairs, truncate_or_pad_spans, wrap_spans,
};
use crate::word_diff::ChangedRanges;

/// Changed-word ranges of one line, from `App::hunk_word_ranges`.
type Changed<'a> = Option<&'a [std::ops::Range<usize>]>;

/// Patch the word-diff emphasis over a line's styled pairs, before search
/// highlighting so a search match still wins where they overlap.
fn emphasize_changed(
    theme: &Theme,
    dl: &DiffLine,
    origin: LineOrigin,
    pairs: Vec<(Style, String)>,
    changed: Changed,
) -> Vec<(Style, String)> {
    match changed {
        Some(ranges) => apply_word_emphasis_pairs(
            pairs,
            ranges,
            styles::word_emphasis_style(theme, origin, dl.highlighted_spans.is_some()),
        ),
        None => pairs,
    }
}

#[derive(Clone, Default)]
struct SbsRowMeta {
    left_content: Vec<Span<'static>>,
    right_content: Vec<Span<'static>>,
    left_prefix: Vec<Span<'static>>,
    right_prefix: Vec<Span<'static>>,
    left_pad_style: Style,
    right_pad_style: Style,
    left_cut: Cut,
    right_cut: Cut,
}

type WrappedRows = Vec<Vec<Span<'static>>>;

fn sbs_wrapped_sides(meta: &SbsRowMeta, content_width: usize) -> (WrappedRows, WrappedRows) {
    (
        wrap_spans(&meta.left_content, content_width),
        wrap_spans(&meta.right_content, content_width),
    )
}

fn sbs_row_height(
    lines: &[Line],
    sbs_meta: &std::collections::HashMap<usize, SbsRowMeta>,
    idx: usize,
    wrap: bool,
    content_width: usize,
    viewport_width: usize,
) -> usize {
    if !wrap || content_width == 0 {
        return 1;
    }
    match sbs_meta.get(&idx) {
        Some(meta) => {
            let (left_rows, right_rows) = sbs_wrapped_sides(meta, content_width);
            left_rows.len().max(right_rows.len())
        }
        None => lines
            .get(idx)
            .map_or(1, |line| wrap_spans(&line.spans, viewport_width).len()),
    }
}

fn content_spans_for_diff_line(
    theme: &Theme,
    dl: &DiffLine,
    origin: LineOrigin,
    search: Option<(&dyn SearchMatcher, Style)>,
    changed: Changed,
) -> Vec<Span<'static>> {
    let base = match origin {
        LineOrigin::Context => styles::diff_context_style(theme),
        LineOrigin::Addition => styles::diff_add_style(theme),
        LineOrigin::Deletion => styles::diff_del_style(theme),
    };
    let pairs: Vec<(Style, String)> = if let Some(ref h) = dl.highlighted_spans {
        h.iter()
            .map(|(s, t)| {
                (
                    styles::patch_highlighted_span_bg(*s, theme, origin),
                    t.clone(),
                )
            })
            .collect()
    } else {
        vec![(base, dl.content.clone())]
    };
    let spans: Vec<Span<'static>> = emphasize_changed(theme, dl, origin, pairs, changed)
        .into_iter()
        .map(|(style, text)| Span::styled(text, style))
        .collect();
    match search {
        Some((needle, hl)) => apply_search_highlight_spans(spans, needle, hl),
        None => spans,
    }
}

fn searched_cell_spans(
    pairs: &[(Style, String)],
    width: usize,
    pad_style: Style,
    search: Option<(&dyn SearchMatcher, Style)>,
) -> Vec<Span<'static>> {
    if let Some((needle, hl)) = search
        && let Some(highlighted) = apply_search_highlight_pairs(pairs, needle, hl)
    {
        return truncate_or_pad_spans(&highlighted, width, pad_style);
    }
    truncate_or_pad_spans(pairs, width, pad_style)
}

fn plain_cell_spans(
    content: &str,
    style: Style,
    width: usize,
    search: Option<(&dyn SearchMatcher, Style)>,
) -> Vec<Span<'static>> {
    let pairs = search
        .and_then(|(needle, hl)| apply_search_highlight_text(content, style, needle, hl))
        .unwrap_or_else(|| vec![(style, content.to_string())]);
    truncate_or_pad_spans(&pairs, width, style)
}

fn column_pad_style(theme: &Theme, dl: &DiffLine, origin: LineOrigin) -> Style {
    match origin {
        LineOrigin::Context => styles::diff_context_style(theme),
        LineOrigin::Addition => {
            if dl.highlighted_spans.is_some() {
                Style::default().fg(theme.diff_add).bg(theme.syntax_add_bg)
            } else {
                styles::diff_add_style(theme)
            }
        }
        LineOrigin::Deletion => {
            if dl.highlighted_spans.is_some() {
                Style::default().fg(theme.diff_del).bg(theme.syntax_del_bg)
            } else {
                styles::diff_del_style(theme)
            }
        }
    }
}

fn pad_spans_to_width(
    mut spans: Vec<Span<'static>>,
    width: usize,
    pad_style: Style,
) -> Vec<Span<'static>> {
    let cur: usize = spans.iter().map(|s| s.content.width()).sum();
    if cur < width {
        spans.push(Span::styled(" ".repeat(width - cur), pad_style));
    }
    spans
}

fn pan_spans(
    spans: &[Span<'static>],
    scroll_x: usize,
    width: usize,
    pad_style: Style,
) -> Vec<Span<'static>> {
    let mut skipped = 0;
    let mut visible_width = 0;
    let mut visible = Vec::new();
    for span in spans {
        let mut text = String::new();
        for g in span.content.graphemes(true) {
            let g_width = if g == "\t" { 1 } else { g.width() };
            if skipped < scroll_x {
                skipped += g_width;
                // The viewport starts inside a wide glyph: keep its remaining
                // cells blank so the rest of the row stays aligned.
                let lead = skipped.saturating_sub(scroll_x).min(width);
                text.push_str(&" ".repeat(lead));
                visible_width += lead;
            } else if visible_width + g_width <= width {
                text.push_str(g);
                visible_width += g_width;
            } else {
                if !text.is_empty() {
                    visible.push(Span::styled(text, span.style));
                }
                return pad_spans_to_width(visible, width, pad_style);
            }
        }
        if !text.is_empty() {
            visible.push(Span::styled(text, span.style));
        }
        if visible_width == width {
            break;
        }
    }
    pad_spans_to_width(visible, width, pad_style)
}

fn pan_sbs_row(meta: &SbsRowMeta, scroll_x: usize, content_width: usize) -> Line<'static> {
    let mut spans = meta.left_prefix.clone();
    spans.extend(pan_spans(
        &meta.left_content,
        scroll_x.saturating_sub(meta.left_cut.before),
        content_width,
        meta.left_pad_style,
    ));
    spans.extend(meta.right_prefix.clone());
    spans.extend(pan_spans(
        &meta.right_content,
        scroll_x.saturating_sub(meta.right_cut.before),
        content_width,
        meta.right_pad_style,
    ));
    Line::from(spans)
}

struct SideSpec {
    lineno: Option<u32>,
    marker: &'static str,
    marker_style: Style,
    stage: char,
}

fn sbs_row_prefixes(
    theme: &Theme,
    indicator: &'static str,
    left: SideSpec,
    right: SideSpec,
    lw: usize,
) -> (Vec<Span<'static>>, Vec<Span<'static>>) {
    let dim = styles::dim_style(theme);
    let left_prefix = vec![
        Span::styled(indicator, styles::current_line_indicator_style(theme)),
        Span::styled(line_number_cell(left.lineno, lw, left.stage), dim),
        Span::styled(left.marker.to_string(), left.marker_style),
    ];
    let right_prefix = vec![
        Span::styled(" │ ", dim),
        Span::styled(line_number_cell(right.lineno, lw, right.stage), dim),
        Span::styled(right.marker.to_string(), right.marker_style),
    ];
    (left_prefix, right_prefix)
}

/// Move the `▶` caret onto the active side for the cursor row. The per-line
/// builders always place the caret in the far-left slot (old side). When the
/// cursor's effective side is `New`, blank that slot and redraw the caret in
/// the divider's trailing space, just left of the new line number, so it
/// points at the side a comment would attach to. Run as a post-render overlay
/// so it's independent of the wrapped/unwrapped row-build paths.
fn paint_sbs_active_side_caret(
    frame: &mut Frame,
    inner: Rect,
    app: &App,
    lw: usize,
    content_width: usize,
    row_heights: &[usize],
) {
    // Only the New side needs moving; Old keeps the left-slot caret. A
    // zero-width pane has no caret slot (its `inner.x` may be the right
    // border or outside the buffer).
    if inner.width == 0 || !matches!(app.get_line_at_cursor(), Some((_, LineSide::New))) {
        return;
    }
    // Commit-message lines are full-width prose with no column split
    // (`render_commit_message_line_side_by_side`): there is no new side to
    // point at, so the left-slot caret stays.
    let on_commit_message = match app.line_annotations.get(app.diff_state.cursor_line) {
        Some(crate::app::AnnotatedLine::SideBySideLine { file_idx, .. }) => app
            .diff_files
            .get(*file_idx)
            .is_some_and(|f| f.is_commit_message),
        _ => false,
    };
    if on_commit_message {
        return;
    }
    let scroll_offset = app.diff_state.scroll_offset;
    let cursor_line = app.diff_state.cursor_line;
    if cursor_line < scroll_offset {
        return;
    }
    let logical_offset = cursor_line - scroll_offset;
    if logical_offset >= app.diff_state.visible_line_count.max(1) {
        return;
    }
    // First visual row of the cursor's logical line (wrap-aware).
    let visual_row: u16 = if app.diff_state.wrap_lines {
        (0..logical_offset)
            .map(|i| row_heights.get(i).copied().unwrap_or(1) as u16)
            .sum()
    } else {
        logical_offset as u16
    };
    if visual_row >= inner.height {
        return;
    }
    let y = inner.y + visual_row;
    let style = styles::current_line_indicator_style(&app.theme);

    // Blank the far-left caret slot.
    frame.buffer_mut()[(inner.x, y)].set_char(' ');

    // Caret goes in the divider's trailing space: after the left gutter
    // (`sbs_left_gutter`) and the left content column, `" │ "` occupies three
    // cells and the third (index +2) is the space just left of the new lineno.
    let caret_x = inner.x + crate::app::sbs_left_gutter(lw) + content_width as u16 + 2;
    if caret_x < inner.x + inner.width {
        let cell = &mut frame.buffer_mut()[(caret_x, y)];
        cell.set_char('▶');
        if let Some(fg) = style.fg {
            cell.set_fg(fg);
        }
    }
}

/// Continuation-row prefixes shared by every wrapped line: blank in place of
/// the line numbers (same width, so columns stay aligned) with the center
/// divider preserved.
fn sbs_blank_prefixes(theme: &Theme, lw: usize) -> (Vec<Span<'static>>, Vec<Span<'static>>) {
    let dim = styles::dim_style(theme);
    let left = vec![Span::styled(" ".repeat(lw + 3), Style::default())];
    let right = vec![
        Span::styled(" │ ", dim),
        Span::styled(" ".repeat(lw + 2), Style::default()),
    ];
    (left, right)
}

/// Cursor info for the inline comment input box in side-by-side view:
/// (cursor_logical_line, cursor_column, box_start_line, box_end_line)
type SideBySideCursorInfo = (usize, u16, usize, usize, usize);

/// Context for rendering side-by-side diff lines
struct SideBySideContext<'a> {
    app: &'a App,
    theme: &'a Theme,
    content_width: usize,
    panel_width: usize,
    current_line_idx: usize,
    lineno_width: usize,
    // Comment input state for inline editing
    comment_input_mode: bool,
    comment_line: Option<(u32, LineSide)>,
    comment_type: crate::model::CommentType,
    comment_buffer: &'a str,
    comment_cursor: usize,
    comment_line_range: Option<LineRange>,
    editing_comment_id: Option<&'a str>,
    current_file_idx: usize,
    // Built once per frame so anchor rows don't scan every remote thread.
    remote_index: RemoteThreadIndex,
    // RefCell so deeply-nested rendering helpers can push without each
    // intermediate function needing a `&mut Vec` parameter threaded through.
    comment_bars: std::cell::RefCell<Vec<crate::ui::diff_view::CommentBarAnchor>>,
    old_line_rows: std::cell::RefCell<std::collections::HashMap<u32, usize>>,
    new_line_rows: std::cell::RefCell<std::collections::HashMap<u32, usize>>,
    sbs_meta: std::cell::RefCell<std::collections::HashMap<usize, SbsRowMeta>>,
    /// Max width (indicator-less) of any full-pane commit-message row emitted
    /// this frame. Merged into `max_content_width` so horizontal scroll can
    /// reach the end of the prose even on files whose only rows are messages.
    max_full_width_content: std::cell::RefCell<usize>,
    // Only fully build spans for diff lines whose `line_idx` falls in this
    // half-open range; off-screen rows push `Line::default()` placeholders.
    visible_start: usize,
    visible_end: usize,
    search_style: Style,
    visible: Visible,
}

impl SideBySideContext<'_> {
    fn is_visible(&self, line_idx: usize) -> bool {
        line_idx >= self.visible_start && line_idx < self.visible_end
    }

    /// Same question for a multi-row comment box: does any of it land on screen?
    fn box_visible(&self, top: usize, rows: usize) -> bool {
        crate::ui::diff_view::comment_box_visible(top, rows, (self.visible_start, self.visible_end))
    }

    fn search_for(
        &self,
        line_idx: usize,
    ) -> Option<(&crate::ui::text_utils::SearchPattern, Style)> {
        let needle = self.app.search_paint_at(line_idx)?;
        Some((needle, self.search_style))
    }

    fn display_lineno(&self, source_line: Option<u32>, line_idx: usize) -> Option<u32> {
        source_line.map(|line| {
            if self.app.relative_line_numbers {
                crate::ui::diff_view::relative_line_number(line, line_idx, self.current_line_idx)
            } else {
                line
            }
        })
    }
}

pub(super) fn render_side_by_side_diff(frame: &mut Frame, app: &mut App, area: Rect) {
    let focused = app.focused_panel == FocusedPanel::Diff;

    // When the diff is the only pane, or minimal mode is on, drop the frame
    // entirely — including its title row. File names stay on the in-diff
    // file headers. A sole pane also folds the name into the top header
    // (see status_bar::render_header); minimal mode hides that header too.
    let frameless = app.hide_diff_frame();
    let mut block = Block::default()
        .borders(if frameless {
            Borders::NONE
        } else {
            Borders::ALL
        })
        .style(styles::panel_style(&app.theme))
        .border_style(styles::border_style(&app.theme, focused));
    let inner = block.inner(area);

    // Size the PR-info rows and land a deferred single-file start at the real
    // width before the title (which names the cursor's file) and rows are built.
    app.sync_viewport_width(inner.width as usize);

    if !frameless {
        block = block
            .title(crate::ui::diff_view::diff_title(app, area.width))
            .title_top(diff_stat_title(app).right_aligned());
    }

    frame.render_widget(block, area);

    // Update viewport height for scroll calculations
    app.diff_state.viewport_height = inner.height as usize;
    app.diff_inner_area = Some(inner);

    // Reset comment input annotation offset (will be set if a comment input box is rendered)
    app.comment_input_annotation_offset = None;

    let lw = app.lineno_width();
    let available_width = inner.width.saturating_sub(crate::app::sbs_overhead(lw)) as usize;
    let content_width = available_width / 2;

    // Determine if we're in line comment mode (not file-level)
    let comment_input_mode = app.input_mode == InputMode::Comment
        && !app.comment_is_file_level
        && !app.comment_is_review_level;

    let (visible_start, visible_end) = crate::ui::diff_view::diff_visible_range(app, inner);

    let ctx = SideBySideContext {
        app,
        theme: &app.theme,
        content_width,
        panel_width: inner.width as usize,
        current_line_idx: app.diff_state.cursor_line,
        lineno_width: lw,
        comment_input_mode,
        comment_line: app.comment_line,
        comment_type: app.comment_type.clone(),
        comment_buffer: &app.comment_buffer,
        comment_cursor: app.comment_cursor,
        comment_line_range: app.comment_line_range.map(|(r, _)| r),
        editing_comment_id: app.editing_comment_id.as_deref(),
        current_file_idx: app.diff_state.current_file_idx,
        remote_index: app.build_remote_thread_index(),
        comment_bars: std::cell::RefCell::new(Vec::new()),
        old_line_rows: std::cell::RefCell::new(std::collections::HashMap::new()),
        new_line_rows: std::cell::RefCell::new(std::collections::HashMap::new()),
        sbs_meta: std::cell::RefCell::new(std::collections::HashMap::new()),
        max_full_width_content: std::cell::RefCell::new(0),
        visible_start,
        visible_end,
        search_style: styles::search_match_style(&app.theme),
        visible: Visible::new(
            Panner::SideBySide,
            app.diff_state.wrap_lines,
            app.diff_state.scroll_x,
            content_width,
            inner.height as usize,
        ),
    };

    // Build all diff lines for side-by-side view
    // Roughly one line per annotation: reserving it keeps a large diff from
    // reallocating (and holding on to) the buffer several times a frame.
    let mut lines: Vec<Line> = Vec::with_capacity(app.line_annotations.len() + 16);
    let mut line_idx: usize = 0;

    crate::ui::pr_info_panel::append_pr_info_section(
        app,
        &mut lines,
        &mut line_idx,
        ctx.current_line_idx,
    );

    let review_section = crate::ui::diff_view::append_review_comments_section(
        app,
        &mut lines,
        &mut line_idx,
        ctx.current_line_idx,
        ctx.panel_width,
        (ctx.visible_start, ctx.visible_end),
    );
    let mut input = review_section;

    crate::ui::pr_info_panel::append_issue_comments_section(
        app,
        &mut lines,
        &mut line_idx,
        ctx.current_line_idx,
        ctx.panel_width.saturating_sub(1),
        (ctx.visible_start, ctx.visible_end),
    );

    for (file_idx, file) in app.diff_files.iter().enumerate() {
        // Single-file view: hide everything except the cursor's file. See
        // src/ui/diff_unified.rs for the matching guard.
        if app.is_single_file_view && file_idx != app.diff_state.current_file_idx {
            continue;
        }
        // See the matching filter guard in src/ui/diff_unified.rs.
        if !app.file_passes_filter(file) {
            continue;
        }
        let path = file.display_path();
        let file_body = append_file_preamble(
            app,
            &mut lines,
            &mut line_idx,
            ctx.current_line_idx,
            file_idx,
            file,
            ctx.panel_width,
            (ctx.visible_start, ctx.visible_end),
            &mut input,
        );
        if file_body == FileBody::Collapsed {
            continue;
        }
        if file_body == FileBody::Hunks {
            let line_comments = app
                .session
                .files
                .get(path)
                .map(|r| &r.line_comments)
                .unwrap_or(&crate::ui::diff_view::EMPTY_LINE_COMMENTS);

            ctx.old_line_rows.borrow_mut().clear();
            ctx.new_line_rows.borrow_mut().clear();
            for (hunk_idx, hunk) in file.hunks.iter().enumerate() {
                if append_gap_and_hunk_header(
                    app,
                    &mut lines,
                    &mut line_idx,
                    ctx.current_line_idx,
                    (ctx.visible_start, ctx.visible_end),
                    file,
                    file_idx,
                    hunk_idx,
                    |lines, line_idx, expanded_line| {
                        render_sbs_expanded_context_line(lines, line_idx, expanded_line, &ctx);
                    },
                ) {
                    continue;
                }

                // Process diff lines in side-by-side format
                let word_ranges = app.hunk_word_ranges(file_idx, hunk_idx);
                let (new_line_idx, cursor_info) = render_hunk_lines_side_by_side(
                    &hunk.lines,
                    word_ranges.as_deref(),
                    line_comments,
                    &ctx,
                    file_idx,
                    line_idx,
                    &mut lines,
                );
                line_idx = new_line_idx;
                if let Some((line, col, box_start, box_end, annotations_replaced)) = cursor_info {
                    input.cursor_logical_line = Some(line);
                    input.cursor_column = col;
                    input.input_box_range = Some((box_start, box_end));
                    let box_len = box_end - box_start + 1;
                    input.annotation_offset = Some((box_start, box_len, annotations_replaced));
                }
            }
        }

        append_eof_gap(
            app,
            &mut lines,
            &mut line_idx,
            ctx.current_line_idx,
            (ctx.visible_start, ctx.visible_end),
            file,
            file_idx,
            |lines, line_idx, expanded_line| {
                render_sbs_expanded_context_line(lines, line_idx, expanded_line, &ctx);
            },
        );

        // Spacing between files
        let indicator = cursor_indicator(line_idx, ctx.current_line_idx);
        lines.push(Line::from(Span::styled(
            indicator,
            styles::current_line_indicator_style(&app.theme),
        )));
        line_idx += 1;
    }

    let comment_bars = {
        let mut bars = ctx.comment_bars.borrow_mut();
        std::mem::take(&mut *bars)
    };
    let sbs_meta = {
        let mut m = ctx.sbs_meta.borrow_mut();
        std::mem::take(&mut *m)
    };
    let max_full_width_content = *ctx.max_full_width_content.borrow();
    drop(ctx);
    app.comment_input_annotation_offset = input.annotation_offset;

    // Auto-scroll so the comment input box stays visible while the user types.
    let wrap = app.diff_state.wrap_lines;
    let viewport_width = inner.width as usize;
    scroll_comment_input_into_view(
        &mut app.diff_state.scroll_offset,
        input.input_box_range,
        input.cursor_logical_line,
        inner.height as usize,
        lines.len(),
        |idx| sbs_row_height(&lines, &sbs_meta, idx, wrap, content_width, viewport_width),
    );

    let visible_lines_unscrolled: Vec<Line> = lines
        .into_iter()
        .skip(app.diff_state.scroll_offset)
        .take(inner.height as usize)
        .collect();

    let sbs_max_content_width = sbs_meta
        .values()
        .flat_map(|meta| {
            [
                (&meta.left_content, meta.left_cut),
                (&meta.right_content, meta.right_cut),
            ]
        })
        .map(|(spans, cut)| {
            spans.iter().map(|span| span.content.width()).sum::<usize>() + cut.total
        })
        .max()
        .unwrap_or(0);
    // Full-pane commit-message rows render OUTSIDE `sbs_meta`. Their scroll
    // budget is `msg_width - (inner.width - 3)` (3 = indicator + 2-space
    // indent), but `scroll_right` subtracts the half-pane width from
    // `max_content_width` for SBS. Pre-add the half-pane so the arithmetic
    // works out: `max_content_width - half_pane == msg_width - (inner.width - 3)`
    // caps scroll_x exactly at the end of the prose.
    let full_pane_viewport = (inner.width as usize).saturating_sub(3);
    let full_width_contribution = max_full_width_content
        .saturating_sub(full_pane_viewport)
        .saturating_add(content_width);
    let max_content_width = sbs_max_content_width.max(full_width_contribution);

    app.diff_state.max_content_width = max_content_width;

    let scroll_offset = app.diff_state.scroll_offset;
    // Single pass: wrap each logical line once, producing both the visual
    // rows to render and the per-line height used by every row-mapping
    // consumer below, so the two can't disagree.
    let (row_heights, wrapped_lines): (Vec<usize>, Option<Vec<Line>>) = if wrap && content_width > 0
    {
        let mut heights = Vec::with_capacity(visible_lines_unscrolled.len());
        let mut out: Vec<Line> = Vec::new();
        let (left_prefix_blank, right_prefix_blank) = sbs_blank_prefixes(&app.theme, lw);
        for (i, line) in visible_lines_unscrolled.iter().enumerate() {
            let logical_idx = scroll_offset + i;
            match sbs_meta.get(&logical_idx) {
                Some(m) => {
                    let (left_rows, right_rows) = sbs_wrapped_sides(m, content_width);
                    let n = left_rows.len().max(right_rows.len());
                    heights.push(n);
                    let empty_row: Vec<Span> = Vec::new();
                    for k in 0..n {
                        let left_content_row = left_rows.get(k).unwrap_or(&empty_row).clone();
                        let right_content_row = right_rows.get(k).unwrap_or(&empty_row).clone();
                        let left_padded =
                            pad_spans_to_width(left_content_row, content_width, m.left_pad_style);
                        let right_padded =
                            pad_spans_to_width(right_content_row, content_width, m.right_pad_style);
                        let (left_prefix, right_prefix) = if k == 0 {
                            (m.left_prefix.clone(), m.right_prefix.clone())
                        } else {
                            (left_prefix_blank.clone(), right_prefix_blank.clone())
                        };
                        let mut spans = left_prefix;
                        spans.extend(left_padded);
                        spans.extend(right_prefix);
                        spans.extend(right_padded);
                        out.push(Line::from(spans));
                    }
                }
                None => {
                    let rows = wrap_spans(&line.spans, viewport_width);
                    heights.push(rows.len());
                    out.extend(rows.into_iter().map(Line::from));
                }
            }
        }
        (heights, Some(out))
    } else {
        (vec![1; visible_lines_unscrolled.len()], None)
    };
    app.diff_state.visible_line_count = populate_row_to_annotation(
        &mut app.diff_row_to_annotation,
        &row_heights,
        viewport_width,
        inner.height as usize,
        wrap,
        scroll_offset,
    );

    let max_scroll_x = max_content_width.saturating_sub(content_width);
    if app.diff_state.scroll_x > max_scroll_x {
        app.diff_state.scroll_x = max_scroll_x;
    }
    if app.diff_state.wrap_lines {
        app.diff_state.scroll_x = 0;
    }

    let scroll_x = app.diff_state.scroll_x;
    // Only the no-wrap path needs owned per-row copies for the pan/transform;
    // the wrap path has already consumed `visible_lines_unscrolled` by reference.
    let visible_lines: Vec<Line> = match wrapped_lines {
        Some(out) => out,
        None => visible_lines_unscrolled
            .iter()
            .enumerate()
            .map(|(i, line)| {
                if comment_box_row(line).is_some() {
                    line.clone()
                } else {
                    sbs_meta
                        .get(&(scroll_offset + i))
                        .map(|meta| pan_sbs_row(meta, scroll_x, content_width))
                        .unwrap_or_else(|| {
                            if scroll_x == 0 {
                                line.clone()
                            } else {
                                apply_horizontal_scroll(line.clone(), scroll_x)
                            }
                        })
                }
            })
            .collect(),
    };

    // Widths of the rows actually drawn (post-wrap, post-scroll): the overlays
    // fill the space after the real content, so they must not guess it.
    let row_widths: Vec<usize> = visible_lines.iter().map(Line::width).collect();

    let overlay_ctx = crate::ui::diff_view::DiffOverlayPaint {
        inner,
        visible_lines_unscrolled: &visible_lines_unscrolled,
        row_widths: &row_widths,
        row_heights: &row_heights,
        viewport_width: inner.width as usize,
        scroll_x,
        scroll_offset: app.diff_state.scroll_offset,
        theme: &app.theme,
        comment_bars: &comment_bars,
        fixed_gutters: true,
        lineno_width: lw,
        // Side-by-side continuation rows carry a blank-styled prefix from
        // `sbs_blank_prefixes`, so the bar column stays safe to stamp.
        continuation_rows_have_gutter: true,
    };

    // Section-marker row tint (hunk headers + expand/hidden stubs).
    crate::ui::diff_view::paint_section_highlight(frame, &overlay_ctx);

    let diff = Paragraph::new(visible_lines).style(styles::panel_style(&app.theme));
    frame.render_widget(diff, inner);

    paint_cursor_line_highlight(frame, inner, &visible_lines_unscrolled, &row_heights, app);

    // Move the `▶` caret onto the active side for the cursor row.
    paint_sbs_active_side_caret(frame, inner, app, lw, content_width, &row_heights);

    // Painted last so the cell overlay wins over cursor-line bg on overlap.
    if let Some(sel) = app.visual_selection {
        paint_visual_selection_overlay(frame, inner, app, sel, &app.theme);
    }

    // File-section header rules extended to the full viewport width.
    crate::ui::diff_view::paint_file_header_fill(frame, &overlay_ctx);

    // Comment-box overlays painted last so the box + bar always win on their
    // single cells.
    crate::ui::diff_view::paint_comment_box_bar(frame, &overlay_ctx);
    crate::ui::diff_view::paint_comment_box_right_border(frame, &overlay_ctx);

    // Calculate screen position for comment cursor if in Comment mode
    if let Some(cursor_logical_line) = input.cursor_logical_line {
        let scroll_offset = app.diff_state.scroll_offset;
        let visible_lines_count = app.diff_state.visible_line_count.max(1);

        // Check if the cursor line is visible (after scrolling)
        if cursor_logical_line >= scroll_offset
            && cursor_logical_line < scroll_offset + visible_lines_count
        {
            // Calculate screen row - need to account for wrapping
            let logical_offset = cursor_logical_line - scroll_offset;

            let mut visual_row: u16 = 0;
            let viewport_width = inner.width as usize;

            if app.diff_state.wrap_lines && viewport_width > 0 {
                for i in 0..logical_offset {
                    visual_row += row_heights.get(i).copied().unwrap_or(1) as u16;
                }
            } else {
                visual_row = logical_offset as u16;
            }

            let screen_col = inner.x + input.cursor_column;
            let screen_row_abs = inner.y + visual_row;

            app.comment_cursor_screen_pos = Some((screen_col, screen_row_abs));
        }
    }
}

/// Render a single expanded context line in side-by-side mode
fn render_sbs_expanded_context_line(
    lines: &mut Vec<Line<'_>>,
    line_idx: &mut usize,
    expanded_line: &crate::model::DiffLine,
    ctx: &SideBySideContext,
) {
    #[cfg(test)]
    crate::ui::diff_view::EXPANDED_ROWS_BUILT.with(|v| v.set(v.get() + 1));
    let theme = ctx.theme;
    let lw = ctx.lineno_width;
    let content_width = ctx.content_width;
    let indicator = cursor_indicator(*line_idx, ctx.current_line_idx);
    let old_line_num = ctx
        .display_lineno(expanded_line.old_lineno, *line_idx)
        .map(|n| format!("{n:>lw$} "))
        .unwrap_or_else(|| " ".repeat(lw + 1));
    let new_line_num = ctx
        .display_lineno(expanded_line.new_lineno, *line_idx)
        .map(|n| format!("{n:>lw$} "))
        .unwrap_or_else(|| " ".repeat(lw + 1));
    let ec_style = styles::expanded_context_style(theme);
    let window = LineWindow::new(expanded_line, ctx.visible);
    let search = window.search(ctx.search_for(*line_idx));
    let search = as_matcher(&search);
    let content_cell = plain_cell_spans(&window.line.content, ec_style, content_width, search);
    let mut line_spans = vec![
        Span::styled(indicator, styles::current_line_indicator_style(theme)),
        Span::styled(old_line_num.clone(), ec_style),
        Span::styled(" ", ec_style),
    ];
    line_spans.extend(content_cell.clone());
    line_spans.extend([
        Span::styled(" │ ", styles::dim_style(theme)),
        Span::styled(new_line_num.clone(), ec_style),
        Span::styled(" ", ec_style),
    ]);
    line_spans.extend(content_cell);
    lines.push(Line::from(line_spans));

    let dim = styles::dim_style(theme);
    let left_prefix = vec![
        Span::styled(indicator, styles::current_line_indicator_style(theme)),
        Span::styled(old_line_num, ec_style),
        Span::styled(" ", ec_style),
    ];
    let right_prefix = vec![
        Span::styled(" │ ", dim),
        Span::styled(new_line_num, ec_style),
        Span::styled(" ", ec_style),
    ];
    let mut content = vec![Span::styled(window.line.content.clone(), ec_style)];
    if let Some((needle, hl)) = search {
        content = apply_search_highlight_spans(content, needle, hl);
    }
    ctx.sbs_meta.borrow_mut().insert(
        *line_idx,
        SbsRowMeta {
            left_content: content.clone(),
            right_content: content,
            left_prefix,
            right_prefix,
            left_pad_style: ec_style,
            right_pad_style: ec_style,
            left_cut: window.cut,
            right_cut: window.cut,
        },
    );
    *line_idx += 1;
}

/// Process and render all diff lines in a hunk for side-by-side view
/// Returns (new_line_idx, optional cursor info for inline comment input)
fn render_hunk_lines_side_by_side(
    hunk_lines: &[crate::model::DiffLine],
    word_ranges: Option<&[Option<ChangedRanges>]>,
    line_comments: &std::collections::HashMap<u32, Vec<crate::model::Comment>>,
    ctx: &SideBySideContext,
    file_idx: usize,
    mut line_idx: usize,
    lines: &mut Vec<Line>,
) -> (usize, Option<SideBySideCursorInfo>) {
    let mut i = 0;
    let mut cursor_info_out: Option<SideBySideCursorInfo> = None;

    // A commit message is a synthetic "added" file; its lines are Context so
    // the unified view renders them neutrally. In side-by-side that would
    // duplicate the message across both columns, so render it right-side only
    // as an addition instead.
    let is_commit_msg = ctx
        .app
        .diff_files
        .get(file_idx)
        .is_some_and(|f| f.is_commit_message);

    while i < hunk_lines.len() {
        let diff_line = &hunk_lines[i];

        match diff_line.origin {
            LineOrigin::Context if is_commit_msg => {
                let (new_line_idx, cursor_info) = render_commit_message_line_side_by_side(
                    diff_line,
                    line_comments,
                    ctx,
                    file_idx,
                    line_idx,
                    lines,
                );
                line_idx = new_line_idx;
                if cursor_info.is_some() {
                    cursor_info_out = cursor_info;
                }
                i += 1;
            }
            LineOrigin::Context => {
                let (new_line_idx, cursor_info) = render_context_line_side_by_side(
                    diff_line,
                    line_comments,
                    ctx,
                    file_idx,
                    line_idx,
                    lines,
                );
                line_idx = new_line_idx;
                if cursor_info.is_some() {
                    cursor_info_out = cursor_info;
                }
                i += 1;
            }
            LineOrigin::Deletion => {
                let (new_line_idx, lines_processed, cursor_info) =
                    render_deletion_addition_pair_side_by_side(
                        hunk_lines,
                        word_ranges,
                        i,
                        line_comments,
                        ctx,
                        file_idx,
                        line_idx,
                        lines,
                    );
                line_idx = new_line_idx;
                if cursor_info.is_some() {
                    cursor_info_out = cursor_info;
                }
                i = lines_processed;
            }
            LineOrigin::Addition => {
                let (new_line_idx, cursor_info) = render_standalone_addition_side_by_side(
                    diff_line,
                    line_comments,
                    ctx,
                    file_idx,
                    line_idx,
                    lines,
                );
                line_idx = new_line_idx;
                if cursor_info.is_some() {
                    cursor_info_out = cursor_info;
                }
                i += 1;
            }
        }
    }
    (line_idx, cursor_info_out)
}

/// Render a context line (appears on both sides)
/// Returns (new_line_idx, optional cursor info for inline comment input)
fn render_context_line_side_by_side(
    diff_line: &crate::model::DiffLine,
    line_comments: &std::collections::HashMap<u32, Vec<crate::model::Comment>>,
    ctx: &SideBySideContext,
    file_idx: usize,
    mut line_idx: usize,
    lines: &mut Vec<Line>,
) -> (usize, Option<SideBySideCursorInfo>) {
    if ctx.is_visible(line_idx) {
        let w = ctx.lineno_width;
        let old_line_num = ctx
            .display_lineno(diff_line.old_lineno, line_idx)
            .map(|n| format!("{n:>w$}"))
            .unwrap_or_else(|| " ".repeat(w));
        let new_line_num = ctx
            .display_lineno(diff_line.new_lineno, line_idx)
            .map(|n| format!("{n:>w$}"))
            .unwrap_or_else(|| " ".repeat(w));

        let indicator = cursor_indicator(line_idx, ctx.current_line_idx);

        let mut spans = vec![
            Span::styled(indicator, styles::current_line_indicator_style(ctx.theme)),
            Span::styled(format!("{old_line_num} "), styles::dim_style(ctx.theme)),
            Span::styled(" ".to_string(), styles::diff_context_style(ctx.theme)),
        ];

        let window = LineWindow::new(diff_line, ctx.visible);
        let diff_line: &DiffLine = &window.line;
        let search = window.search(ctx.search_for(line_idx));
        let search = as_matcher(&search);
        let content_cell = if let Some(ref highlighted) = diff_line.highlighted_spans {
            searched_cell_spans(
                highlighted,
                ctx.content_width,
                styles::diff_context_style(ctx.theme),
                search,
            )
        } else {
            plain_cell_spans(
                &diff_line.content,
                styles::diff_context_style(ctx.theme),
                ctx.content_width,
                search,
            )
        };

        // Left side content - use syntax highlighting if available
        spans.extend(content_cell.clone());

        // Separator
        spans.push(Span::styled(" │ ", styles::dim_style(ctx.theme)));
        spans.push(Span::styled(
            format!("{new_line_num} "),
            styles::dim_style(ctx.theme),
        ));
        spans.push(Span::styled(
            " ".to_string(),
            styles::diff_context_style(ctx.theme),
        ));

        // Right side content - use same highlighting
        spans.extend(content_cell);

        lines.push(Line::from(spans));

        let content =
            content_spans_for_diff_line(ctx.theme, diff_line, LineOrigin::Context, search, None);
        let ctx_style = styles::diff_context_style(ctx.theme);
        let (lp, rp) = sbs_row_prefixes(
            ctx.theme,
            indicator,
            SideSpec {
                lineno: ctx.display_lineno(diff_line.old_lineno, line_idx),
                marker: " ",
                marker_style: ctx_style,
                stage: ' ',
            },
            SideSpec {
                lineno: ctx.display_lineno(diff_line.new_lineno, line_idx),
                marker: " ",
                marker_style: ctx_style,
                stage: ' ',
            },
            w,
        );
        ctx.sbs_meta.borrow_mut().insert(
            line_idx,
            SbsRowMeta {
                left_content: content.clone(),
                right_content: content,
                left_prefix: lp,
                right_prefix: rp,
                left_pad_style: ctx_style,
                right_pad_style: ctx_style,
                left_cut: window.cut,
                right_cut: window.cut,
            },
        );
    } else {
        lines.push(Line::default());
    }
    line_idx += 1;

    // Add comments if any
    let mut cursor_info_out: Option<SideBySideCursorInfo> = None;
    let source_line_row = line_idx.saturating_sub(1);
    // A context row exists on both sides, so comments anchored to either
    // line number render beneath it (Old first, matching unified mode).
    for (line_no, side) in [
        (diff_line.old_lineno, LineSide::Old),
        (diff_line.new_lineno, LineSide::New),
    ] {
        let Some(line_no) = line_no else { continue };
        let (next_idx, cursor_info) = add_comments_to_line(
            line_no,
            line_comments,
            side,
            ctx,
            file_idx,
            source_line_row,
            line_idx,
            lines,
        );
        line_idx = next_idx;
        cursor_info_out = cursor_info_out.or(cursor_info);
        if let Some(file) = ctx.app.diff_files.get(file_idx) {
            line_idx = add_remote_threads_to_line(
                line_no,
                side,
                ctx,
                file.display_path(),
                source_line_row,
                line_idx,
                lines,
            );
        }
    }

    (line_idx, cursor_info_out)
}

/// Render paired deletions and additions side-by-side
/// Returns (line_idx, skip_count, optional cursor info for inline comment input)
#[allow(clippy::too_many_arguments)]
fn render_deletion_addition_pair_side_by_side(
    hunk_lines: &[crate::model::DiffLine],
    word_ranges: Option<&[Option<ChangedRanges>]>,
    start_idx: usize,
    line_comments: &std::collections::HashMap<u32, Vec<crate::model::Comment>>,
    ctx: &SideBySideContext,
    file_idx: usize,
    mut line_idx: usize,
    lines: &mut Vec<Line>,
) -> (usize, usize, Option<SideBySideCursorInfo>) {
    // Find the range of consecutive deletions
    let mut del_end = start_idx + 1;
    while del_end < hunk_lines.len() && hunk_lines[del_end].origin == LineOrigin::Deletion {
        del_end += 1;
    }

    // Find the range of consecutive additions following the deletions
    let add_start = del_end;
    let mut add_end = add_start;
    while add_end < hunk_lines.len() && hunk_lines[add_end].origin == LineOrigin::Addition {
        add_end += 1;
    }

    let del_count = del_end - start_idx;
    let add_count = add_end - add_start;
    let max_lines = del_count.max(add_count);
    let mut cursor_info_out: Option<SideBySideCursorInfo> = None;

    // Render each pair of deletion/addition
    for offset in 0..max_lines {
        let del_opt = (offset < del_count).then(|| &hunk_lines[start_idx + offset]);
        let add_opt = (offset < add_count).then(|| &hunk_lines[add_start + offset]);
        let changed_at = |idx: usize| {
            word_ranges
                .and_then(|ranges| ranges.get(idx))
                .and_then(Option::as_deref)
        };
        if ctx.is_visible(line_idx) {
            let del_window = del_opt.map(|line| LineWindow::new(line, ctx.visible));
            let add_window = add_opt.map(|line| LineWindow::new(line, ctx.visible));
            let del_opt = del_window.as_ref().map(|window| &*window.line);
            let add_opt = add_window.as_ref().map(|window| &*window.line);
            let del_changed = del_window
                .as_ref()
                .and_then(|window| window.changed(changed_at(start_idx + offset)));
            let add_changed = add_window
                .as_ref()
                .and_then(|window| window.changed(changed_at(add_start + offset)));
            let search = ctx.search_for(line_idx);
            let del_search = del_window.as_ref().and_then(|window| window.search(search));
            let del_search = as_matcher(&del_search);
            let add_search = add_window.as_ref().and_then(|window| window.search(search));
            let add_search = as_matcher(&add_search);

            let indicator = cursor_indicator(line_idx, ctx.current_line_idx);

            let mut spans = vec![Span::styled(
                indicator,
                styles::current_line_indicator_style(ctx.theme),
            )];

            // Left side (deletion)
            if let Some(del_line) = del_opt {
                add_deletion_spans(
                    ctx.theme,
                    &mut spans,
                    del_line,
                    ctx.content_width,
                    ctx.lineno_width,
                    ctx.display_lineno(del_line.old_lineno, line_idx),
                    del_search,
                    del_changed,
                );
            } else {
                add_empty_column_spans(&mut spans, ctx.content_width, ctx.lineno_width);
            }

            spans.push(Span::styled(" │ ", styles::dim_style(ctx.theme)));

            // Right side (addition)
            if let Some(add_line) = add_opt {
                add_addition_spans(
                    ctx.theme,
                    &mut spans,
                    add_line,
                    ctx.content_width,
                    ctx.lineno_width,
                    ctx.display_lineno(add_line.new_lineno, line_idx),
                    add_search,
                    add_changed,
                );
            } else {
                add_empty_column_spans(&mut spans, ctx.content_width, ctx.lineno_width);
            }

            lines.push(Line::from(spans));

            let w = ctx.lineno_width;
            let (left_content, left_pad, left_marker, left_lineno, left_marker_style) =
                match del_opt {
                    Some(dl) => (
                        content_spans_for_diff_line(
                            ctx.theme,
                            dl,
                            LineOrigin::Deletion,
                            del_search,
                            del_changed,
                        ),
                        column_pad_style(ctx.theme, dl, LineOrigin::Deletion),
                        "▌",
                        ctx.display_lineno(dl.old_lineno, line_idx),
                        styles::diff_marker_style(
                            ctx.theme,
                            LineOrigin::Deletion,
                            dl.highlighted_spans.is_some(),
                        ),
                    ),
                    None => (Vec::new(), Style::default(), " ", None, Style::default()),
                };
            let (right_content, right_pad, right_marker, right_lineno, right_marker_style) =
                match add_opt {
                    Some(al) => (
                        content_spans_for_diff_line(
                            ctx.theme,
                            al,
                            LineOrigin::Addition,
                            add_search,
                            add_changed,
                        ),
                        column_pad_style(ctx.theme, al, LineOrigin::Addition),
                        "▌",
                        ctx.display_lineno(al.new_lineno, line_idx),
                        styles::diff_marker_style(
                            ctx.theme,
                            LineOrigin::Addition,
                            al.highlighted_spans.is_some(),
                        ),
                    ),
                    None => (Vec::new(), Style::default(), " ", None, Style::default()),
                };
            let (lp, rp) = sbs_row_prefixes(
                ctx.theme,
                indicator,
                SideSpec {
                    lineno: left_lineno,
                    marker: left_marker,
                    marker_style: left_marker_style,
                    stage: del_opt.map_or(' ', stage_cell),
                },
                SideSpec {
                    lineno: right_lineno,
                    marker: right_marker,
                    marker_style: right_marker_style,
                    stage: add_opt.map_or(' ', stage_cell),
                },
                w,
            );
            ctx.sbs_meta.borrow_mut().insert(
                line_idx,
                SbsRowMeta {
                    left_content,
                    right_content,
                    left_prefix: lp,
                    right_prefix: rp,
                    left_pad_style: left_pad,
                    right_pad_style: right_pad,
                    left_cut: del_window.as_ref().map_or_else(Cut::default, |w| w.cut),
                    right_cut: add_window.as_ref().map_or_else(Cut::default, |w| w.cut),
                },
            );
        } else {
            lines.push(Line::default());
        }
        line_idx += 1;

        let source_line_row = line_idx.saturating_sub(1);
        // Add comments for deletion
        if let Some(del_line) = del_opt
            && let Some(old_ln) = del_line.old_lineno
        {
            let (new_line_idx, cursor_info) = add_comments_to_line(
                old_ln,
                line_comments,
                LineSide::Old,
                ctx,
                file_idx,
                source_line_row,
                line_idx,
                lines,
            );
            line_idx = new_line_idx;
            if cursor_info.is_some() {
                cursor_info_out = cursor_info;
            }
            if let Some(file) = ctx.app.diff_files.get(file_idx) {
                line_idx = add_remote_threads_to_line(
                    old_ln,
                    LineSide::Old,
                    ctx,
                    file.display_path(),
                    source_line_row,
                    line_idx,
                    lines,
                );
            }
        }

        // Add comments for addition
        if let Some(add_line) = add_opt
            && let Some(new_ln) = add_line.new_lineno
        {
            let (new_line_idx, cursor_info) = add_comments_to_line(
                new_ln,
                line_comments,
                LineSide::New,
                ctx,
                file_idx,
                source_line_row,
                line_idx,
                lines,
            );
            line_idx = new_line_idx;
            if cursor_info.is_some() {
                cursor_info_out = cursor_info;
            }
            if let Some(file) = ctx.app.diff_files.get(file_idx) {
                line_idx = add_remote_threads_to_line(
                    new_ln,
                    LineSide::New,
                    ctx,
                    file.display_path(),
                    source_line_row,
                    line_idx,
                    lines,
                );
            }
        }
    }

    (line_idx, add_end, cursor_info_out)
}

/// Render a standalone addition (no matching deletion)
/// Returns (new_line_idx, optional cursor info for inline comment input)
fn render_standalone_addition_side_by_side(
    diff_line: &crate::model::DiffLine,
    line_comments: &std::collections::HashMap<u32, Vec<crate::model::Comment>>,
    ctx: &SideBySideContext,
    file_idx: usize,
    mut line_idx: usize,
    lines: &mut Vec<Line>,
) -> (usize, Option<SideBySideCursorInfo>) {
    if ctx.is_visible(line_idx) {
        let indicator = cursor_indicator(line_idx, ctx.current_line_idx);

        let window = LineWindow::new(diff_line, ctx.visible);
        let diff_line: &DiffLine = &window.line;
        let search = window.search(ctx.search_for(line_idx));
        let search = as_matcher(&search);

        let mut spans = vec![Span::styled(
            indicator,
            styles::current_line_indicator_style(ctx.theme),
        )];
        add_empty_column_spans(&mut spans, ctx.content_width, ctx.lineno_width);
        spans.push(Span::styled(" │ ", styles::dim_style(ctx.theme)));
        add_addition_spans(
            ctx.theme,
            &mut spans,
            diff_line,
            ctx.content_width,
            ctx.lineno_width,
            ctx.display_lineno(diff_line.new_lineno, line_idx),
            search,
            None,
        );

        lines.push(Line::from(spans));

        let w = ctx.lineno_width;
        let right_content =
            content_spans_for_diff_line(ctx.theme, diff_line, LineOrigin::Addition, search, None);
        let right_pad = column_pad_style(ctx.theme, diff_line, LineOrigin::Addition);
        let (lp, rp) = sbs_row_prefixes(
            ctx.theme,
            indicator,
            SideSpec {
                lineno: None,
                marker: " ",
                marker_style: Style::default(),
                stage: ' ',
            },
            SideSpec {
                lineno: ctx.display_lineno(diff_line.new_lineno, line_idx),
                marker: "▌",
                marker_style: styles::diff_marker_style(
                    ctx.theme,
                    LineOrigin::Addition,
                    diff_line.highlighted_spans.is_some(),
                ),
                stage: stage_cell(diff_line),
            },
            w,
        );
        ctx.sbs_meta.borrow_mut().insert(
            line_idx,
            SbsRowMeta {
                left_content: Vec::new(),
                right_content,
                left_prefix: lp,
                right_prefix: rp,
                left_pad_style: Style::default(),
                right_pad_style: right_pad,
                left_cut: Cut::default(),
                right_cut: window.cut,
            },
        );
    } else {
        lines.push(Line::default());
    }
    line_idx += 1;

    // Add comments if any
    let mut cursor_info_out: Option<SideBySideCursorInfo> = None;
    let source_line_row = line_idx.saturating_sub(1);
    if let Some(new_ln) = diff_line.new_lineno {
        let (new_line_idx, cursor_info) = add_comments_to_line(
            new_ln,
            line_comments,
            LineSide::New,
            ctx,
            file_idx,
            source_line_row,
            line_idx,
            lines,
        );
        line_idx = new_line_idx;
        cursor_info_out = cursor_info;
        if let Some(file) = ctx.app.diff_files.get(file_idx) {
            line_idx = add_remote_threads_to_line(
                new_ln,
                LineSide::New,
                ctx,
                file.display_path(),
                source_line_row,
                line_idx,
                lines,
            );
        }
    }

    (line_idx, cursor_info_out)
}

/// Render a commit-message line in side-by-side mode. The commit message is a
/// synthetic "added" file, but visually it is prose, not code: delta renders it
/// as a full-width block, not confined to a diff column. So we emit a single
/// full-width, left-aligned, neutrally-styled line with no column split, diff
/// coloring, or per-column line numbers. It is deliberately NOT inserted into
/// `sbs_meta`, so the wrap path falls through to the full-width wrapping branch.
fn render_commit_message_line_side_by_side(
    diff_line: &crate::model::DiffLine,
    line_comments: &std::collections::HashMap<u32, Vec<crate::model::Comment>>,
    ctx: &SideBySideContext,
    file_idx: usize,
    mut line_idx: usize,
    lines: &mut Vec<Line>,
) -> (usize, Option<SideBySideCursorInfo>) {
    let ctx_style = styles::diff_context_style(ctx.theme);

    if ctx.is_visible(line_idx) {
        let indicator = cursor_indicator(line_idx, ctx.current_line_idx);
        let mut spans = vec![Span::styled(
            indicator,
            styles::current_line_indicator_style(ctx.theme),
        )];
        // Git-style two-space indent, then the message text at full width. A
        // search needle highlights within the message exactly like it would on
        // ordinary rows; feed it through `apply_search_highlight_text` so the
        // overlay need not know about commit-message geometry.
        spans.push(Span::styled("  ".to_string(), ctx_style));
        let search = ctx.search_for(line_idx);
        let content_spans = match search {
            Some((needle, hl)) => {
                apply_search_highlight_text(&diff_line.content, ctx_style, needle, hl)
                    .map(|pairs| {
                        pairs
                            .into_iter()
                            .map(|(style, text)| Span::styled(text, style))
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_else(|| vec![Span::styled(diff_line.content.clone(), ctx_style)])
            }
            None => vec![Span::styled(diff_line.content.clone(), ctx_style)],
        };
        spans.extend(content_spans);

        lines.push(Line::from(spans));
    } else {
        lines.push(Line::default());
    }
    // Track the prose width so `max_content_width` and `scroll_right` can
    // cap horizontal scroll at the real end of the full-width prose (`full_pane_viewport`
    // already reserves the 3-column indicator + 2-space indent).
    let msg_width = diff_line.content.width();
    let mut max_full = ctx.max_full_width_content.borrow_mut();
    if msg_width > *max_full {
        *max_full = msg_width;
    }
    drop(max_full);
    line_idx += 1;

    let mut cursor_info_out: Option<SideBySideCursorInfo> = None;
    let source_line_row = line_idx.saturating_sub(1);
    if let Some(new_ln) = diff_line.new_lineno {
        let (new_line_idx, cursor_info) = add_comments_to_line(
            new_ln,
            line_comments,
            LineSide::New,
            ctx,
            file_idx,
            source_line_row,
            line_idx,
            lines,
        );
        line_idx = new_line_idx;
        cursor_info_out = cursor_info;
        if let Some(file) = ctx.app.diff_files.get(file_idx) {
            line_idx = add_remote_threads_to_line(
                new_ln,
                LineSide::New,
                ctx,
                file.display_path(),
                source_line_row,
                line_idx,
                lines,
            );
        }
    }

    (line_idx, cursor_info_out)
}

/// Add deletion line spans to the spans vector
#[allow(clippy::too_many_arguments)]
fn add_deletion_spans(
    theme: &Theme,
    spans: &mut Vec<Span>,
    diff_line: &crate::model::DiffLine,
    content_width: usize,
    lw: usize,
    display_lineno: Option<u32>,
    search: Option<(&dyn SearchMatcher, Style)>,
    changed: Changed,
) {
    spans.push(Span::styled(
        line_number_cell(display_lineno, lw, stage_cell(diff_line)),
        styles::dim_style(theme),
    ));
    spans.push(Span::styled(
        "▌".to_string(),
        styles::diff_marker_style(
            theme,
            LineOrigin::Deletion,
            diff_line.highlighted_spans.is_some(),
        ),
    ));

    // Use syntax highlighting if available
    if let Some(ref highlighted) = diff_line.highlighted_spans {
        let syntax_pad_style = Style::default().fg(theme.diff_del).bg(theme.syntax_del_bg);
        let patched: Vec<(Style, String)> = highlighted
            .iter()
            .map(|(s, t)| {
                (
                    styles::patch_highlighted_span_bg(*s, theme, LineOrigin::Deletion),
                    t.clone(),
                )
            })
            .collect();
        let patched = emphasize_changed(theme, diff_line, LineOrigin::Deletion, patched, changed);
        let content_spans = searched_cell_spans(&patched, content_width, syntax_pad_style, search);
        spans.extend(content_spans);
    } else if changed.is_some() {
        let style = styles::diff_del_style(theme);
        let pairs = vec![(style, diff_line.content.clone())];
        let pairs = emphasize_changed(theme, diff_line, LineOrigin::Deletion, pairs, changed);
        spans.extend(searched_cell_spans(&pairs, content_width, style, search));
    } else {
        spans.extend(plain_cell_spans(
            &diff_line.content,
            styles::diff_del_style(theme),
            content_width,
            search,
        ));
    }
}

/// Add addition line spans to the spans vector
#[allow(clippy::too_many_arguments)]
fn add_addition_spans(
    theme: &Theme,
    spans: &mut Vec<Span>,
    diff_line: &crate::model::DiffLine,
    content_width: usize,
    lw: usize,
    display_lineno: Option<u32>,
    search: Option<(&dyn SearchMatcher, Style)>,
    changed: Changed,
) {
    spans.push(Span::styled(
        line_number_cell(display_lineno, lw, stage_cell(diff_line)),
        styles::dim_style(theme),
    ));
    spans.push(Span::styled(
        "▌".to_string(),
        styles::diff_marker_style(
            theme,
            LineOrigin::Addition,
            diff_line.highlighted_spans.is_some(),
        ),
    ));

    // Use syntax highlighting if available
    if let Some(ref highlighted) = diff_line.highlighted_spans {
        let syntax_pad_style = Style::default().fg(theme.diff_add).bg(theme.syntax_add_bg);
        let patched: Vec<(Style, String)> = highlighted
            .iter()
            .map(|(s, t)| {
                (
                    styles::patch_highlighted_span_bg(*s, theme, LineOrigin::Addition),
                    t.clone(),
                )
            })
            .collect();
        let patched = emphasize_changed(theme, diff_line, LineOrigin::Addition, patched, changed);
        let content_spans = searched_cell_spans(&patched, content_width, syntax_pad_style, search);
        spans.extend(content_spans);
    } else if changed.is_some() {
        let style = styles::diff_add_style(theme);
        let pairs = vec![(style, diff_line.content.clone())];
        let pairs = emphasize_changed(theme, diff_line, LineOrigin::Addition, pairs, changed);
        spans.extend(searched_cell_spans(&pairs, content_width, style, search));
    } else {
        spans.extend(plain_cell_spans(
            &diff_line.content,
            styles::diff_add_style(theme),
            content_width,
            search,
        ));
    }
}

/// Add empty column spans (for when one side has no content)
fn add_empty_column_spans(spans: &mut Vec<Span>, content_width: usize, lw: usize) {
    // line_num(lw) + space(1) + prefix(1) + content
    spans.push(Span::styled(
        " ".repeat(lw + 1 + 1 + content_width),
        Style::default(),
    ));
}

/// Add comments for a specific line.
/// Returns (new_line_idx, optional cursor info for inline comment input)
/// Render remote review threads anchored at this `(file, line, side)`
/// position into the side-by-side rendering. Mirrors the unified-view
/// helper but uses the side-by-side cursor indicator path.
fn add_remote_threads_to_line(
    line_num: u32,
    side: LineSide,
    ctx: &SideBySideContext,
    file_path: &std::path::Path,
    source_line_row: usize,
    mut line_idx: usize,
    lines: &mut Vec<Line>,
) -> usize {
    let visibility = ctx.app.session.remote_comments_visibility;
    for &thread_idx in ctx
        .app
        .remote_threads_at(&ctx.remote_index, file_path, line_num, side)
        .iter()
    {
        let thread = &ctx.app.forge_review_threads[thread_idx];
        let Some(muted) = visibility.render_decision(thread) else {
            continue;
        };
        let thread_lines = comment_panel::format_remote_thread_lines(
            ctx.theme,
            thread,
            muted,
            ctx.app.forge_kind(),
        );
        let box_extra_indent = ctx.lineno_width.saturating_sub(4);
        for mut comment_line in thread_lines {
            crate::ui::diff_view::indent_comment_box_line(&mut comment_line, box_extra_indent);
            let indicator = cursor_indicator(line_idx, ctx.current_line_idx);
            comment_line.spans.insert(
                0,
                Span::styled(indicator, styles::current_line_indicator_style(ctx.theme)),
            );
            lines.push(comment_line);
            line_idx += 1;
        }
        let side_rows = match side {
            LineSide::Old => ctx.old_line_rows.borrow(),
            LineSide::New => ctx.new_line_rows.borrow(),
        };
        crate::ui::diff_view::push_comment_bar(
            &mut ctx.comment_bars.borrow_mut(),
            source_line_row,
            Some(crate::model::LineRange::single(line_num)),
            &side_rows,
        );
    }
    line_idx
}

#[allow(clippy::too_many_arguments)]
fn add_comments_to_line(
    line_num: u32,
    line_comments: &std::collections::HashMap<u32, Vec<crate::model::Comment>>,
    side: LineSide,
    ctx: &SideBySideContext,
    file_idx: usize,
    source_line_row: usize,
    mut line_idx: usize,
    lines: &mut Vec<Line>,
) -> (usize, Option<SideBySideCursorInfo>) {
    // Check if we're adding/editing a comment on this line and side
    let is_line_comment_mode = ctx.comment_input_mode
        && file_idx == ctx.current_file_idx
        && ctx.comment_line == Some((line_num, side));
    let mut cursor_info_out: Option<SideBySideCursorInfo> = None;
    match side {
        LineSide::Old => {
            ctx.old_line_rows
                .borrow_mut()
                .insert(line_num, source_line_row);
        }
        LineSide::New => {
            ctx.new_line_rows
                .borrow_mut()
                .insert(line_num, source_line_row);
        }
    }
    let box_extra_indent = ctx.lineno_width.saturating_sub(4);
    let inline_comment_width = ctx.panel_width.saturating_sub(1);

    if let Some(comments) = line_comments.get(&line_num) {
        for comment in comments {
            let comment_side = comment.side.unwrap_or(LineSide::New);
            if ((side == LineSide::Old && comment_side == LineSide::Old)
                || (side == LineSide::New && comment_side != LineSide::Old))
                && ctx.app.comment_visible(comment)
            {
                // Check if this comment is being edited
                let is_being_edited =
                    is_line_comment_mode && ctx.editing_comment_id == Some(comment.id.as_str());

                if is_being_edited {
                    // Render inline input instead
                    let line_range = ctx
                        .comment_line_range
                        .or_else(|| Some(LineRange::single(line_num)));
                    let (input_lines, cursor_info) = comment_panel::format_comment_input_lines(
                        ctx.theme,
                        comment_type_presentation(ctx.app, &ctx.comment_type),
                        ctx.comment_buffer,
                        ctx.comment_cursor,
                        line_range,
                        true,
                        inline_comment_width,
                        ctx.app
                            .comment_vim_mode_label()
                            .as_ref()
                            .map(|(t, w)| (t.as_str(), *w)),
                        ctx.app.supports_keyboard_enhancement,
                    );
                    let box_end = line_idx + input_lines.len().saturating_sub(1);
                    let annotations_replaced = App::comment_display_lines(comment, ctx.panel_width);
                    cursor_info_out = Some((
                        line_idx + cursor_info.line_offset,
                        1 + box_extra_indent as u16 + cursor_info.column,
                        line_idx,
                        box_end,
                        annotations_replaced,
                    ));

                    for mut input_line in input_lines {
                        crate::ui::diff_view::indent_comment_box_line(
                            &mut input_line,
                            box_extra_indent,
                        );
                        let indicator = cursor_indicator(line_idx, ctx.current_line_idx);
                        input_line.spans.insert(
                            0,
                            Span::styled(
                                indicator,
                                styles::current_line_indicator_style(ctx.theme),
                            ),
                        );
                        lines.push(input_line);
                        line_idx += 1;
                    }
                    let side_rows = match side {
                        LineSide::Old => ctx.old_line_rows.borrow(),
                        LineSide::New => ctx.new_line_rows.borrow(),
                    };
                    crate::ui::diff_view::push_comment_bar(
                        &mut ctx.comment_bars.borrow_mut(),
                        source_line_row,
                        line_range,
                        &side_rows,
                    );
                } else {
                    let line_range = comment
                        .line_range
                        .or_else(|| Some(LineRange::single(line_num)));
                    let rows = App::comment_display_lines(comment, ctx.panel_width);
                    // The bar is recorded either way: it is painted above the
                    // box, so it can be on screen while the box itself is not.
                    if !ctx.box_visible(line_idx, rows) {
                        skip_comment_box(lines, &mut line_idx, rows);
                    } else {
                        let comment_lines = comment_panel::format_comment_lines(
                            ctx.theme,
                            comment_type_presentation(ctx.app, &comment.comment_type),
                            &comment.content,
                            line_range,
                            inline_comment_width,
                            (comment.author != ctx.app.username).then_some(comment.author.as_str()),
                        );
                        for mut comment_line in comment_lines {
                            crate::ui::diff_view::indent_comment_box_line(
                                &mut comment_line,
                                box_extra_indent,
                            );
                            let indicator = cursor_indicator(line_idx, ctx.current_line_idx);
                            comment_line.spans.insert(
                                0,
                                Span::styled(
                                    indicator,
                                    styles::current_line_indicator_style(ctx.theme),
                                ),
                            );
                            lines.push(comment_line);
                            line_idx += 1;
                        }
                    }
                    let side_rows = match side {
                        LineSide::Old => ctx.old_line_rows.borrow(),
                        LineSide::New => ctx.new_line_rows.borrow(),
                    };
                    crate::ui::diff_view::push_comment_bar(
                        &mut ctx.comment_bars.borrow_mut(),
                        source_line_row,
                        line_range,
                        &side_rows,
                    );
                }
            }
        }
    }

    // Render inline input for new line comment
    if is_line_comment_mode && ctx.editing_comment_id.is_none() {
        let line_range = ctx
            .comment_line_range
            .or_else(|| Some(LineRange::single(line_num)));
        let (input_lines, cursor_info) = comment_panel::format_comment_input_lines(
            ctx.theme,
            comment_type_presentation(ctx.app, &ctx.comment_type),
            ctx.comment_buffer,
            ctx.comment_cursor,
            line_range,
            false,
            inline_comment_width,
            ctx.app
                .comment_vim_mode_label()
                .as_ref()
                .map(|(t, w)| (t.as_str(), *w)),
            ctx.app.supports_keyboard_enhancement,
        );
        let box_end = line_idx + input_lines.len().saturating_sub(1);
        cursor_info_out = Some((
            line_idx + cursor_info.line_offset,
            1 + box_extra_indent as u16 + cursor_info.column,
            line_idx,
            box_end,
            0,
        ));

        for mut input_line in input_lines {
            crate::ui::diff_view::indent_comment_box_line(&mut input_line, box_extra_indent);
            let indicator = cursor_indicator(line_idx, ctx.current_line_idx);
            input_line.spans.insert(
                0,
                Span::styled(indicator, styles::current_line_indicator_style(ctx.theme)),
            );
            lines.push(input_line);
            line_idx += 1;
        }
        let side_rows = match side {
            LineSide::Old => ctx.old_line_rows.borrow(),
            LineSide::New => ctx.new_line_rows.borrow(),
        };
        crate::ui::diff_view::push_comment_bar(
            &mut ctx.comment_bars.borrow_mut(),
            source_line_row,
            line_range,
            &side_rows,
        );
    }

    (line_idx, cursor_info_out)
}

#[cfg(test)]
mod remote_comments_side_by_side_snapshot_tests {
    //! Render-snapshot tests for inline remote review threads in the
    //! side-by-side diff view. Confirms the badge appears at least once
    //! when a thread is active and is hidden under `:comments hide`.
    use crate::app::{App, DiffSource, DiffViewMode, InputMode, PullRequestDiffSource};
    use crate::error::Result as TuicrResult;
    use crate::error::TuicrError;
    use crate::forge::remote_comments::{
        PrCommentsVisibility, RemoteCommentSide, RemoteReviewComment, RemoteReviewThread,
    };
    use crate::forge::traits::{ForgeRepository, PrSessionKey};
    use crate::model::{
        DiffFile, DiffHunk, DiffLine, FileStatus, LineOrigin, LineSide, ReviewSession,
        SessionDiffSource, StageState,
    };
    use crate::syntax::SyntaxHighlighter;
    use crate::theme::Theme;
    use crate::ui::render;
    use crate::vcs::traits::{VcsBackend, VcsChangeStatus, VcsInfo, VcsType};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::buffer::Buffer;
    use ratatui::layout::Rect;
    use std::path::{Path, PathBuf};
    use unicode_width::UnicodeWidthStr;

    struct SnapshotVcs {
        info: VcsInfo,
    }

    impl VcsBackend for SnapshotVcs {
        fn info(&self) -> &VcsInfo {
            &self.info
        }
        fn get_working_tree_diff(
            &self,
            _highlighter: &SyntaxHighlighter,
        ) -> TuicrResult<Vec<DiffFile>> {
            Err(TuicrError::NoChanges)
        }
        fn fetch_context_lines(
            &self,
            _file_path: &Path,
            _file_status: FileStatus,
            _ref_commit: Option<&str>,
            _start_line: u32,
            _end_line: u32,
        ) -> TuicrResult<Vec<DiffLine>> {
            Ok(Vec::new())
        }
        fn get_change_status(&self) -> TuicrResult<VcsChangeStatus> {
            Ok(VcsChangeStatus {
                staged: false,
                unstaged: false,
            })
        }
        fn file_line_count(
            &self,
            _file_path: &Path,
            _file_status: FileStatus,
            _ref_commit: Option<&str>,
        ) -> TuicrResult<u32> {
            Ok(0)
        }
    }

    fn repo() -> ForgeRepository {
        ForgeRepository::github("github.com", "agavra", "tuicr")
    }

    fn sample_diff_file() -> DiffFile {
        let lines = vec![
            DiffLine {
                origin: LineOrigin::Context,
                content: "first".to_string(),
                old_lineno: Some(1),
                new_lineno: Some(1),
                raw_content: None,
                highlighted_spans: None,
                stage: None,
            },
            DiffLine {
                origin: LineOrigin::Addition,
                content: "second".to_string(),
                old_lineno: None,
                new_lineno: Some(2),
                raw_content: None,
                highlighted_spans: None,
                stage: None,
            },
        ];
        let hunk = DiffHunk {
            header: "@@ -1,1 +1,2 @@".to_string(),
            lines,
            old_start: 1,
            old_count: 1,
            new_start: 1,
            new_count: 2,
        };
        let hunks = vec![hunk];
        let content_hash = DiffFile::compute_content_hash(&hunks);
        DiffFile {
            is_unavailable: false,
            old_path: Some(PathBuf::from("src/lib.rs")),
            new_path: Some(PathBuf::from("src/lib.rs")),
            status: FileStatus::Modified,
            hunks,
            is_binary: false,
            is_too_large: false,
            is_commit_message: false,
            content_hash,
        }
    }

    fn thread() -> RemoteReviewThread {
        RemoteReviewThread {
            id: "T".to_string(),
            path: "src/lib.rs".to_string(),
            line: Some(2),
            side: RemoteCommentSide::Right,
            is_resolved: false,
            is_outdated: false,
            comments: vec![RemoteReviewComment {
                id: "C".to_string(),
                author: Some("alice".to_string()),
                body: "sbs hello".to_string(),
                url: "https://example.com".to_string(),
                ..Default::default()
            }],
        }
    }

    fn make_pr_app() -> App {
        make_pr_app_with(vec![sample_diff_file()])
    }

    fn make_pr_app_with(diff_files: Vec<DiffFile>) -> App {
        let pr = PullRequestDiffSource {
            key: PrSessionKey::new(repo(), 125, "headsha".to_string()),
            base_sha: "basesha".to_string(),
            title: "test pr".to_string(),
            url: "https://example.com".to_string(),
            head_ref_name: "feat".to_string(),
            base_ref_name: "main".to_string(),
            state: "OPEN".to_string(),
            closed: false,
            merged: false,
        };
        let vcs_info = VcsInfo {
            root_path: PathBuf::from("forge:github.com/agavra/tuicr"),
            head_commit: "headsha".to_string(),
            branch_name: Some("feat".to_string()),
            vcs_type: VcsType::File,
        };
        let mut session = ReviewSession::new(
            vcs_info.root_path.clone(),
            "headsha".to_string(),
            Some("feat".to_string()),
            SessionDiffSource::PullRequest,
        );
        session.pr_session_key = Some(pr.key.clone());
        let mut app = App::build(
            Box::new(SnapshotVcs {
                info: vcs_info.clone(),
            }),
            vcs_info,
            Theme::dark(),
            None,
            false,
            diff_files,
            session,
            DiffSource::PullRequest(Box::new(pr)),
            InputMode::Normal,
            Vec::new(),
            None,
            None,
        )
        .expect("build app");
        app.diff_view_mode = DiffViewMode::SideBySide;
        app
    }

    fn draw(app: &mut App) -> Buffer {
        let backend = TestBackend::new(160, 30);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| render(frame, app))
            .expect("draw frame");
        terminal.backend().buffer().clone()
    }

    fn body_text(buffer: &Buffer) -> String {
        (0..buffer.area.height)
            .map(|y| {
                (0..buffer.area.width)
                    .map(|x| buffer[(x, y)].symbol().to_string())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Side-by-side mirror of the unified culling test: the skip/emit wiring
    /// here goes through `ctx.box_visible` and a by-value `line_idx`, so it
    /// needs its own coverage.
    #[test]
    fn should_cull_comment_boxes_outside_the_viewport() {
        use crate::app::AnnotatedLine;
        use crate::model::{Comment, CommentType};

        const NEEDLE: &str = "far-below-the-fold";

        let lines: Vec<DiffLine> = (1..=120)
            .map(|n| DiffLine {
                origin: LineOrigin::Addition,
                content: format!("line {n}"),
                old_lineno: None,
                new_lineno: Some(n),
                raw_content: None,
                highlighted_spans: None,
                stage: None,
            })
            .collect();
        let hunks = vec![DiffHunk {
            header: "@@ -0,0 +1,120 @@".to_string(),
            lines,
            old_start: 0,
            old_count: 0,
            new_start: 1,
            new_count: 120,
        }];
        let content_hash = DiffFile::compute_content_hash(&hunks);
        let path = PathBuf::from("src/lib.rs");
        let file = DiffFile {
            is_unavailable: false,
            old_path: Some(path.clone()),
            new_path: Some(path.clone()),
            status: FileStatus::Modified,
            hunks,
            is_binary: false,
            is_too_large: false,
            is_commit_message: false,
            content_hash,
        };

        let mut app = make_pr_app_with(vec![file]);
        app.session
            .get_file_mut(&path)
            .expect("file registered in session")
            .add_line_comment(
                100,
                Comment::new(NEEDLE.to_string(), CommentType::from_id("note"), None),
            );
        app.rebuild_annotations();

        let body = body_text(&draw(&mut app));
        assert!(
            !body.contains(NEEDLE),
            "off-screen comment should not be visible:\n{body}"
        );

        let comment_row = app
            .line_annotations
            .iter()
            .position(|a| matches!(a, AnnotatedLine::LineComment { .. }))
            .expect("comment annotated in the document");
        app.diff_state.scroll_offset = comment_row;
        app.diff_state.cursor_line = comment_row;

        let body = body_text(&draw(&mut app));
        assert!(
            body.contains(NEEDLE),
            "comment scrolled into view should render at its annotated row:\n{body}"
        );
    }

    /// One context row (old 3 / new 4) in a PR app, side-by-side.
    fn context_row_app() -> (App, PathBuf) {
        let hunks = vec![DiffHunk {
            header: "@@ -3,1 +4,1 @@".to_string(),
            lines: vec![DiffLine {
                origin: LineOrigin::Context,
                content: "shared".to_string(),
                old_lineno: Some(3),
                new_lineno: Some(4),
                raw_content: None,
                highlighted_spans: None,
                stage: None,
            }],
            old_start: 3,
            old_count: 1,
            new_start: 4,
            new_count: 1,
        }];
        let content_hash = DiffFile::compute_content_hash(&hunks);
        let path = PathBuf::from("src/lib.rs");
        let file = DiffFile {
            old_path: Some(path.clone()),
            new_path: Some(path.clone()),
            status: FileStatus::Modified,
            hunks,
            is_binary: false,
            is_too_large: false,
            is_unavailable: false,
            is_commit_message: false,
            content_hash,
        };
        (make_pr_app_with(vec![file]), path)
    }

    fn add_local_comment(app: &mut App, path: &PathBuf, line: u32, side: LineSide, text: &str) {
        use crate::model::{Comment, CommentType};
        app.session
            .get_file_mut(path)
            .expect("file registered in session")
            .add_line_comment(
                line,
                Comment::new(text.to_string(), CommentType::from_id("note"), Some(side)),
            );
        app.rebuild_annotations();
    }

    /// An Old-side comment on a context row (reachable via `<leader>h`) must
    /// render in side-by-side mode, with annotations and height model agreeing.
    #[test]
    fn should_render_old_side_comment_on_context_row() {
        use crate::app::AnnotatedLine;

        const NEEDLE: &str = "old-side-context-note";
        let (mut app, path) = context_row_app();
        add_local_comment(&mut app, &path, 3, LineSide::Old, NEEDLE);

        assert!(
            app.line_annotations
                .iter()
                .any(|a| matches!(a, AnnotatedLine::LineComment { .. })),
            "old-side comment should be annotated"
        );
        let body = body_text(&draw(&mut app));
        assert!(body.contains(NEEDLE), "old-side comment missing:\n{body}");
    }

    /// The height model must count Old-side local comments on context rows,
    /// or scroll bounds disagree with the annotations the renderer emits.
    #[test]
    fn should_measure_old_side_local_comment_on_context_row() {
        for (line, side) in [(3, LineSide::Old), (4, LineSide::New)] {
            let (mut app, path) = context_row_app();
            add_local_comment(&mut app, &path, line, side, "measured-note");
            let _ = draw(&mut app);
            assert_eq!(
                app.total_lines(),
                app.line_annotations.len(),
                "height model disagrees with annotations for {side:?}"
            );
        }
    }

    /// Typing a new Old-side comment on a context row must show the input box
    /// and place the terminal cursor in it (the New-side pass must not clobber
    /// the cursor reported by the Old-side pass).
    #[test]
    fn should_show_input_and_cursor_for_old_side_comment_on_context_row() {
        let (mut app, _path) = context_row_app();
        app.diff_state.cursor_line = 1;
        app.enter_comment_mode(false, Some((3, LineSide::Old)));
        app.comment_buffer = "TYPED".to_string();
        app.comment_cursor = app.comment_buffer.len();

        let buf = draw(&mut app);
        assert!(body_text(&buf).contains("TYPED"), "input box missing");
        let (x, y) = app
            .comment_cursor_screen_pos
            .expect("cursor reported for Old-side input on context row");
        assert_eq!(buf[(x - 1, y)].symbol(), "D");
    }

    #[test]
    fn should_render_remote_comment_inline_in_side_by_side_diff() {
        // given
        let mut app = make_pr_app();
        app.forge_review_threads = vec![thread()];
        app.rebuild_annotations();
        let buffer = draw(&mut app);
        // then
        let body = body_text(&buffer);
        assert!(
            body.contains("[github @alice]"),
            "expected badge in side-by-side render:\n{body}"
        );
    }

    #[test]
    fn should_render_remote_comment_outside_hunks_under_file_header_in_side_by_side() {
        // given a thread on line 40 while the only hunk covers lines 1-2 (#823)
        let mut app = make_pr_app();
        app.forge_review_threads = vec![RemoteReviewThread {
            line: Some(40),
            ..thread()
        }];
        app.rebuild_annotations();
        // then the thread renders, labelled with its line
        let body = body_text(&draw(&mut app));
        assert_eq!(body.matches("sbs hello").count(), 1, "in:\n{body}");
        assert!(body.contains("L40"), "expected L40 label in:\n{body}");
    }

    #[test]
    fn should_hide_remote_comments_under_comments_hide_in_side_by_side() {
        // given
        let mut app = make_pr_app();
        app.forge_review_threads = vec![thread()];
        app.set_remote_comments_visibility(PrCommentsVisibility::Hide);
        let buffer = draw(&mut app);
        // then
        let body = body_text(&buffer);
        assert!(
            !body.contains("[github @alice"),
            "remote comment leaked under Hide:\n{body}"
        );
    }

    fn diff_file_with_pair(left: &str, right: &str) -> DiffFile {
        let lines = vec![
            DiffLine {
                origin: LineOrigin::Deletion,
                content: left.to_string(),
                old_lineno: Some(1),
                new_lineno: None,
                raw_content: None,
                highlighted_spans: None,
                stage: None,
            },
            DiffLine {
                origin: LineOrigin::Addition,
                content: right.to_string(),
                old_lineno: None,
                new_lineno: Some(1),
                raw_content: None,
                highlighted_spans: None,
                stage: None,
            },
        ];
        let hunks = vec![DiffHunk {
            header: "@@ -1,1 +1,1 @@".to_string(),
            lines,
            old_start: 1,
            old_count: 1,
            new_start: 1,
            new_count: 1,
        }];
        let content_hash = DiffFile::compute_content_hash(&hunks);
        DiffFile {
            is_unavailable: false,
            old_path: Some(PathBuf::from("src/lib.rs")),
            new_path: Some(PathBuf::from("src/lib.rs")),
            status: FileStatus::Modified,
            hunks,
            is_binary: false,
            is_too_large: false,
            is_commit_message: false,
            content_hash,
        }
    }

    fn diff_file_with_standalone_deletion(left: &str) -> DiffFile {
        let lines = vec![DiffLine {
            origin: LineOrigin::Deletion,
            content: left.to_string(),
            old_lineno: Some(1),
            new_lineno: None,
            raw_content: None,
            highlighted_spans: None,
            stage: None,
        }];
        let hunks = vec![DiffHunk {
            header: "@@ -1,1 +0,0 @@".to_string(),
            lines,
            old_start: 1,
            old_count: 1,
            new_start: 0,
            new_count: 0,
        }];
        let content_hash = DiffFile::compute_content_hash(&hunks);
        DiffFile {
            is_unavailable: false,
            old_path: Some(PathBuf::from("src/lib.rs")),
            new_path: Some(PathBuf::from("src/lib.rs")),
            status: FileStatus::Modified,
            hunks,
            is_binary: false,
            is_too_large: false,
            is_commit_message: false,
            content_hash,
        }
    }

    fn draw_sbs(app: &mut App, w: u16, h: u16) -> Buffer {
        let backend = TestBackend::new(w, h);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| super::render_side_by_side_diff(frame, app, Rect::new(0, 0, w, h)))
            .expect("draw sbs");
        terminal.backend().buffer().clone()
    }

    fn char_at(buf: &Buffer, x: u16, y: u16) -> String {
        buf[(x, y)].symbol().to_string()
    }

    fn with_stages(mut file: DiffFile, del: StageState, add: StageState) -> DiffFile {
        for line in &mut file.hunks[0].lines {
            line.stage = match line.origin {
                LineOrigin::Deletion => Some(del),
                LineOrigin::Addition => Some(add),
                LineOrigin::Context => None,
            };
        }
        file
    }

    fn rows(buf: &Buffer) -> Vec<String> {
        (0..buf.area.height)
            .map(|y| (0..buf.area.width).map(|x| char_at(buf, x, y)).collect())
            .collect()
    }

    #[test]
    fn should_draw_stage_markers_in_both_gutters_wrapped_or_not() {
        for wrap in [false, true] {
            let mut app = make_pr_app();
            app.diff_files = vec![with_stages(
                diff_file_with_pair("gone", "fresh"),
                StageState::Staged,
                StageState::Unstaged,
            )];
            app.set_diff_wrap(wrap);
            app.rebuild_annotations();

            let rows = rows(&draw_sbs(&mut app, 120, 20));
            let row = rows
                .iter()
                .find(|row| row.contains("gone"))
                .expect("pair row");
            assert!(row.contains("1●▌gone"), "wrap={wrap}: {row:?}");
            assert!(row.contains("1○▌fresh"), "wrap={wrap}: {row:?}");
        }
    }

    #[test]
    fn should_draw_stage_markers_on_unpaired_lines() {
        let mut app = make_pr_app();
        app.diff_files = vec![with_stages(
            diff_file_with_standalone_deletion("gone"),
            StageState::Unstaged,
            StageState::Staged,
        )];
        app.rebuild_annotations();
        let rows = rows(&draw_sbs(&mut app, 120, 20));
        assert!(rows.iter().any(|row| row.contains("1○▌gone")), "{rows:#?}");
    }

    #[test]
    fn should_leave_the_stage_cell_blank_without_marks() {
        let mut app = make_pr_app();
        app.diff_files = vec![diff_file_with_pair("gone", "fresh")];
        app.rebuild_annotations();
        let rows = rows(&draw_sbs(&mut app, 120, 20));
        let row = rows.iter().find(|row| row.contains("gone")).unwrap();
        assert!(
            row.contains("1 ▌gone") && row.contains("1 ▌fresh"),
            "{row:?}"
        );
    }

    #[test]
    fn should_wrap_long_line_in_side_by_side_view_when_wrap_enabled() {
        let long_left = "L".repeat(200);
        let mut app = make_pr_app();
        app.diff_files = vec![diff_file_with_pair(&long_left, "short")];
        app.set_diff_wrap(true);
        app.rebuild_annotations();

        let buf = draw_sbs(&mut app, 160, 20);

        let mut rows_with_l = 0u16;
        for y in 0..buf.area.height {
            let row: String = (0..buf.area.width).map(|x| char_at(&buf, x, y)).collect();
            if row.contains("LLLLLLLLLL") {
                rows_with_l += 1;
            }
        }
        assert!(
            rows_with_l >= 2,
            "expected long left content to span >=2 visual rows, got {rows_with_l}"
        );
    }

    #[test]
    fn should_not_wrap_when_wrap_disabled_in_side_by_side() {
        let long_left = "L".repeat(200);
        let mut app = make_pr_app();
        app.diff_files = vec![diff_file_with_pair(&long_left, "short")];
        app.set_diff_wrap(false);
        app.rebuild_annotations();

        let buf = draw_sbs(&mut app, 160, 20);

        let rows_with_l: u16 = (0..buf.area.height)
            .filter(|&y| {
                (0..buf.area.width)
                    .map(|x| char_at(&buf, x, y))
                    .collect::<String>()
                    .contains("LLLLLLLLLL")
            })
            .count() as u16;
        assert_eq!(
            rows_with_l, 1,
            "wrap-off should produce exactly one row of L, got {rows_with_l}"
        );
    }

    #[test]
    fn should_pan_both_columns_when_wrap_is_disabled() {
        let mut app = make_pr_app();
        app.diff_files = vec![diff_file_with_pair(
            &format!("0000LEFT{}", "L".repeat(100)),
            &format!("0000RIGHT{}", "R".repeat(100)),
        )];
        app.set_diff_wrap(false);
        app.rebuild_annotations();

        let _ = draw_sbs(&mut app, 80, 20);
        app.scroll_right(4);
        let buf = draw_sbs(&mut app, 80, 20);

        assert_eq!(app.diff_state.scroll_x, 4);
        let body = body_text(&buf);
        assert!(body.contains("LEFT"), "left column did not pan:\n{body}");
        assert!(body.contains("RIGHT"), "right column did not pan:\n{body}");
        assert!(
            !body.contains("0000LEFT"),
            "left column stayed put:\n{body}"
        );
        assert!(
            !body.contains("0000RIGHT"),
            "right column stayed put:\n{body}"
        );

        let row = (0..buf.area.height)
            .find(|&y| {
                (0..buf.area.width)
                    .map(|x| char_at(&buf, x, y))
                    .collect::<String>()
                    .contains("LEFT")
            })
            .expect("panned diff row");
        let lw = app.lineno_width();
        let content_width = (78 - crate::app::sbs_overhead(lw) as usize) / 2;
        let left_start = 1 + crate::app::sbs_left_gutter(lw);
        let divider = left_start + content_width as u16 + 1;
        let right_start = left_start + content_width as u16 + lw as u16 + 5;
        assert_eq!(char_at(&buf, left_start, row), "L");
        assert_eq!(char_at(&buf, divider, row), "│");
        assert_eq!(char_at(&buf, right_start, row), "R");

        app.enter_comment_mode(false, Some((1, LineSide::New)));
        app.comment_buffer = "COMMENT".to_string();
        app.comment_cursor = app.comment_buffer.len();
        let buf = draw_sbs(&mut app, 80, 20);
        let (cursor_x, cursor_y) = app.comment_cursor_screen_pos.expect("comment cursor");
        assert_eq!(app.diff_state.scroll_x, 4);
        assert!(body_text(&buf).contains("COMMENT"));
        assert_eq!(char_at(&buf, cursor_x - 1, cursor_y), "T");
    }

    #[test]
    fn should_keep_comment_header_text_when_scrolled_in_side_by_side() {
        let mut app = make_pr_app();
        app.diff_files = vec![diff_file_with_pair(
            &format!("0000LEFT{}", "L".repeat(100)),
            &format!("0000RIGHT{}", "R".repeat(100)),
        )];
        app.set_diff_wrap(false);
        app.rebuild_annotations();
        let _ = draw_sbs(&mut app, 80, 20);
        app.scroll_right(30);
        app.enter_comment_mode(false, Some((1, LineSide::New)));
        let buf = draw_sbs(&mut app, 80, 20);
        assert_eq!(app.diff_state.scroll_x, 30);
        let body = body_text(&buf);
        assert!(body.contains("Esc:cancel)"), "{body}");
    }

    #[test]
    fn should_keep_cjk_cells_aligned_to_column_width() {
        let style = ratatui::style::Style::default();
        for width in [10, 11] {
            let spans = super::plain_cell_spans("界界界界界界界界界界", style, width, None);
            let w: usize = spans.iter().map(|s| s.content.width()).sum();
            assert_eq!(w, width, "{spans:?}");
        }
        let spans = super::plain_cell_spans("界a", style, 8, None);
        let w: usize = spans.iter().map(|s| s.content.width()).sum();
        assert_eq!(w, 8);
    }

    #[test]
    fn should_keep_divider_and_right_column_with_vs16_and_cjk_at_zero_scroll() {
        for glyph in ["\u{2764}\u{FE0F}", "界"] {
            let mut app = make_pr_app();
            let left = format!("0000{}", glyph.repeat(60));
            app.diff_files = vec![diff_file_with_pair(&left, "0000RIGHT")];
            app.set_diff_wrap(false);
            app.rebuild_annotations();
            let buf = draw_sbs(&mut app, 80, 20);
            assert_eq!(app.diff_state.scroll_x, 0);
            let row = (0..buf.area.height)
                .find(|&y| {
                    (0..buf.area.width)
                        .map(|x| char_at(&buf, x, y))
                        .collect::<String>()
                        .contains("0000RIGHT")
                })
                .expect("right column clipped");
            let lw = app.lineno_width();
            let content_width = (78 - crate::app::sbs_overhead(lw) as usize) / 2;
            let left_start = 1 + crate::app::sbs_left_gutter(lw);
            let divider = left_start + content_width as u16 + 1;
            assert_eq!(char_at(&buf, divider, row), "│", "{glyph}");
        }
    }

    #[test]
    fn should_pad_a_wide_glyph_split_by_horizontal_pan() {
        let spans = vec![ratatui::text::Span::raw("界B界")];
        let panned = super::pan_spans(&spans, 1, 4, ratatui::style::Style::default());
        let text: String = panned.iter().map(|s| s.content.as_ref()).collect();
        assert_eq!(text, " B界");
        let panned = super::pan_spans(&spans, 2, 3, ratatui::style::Style::default());
        let text: String = panned.iter().map(|s| s.content.as_ref()).collect();
        assert_eq!(text, "B界");
    }

    #[test]
    fn should_align_divider_on_wrapped_rows_in_side_by_side() {
        let long_left = "L".repeat(200);
        let mut app = make_pr_app();
        app.diff_files = vec![diff_file_with_pair(&long_left, "short")];
        app.set_diff_wrap(true);
        app.rebuild_annotations();

        let lw = 1usize;
        let inner_w = 158usize;
        let content_width = (inner_w - crate::app::sbs_overhead(lw) as usize) / 2;
        let divider_x_inner = crate::app::sbs_left_gutter(lw) as usize + content_width;
        let divider_glyph_x = 1 + divider_x_inner + 1;

        let buf = draw_sbs(&mut app, 160, 20);

        let mut rows_with_l: Vec<u16> = Vec::new();
        for y in 0..buf.area.height {
            let row: String = (0..buf.area.width).map(|x| char_at(&buf, x, y)).collect();
            if row.contains("LLLLLLLLLL") {
                rows_with_l.push(y);
            }
        }
        assert!(
            rows_with_l.len() >= 2,
            "expected ≥2 wrapped rows, got {}",
            rows_with_l.len()
        );
        for y in &rows_with_l {
            let glyph = char_at(&buf, divider_glyph_x as u16, *y);
            assert_eq!(
                glyph, "│",
                "expected │ at col {divider_glyph_x} on row {y}, got {glyph:?}"
            );
        }
    }

    #[test]
    fn should_pad_shorter_column_on_wrapped_rows_in_side_by_side() {
        let long_left = "L".repeat(200);
        let mut app = make_pr_app();
        app.diff_files = vec![diff_file_with_standalone_deletion(&long_left)];
        app.set_diff_wrap(true);
        app.rebuild_annotations();

        let buf = draw_sbs(&mut app, 160, 20);

        let lw = 1usize;
        let inner_w = 158usize;
        let content_width = (inner_w - crate::app::sbs_overhead(lw) as usize) / 2;
        let divider_glyph_x = 1 + crate::app::sbs_left_gutter(lw) as usize + content_width + 1;
        let right_content_start = divider_glyph_x + 2 + lw + 1 + 1;
        let right_content_end = right_content_start + content_width;

        let mut checked = 0;
        for y in 0..buf.area.height {
            let row: String = (0..buf.area.width).map(|x| char_at(&buf, x, y)).collect();
            if !row.contains("LLLLLLLLLL") {
                continue;
            }
            checked += 1;
            let right: String = (right_content_start..right_content_end)
                .map(|x| char_at(&buf, x as u16, y))
                .collect();
            assert!(
                right.trim().is_empty(),
                "right column should be blank on wrapped L row {y}, got {right:?}"
            );
        }
        assert!(
            checked >= 2,
            "expected ≥2 wrapped rows to check, got {checked}"
        );
    }

    fn commit_message_file(message: &str) -> DiffFile {
        let lines: Vec<DiffLine> = message
            .lines()
            .enumerate()
            .map(|(i, line)| DiffLine {
                origin: LineOrigin::Context,
                content: line.to_string(),
                old_lineno: None,
                new_lineno: Some(i as u32 + 1),
                raw_content: None,
                highlighted_spans: None,
                stage: None,
            })
            .collect();
        let new_count = lines.len() as u32;
        let hunks = vec![DiffHunk {
            header: String::new(),
            lines,
            old_start: 0,
            old_count: 0,
            new_start: 1,
            new_count,
        }];
        let content_hash = DiffFile::compute_content_hash(&hunks);
        DiffFile {
            is_unavailable: false,
            old_path: None,
            new_path: Some(PathBuf::from("Commit Message (abc1234)")),
            status: FileStatus::Added,
            hunks,
            is_binary: false,
            is_too_large: false,
            is_commit_message: true,
            content_hash,
        }
    }

    #[test]
    fn should_render_commit_message_full_width_in_side_by_side() {
        let mut app = make_pr_app();
        app.diff_files = vec![commit_message_file("COMMITMSG summary line")];
        app.rebuild_annotations();

        let buf = draw_sbs(&mut app, 160, 20);

        let mut checked = 0;
        for y in 0..buf.area.height {
            let row: String = (0..buf.area.width).map(|x| char_at(&buf, x, y)).collect();
            let Some(col) = row.find("COMMITMSG") else {
                continue;
            };
            checked += 1;
            // Full-width prose: rendered near the left edge (small indent), not
            // pushed into the right diff column, and with no column divider.
            assert!(
                col < 8,
                "commit message should start near the left edge, got col {col} on row {y}: {row:?}"
            );
            assert!(
                !row.contains(" │ "),
                "commit message row should not have a column divider on row {y}: {row:?}"
            );
        }
        assert_eq!(
            checked, 1,
            "expected the commit message body to render exactly once, got {checked}"
        );
    }

    /// Cursor on a commit-message line (new side only, like every
    /// commit-message line): the caret stays in the left slot and nothing is
    /// stamped into the full-width prose.
    #[test]
    fn should_keep_left_caret_on_side_by_side_commit_message_lines() {
        let prose = format!("COMMITMSG {}", "lorem ipsum dolor sit amet ".repeat(5));
        for wrap in [false, true] {
            let mut app = make_pr_app();
            app.diff_files = vec![commit_message_file(&prose)];
            app.set_diff_wrap(wrap);
            app.rebuild_annotations();
            let target = app
                .line_annotations
                .iter()
                .position(|a| matches!(a, crate::app::AnnotatedLine::SideBySideLine { .. }))
                .expect("commit message row");
            app.diff_state.cursor_line = target;
            app.cursor_side = LineSide::New;
            assert_eq!(app.get_line_at_cursor(), Some((1, LineSide::New)));

            let buf = draw_sbs(&mut app, 160, 20);
            let rows = rows(&buf);
            let row = rows
                .iter()
                .find(|row| row.contains("COMMITMSG"))
                .expect("commit message row drawn");
            let carets: Vec<usize> = row
                .chars()
                .enumerate()
                .filter(|(_, c)| *c == '▶')
                .map(|(i, _)| i)
                .collect();
            assert_eq!(
                carets,
                vec![1],
                "wrap={wrap}: caret must stay only in the left slot: {row:?}"
            );
        }
    }

    /// A zero-width inner rect (bordered pane of width 1 or 2) must neither
    /// panic nor overwrite the right border when the cursor is on the new side.
    #[test]
    fn should_not_paint_new_side_caret_outside_a_zero_width_pane() {
        for w in [1u16, 2] {
            let mut app = make_pr_app();
            app.rebuild_annotations();
            let target = app
                .line_annotations
                .iter()
                .position(|a| {
                    matches!(
                        a,
                        crate::app::AnnotatedLine::SideBySideLine {
                            old_lineno: None,
                            ..
                        }
                    )
                })
                .expect("addition row");
            app.diff_state.cursor_line = target;
            app.diff_state.scroll_offset = target;
            app.cursor_side = LineSide::New;
            let buf = draw_sbs(&mut app, w, 10);
            let inner = app.diff_inner_area.expect("inner area");
            assert_eq!(inner.width, 0, "w={w}");
            if w == 2 {
                for y in 1..buf.area.height - 1 {
                    assert_eq!(char_at(&buf, 1, y), "│", "right border at row {y}");
                }
            }
        }
    }

    fn wrapping_diff_file(count: u32) -> DiffFile {
        let lines: Vec<DiffLine> = (1..=count)
            .map(|i| DiffLine {
                origin: LineOrigin::Addition,
                content: format!("line {i} {}", "x".repeat(200)),
                old_lineno: None,
                new_lineno: Some(i),
                raw_content: None,
                highlighted_spans: None,
                stage: None,
            })
            .collect();
        let hunks = vec![DiffHunk {
            header: format!("@@ -0,0 +1,{count} @@"),
            lines,
            old_start: 0,
            old_count: 0,
            new_start: 1,
            new_count: count,
        }];
        let content_hash = DiffFile::compute_content_hash(&hunks);
        DiffFile {
            is_unavailable: false,
            old_path: None,
            new_path: Some(PathBuf::from("src/lib.rs")),
            status: FileStatus::Added,
            hunks,
            is_binary: false,
            is_too_large: false,
            is_commit_message: false,
            content_hash,
        }
    }

    #[test]
    fn should_show_comment_input_at_eof_when_lines_wrap() {
        let mut app = make_pr_app();
        app.diff_files = vec![wrapping_diff_file(40)];
        app.set_diff_wrap(true);
        app.rebuild_annotations();
        let _ = draw_sbs(&mut app, 160, 20);
        app.jump_to_bottom();
        app.enter_comment_mode(false, Some((40, LineSide::New)));
        let buf = draw_sbs(&mut app, 160, 20);
        let body = body_text(&buf);
        assert!(
            body.contains("Type your comment..."),
            "expected the comment input box to be visible in:\n{body}"
        );
    }

    #[test]
    fn minimal_ui_drops_the_frame_and_keeps_the_side_by_side_diff() {
        use ratatui::style::{Color, Style};

        let mut app = make_pr_app();
        let highlight = Color::Rgb(9, 8, 7);
        app.diff_files[0].hunks[0].lines[1].highlighted_spans =
            Some(vec![(Style::default().fg(highlight), "second".to_string())]);
        let path = app.diff_files[0].display_path().clone();
        app.session
            .files
            .get_mut(&path)
            .expect("file is registered")
            .line_comments
            .entry(2)
            .or_default()
            .push(crate::model::Comment::new(
                "line note stays".to_string(),
                crate::model::CommentType::from_id("note"),
                Some(LineSide::New),
            ));
        app.show_file_list = true;
        app.rebuild_annotations();

        let _buffer = draw(&mut app);
        assert_ne!(
            app.diff_inner_area.unwrap().y,
            app.diff_area.unwrap().y,
            "side-by-side keeps its frame when minimal mode is off"
        );

        app.minimal_ui = true;
        app.apply_minimal_ui_start();
        let buffer = draw(&mut app);
        let text = body_text(&buffer);
        assert!(!text.contains("tuicr"), "{text}");
        assert!(!text.contains("Overview"), "{text}");
        assert!(text.contains("src/lib.rs"), "{text}");
        assert!(text.contains("@@"), "{text}");
        assert!(text.contains("line note stays"), "{text}");
        assert_eq!(app.diff_inner_area, app.diff_area);
        let (x, y) = (0..buffer.area.height)
            .find_map(|y| {
                (0..buffer.area.width).find_map(|x| {
                    let matches = "second".chars().enumerate().all(|(offset, ch)| {
                        buffer[(x + offset as u16, y)].symbol() == ch.to_string()
                    });
                    matches.then_some((x, y))
                })
            })
            .expect("highlighted addition");
        assert_eq!(buffer[(x, y)].fg, highlight);
        assert!(!app.is_cursor_in_overview());
    }

    /// Context at old 40-41 / new 50-51, a deleted line 42 replaced by new 52,
    /// then context at old 43 / new 53.
    fn relative_numbering_file() -> DiffFile {
        let line = |origin, content: &str, old_lineno, new_lineno| DiffLine {
            origin,
            content: content.to_string(),
            old_lineno,
            new_lineno,
            raw_content: None,
            highlighted_spans: None,
            stage: None,
        };
        let lines = vec![
            line(LineOrigin::Context, "alpha", Some(40), Some(50)),
            line(LineOrigin::Context, "bravo", Some(41), Some(51)),
            line(LineOrigin::Deletion, "charlie", Some(42), None),
            line(LineOrigin::Addition, "delta", None, Some(52)),
            line(LineOrigin::Context, "echo", Some(43), Some(53)),
        ];
        let hunks = vec![DiffHunk {
            header: "@@ -40,4 +50,4 @@".to_string(),
            lines,
            old_start: 40,
            old_count: 4,
            new_start: 50,
            new_count: 4,
        }];
        let content_hash = DiffFile::compute_content_hash(&hunks);
        DiffFile {
            is_unavailable: false,
            old_path: Some(PathBuf::from("src/lib.rs")),
            new_path: Some(PathBuf::from("src/lib.rs")),
            status: FileStatus::Modified,
            hunks,
            is_binary: false,
            is_too_large: false,
            is_commit_message: false,
            content_hash,
        }
    }

    /// Numbers printed on the screen row of `annotation`. Content words in
    /// `relative_numbering_file` have no digits, so these are the gutters.
    fn gutter_numbers(app: &App, buffer: &Buffer, annotation: usize) -> Vec<u32> {
        let inner = app.diff_inner_area.unwrap();
        let row = app
            .diff_row_to_annotation
            .iter()
            .position(|&idx| idx == annotation)
            .unwrap();
        let text: String = (inner.x..inner.x + inner.width)
            .map(|x| buffer[(x, inner.y + row as u16)].symbol().to_string())
            .collect();
        text.split_whitespace()
            .filter_map(|token| token.parse().ok())
            .collect()
    }

    #[test]
    fn should_show_absolute_numbers_on_cursor_row_with_relative_numbers() {
        let mut app = make_pr_app_with(vec![relative_numbering_file()]);
        app.relative_line_numbers = true;
        app.rebuild_annotations();
        let find = |app: &App, old: u32, new: u32| {
            app.line_annotations
                .iter()
                .position(|annotation| {
                    matches!(
                        annotation,
                        crate::app::AnnotatedLine::SideBySideLine { old_lineno, new_lineno, .. }
                            if *old_lineno == Some(old) && *new_lineno == Some(new)
                    )
                })
                .unwrap()
        };
        let alpha = find(&app, 40, 50);
        let bravo = find(&app, 41, 51);
        let changed = find(&app, 42, 52);
        let echo = find(&app, 43, 53);

        // Each gutter shows the cursor row's own old/new number.
        app.diff_state.cursor_line = changed;
        let buffer = draw_sbs(&mut app, 160, 20);
        assert_eq!(gutter_numbers(&app, &buffer, changed), vec![42, 52]);
        assert_eq!(gutter_numbers(&app, &buffer, bravo), vec![1, 1]);
        assert_eq!(gutter_numbers(&app, &buffer, alpha), vec![2, 2]);
        assert_eq!(gutter_numbers(&app, &buffer, echo), vec![1, 1]);

        app.diff_state.cursor_line = bravo;
        let buffer = draw_sbs(&mut app, 160, 20);
        assert_eq!(gutter_numbers(&app, &buffer, bravo), vec![41, 51]);
        assert_eq!(gutter_numbers(&app, &buffer, changed), vec![1, 1]);
    }

    /// Both change bars of a syntax-colored pair sit on their row's background.
    #[test]
    fn should_paint_syntax_colored_columns_in_one_background() {
        /// Top-left cell of the first occurrence of `needle` on screen.
        fn locate(buffer: &Buffer, needle: &str) -> (u16, u16) {
            for y in 0..buffer.area.height {
                let row: String = (0..buffer.area.width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect();
                if let Some(byte_idx) = row.find(needle) {
                    return (row[..byte_idx].chars().count() as u16, y);
                }
            }
            panic!("could not find {needle:?} in rendered buffer");
        }

        for wrap in [false, true] {
            let mut app = make_pr_app();
            app.theme = crate::theme::Theme::catppuccin_macchiato();
            app.diff_files = vec![diff_file_with_pair("let total = 17;", "let total = 14;")];
            app.set_diff_wrap(wrap);
            app.rebuild_annotations();
            app.color_visible_hunks(20);

            let buffer = draw_sbs(&mut app, 160, 20);

            let lines = &app.diff_files[0].hunks[0].lines;
            assert!(lines.iter().all(|l| l.highlighted_spans.is_some()));
            for (needle, bg) in [
                ("let total = 17", app.theme.syntax_del_bg),
                ("let total = 14", app.theme.syntax_add_bg),
            ] {
                let (text_x, y) = locate(&buffer, needle);
                let bar_x = text_x - 1;
                assert_eq!(buffer[(bar_x, y)].symbol(), "▌", "wrap={wrap} {needle}");
                assert_eq!(buffer[(bar_x, y)].bg, bg, "wrap={wrap} {needle}: bar");
                assert_eq!(buffer[(text_x, y)].bg, bg, "wrap={wrap} {needle}: text");
            }
        }
    }

    /// Top-left cell of the first occurrence of `needle` on screen.
    fn find_cell(buffer: &Buffer, needle: &str) -> (u16, u16) {
        let width = buffer.area.width;
        for y in 0..buffer.area.height {
            let row: String = (0..width).map(|x| buffer[(x, y)].symbol()).collect();
            if let Some(byte_idx) = row.find(needle) {
                return (row[..byte_idx].chars().count() as u16, y);
            }
        }
        panic!("could not find {needle:?} in rendered buffer");
    }

    /// The background a changed word of `line` is expected to have.
    fn word_emphasis_bg(app: &App, line: &DiffLine) -> Option<ratatui::style::Color> {
        crate::ui::styles::word_emphasis_style(
            &app.theme,
            line.origin,
            line.highlighted_spans.is_some(),
        )
        .bg
    }

    #[test]
    fn should_emphasize_only_the_changed_word_on_both_sides() {
        for wrap in [false, true] {
            let mut app = make_pr_app();
            app.diff_files = vec![diff_file_with_pair("let total = 17;", "let total = 14;")];
            app.set_diff_wrap(wrap);
            app.rebuild_annotations();
            app.color_visible_hunks(20);

            let buffer = draw_sbs(&mut app, 160, 20);

            for (idx, needle) in [(0, "= 17;"), (1, "= 14;")] {
                let line = &app.diff_files[0].hunks[0].lines[idx];
                let emphasis = word_emphasis_bg(&app, line).expect("rgb theme blends");
                let (x, y) = find_cell(&buffer, needle);
                assert_ne!(buffer[(x, y)].bg, emphasis, "wrap={wrap} {needle}: `=`");
                assert_eq!(
                    buffer[(x + 2, y)].bg,
                    emphasis,
                    "wrap={wrap} {needle}: number"
                );
                assert_ne!(buffer[(x + 4, y)].bg, emphasis, "wrap={wrap} {needle}: `;`");
            }
        }
    }
}
