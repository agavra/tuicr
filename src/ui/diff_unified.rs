use std::collections::{HashMap, HashSet};

use ratatui::{
    Frame,
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph},
};
use unicode_width::UnicodeWidthStr;

use crate::app::{App, FocusedPanel, InputMode, RemoteThreadIndex, WrapStyle};
use crate::model::{DiffLine, LineOrigin, LineRange, LineSide};
use crate::theme::Theme;
use crate::ui::comment_panel;
use crate::ui::diff_view::{
    FileBody, append_eof_gap, append_file_preamble, append_gap_and_hunk_header,
    apply_horizontal_scroll, comment_box_visible, comment_type_presentation, cursor_indicator,
    diff_stat_title, indent_comment_box_line, paint_cursor_line_highlight,
    paint_unified_diff_rows_with, paint_visual_selection_overlay, populate_row_to_annotation,
    push_comment_bar, scroll_comment_input_into_view, skip_comment_box, unified_line_bg_style,
};
use crate::ui::line_window::{Cut, LineWindow, Panner, Visible, as_matcher};
use crate::ui::styles;
use crate::ui::text_utils::{wrap_spans_hanging, wrap_spans_lead};

const GUTTER_SPANS: usize = 3;

/// Wraps one unified row. In gutter mode the gutter hangs beside the code
/// (`content_start`); in flow mode (`flow_start`) the whole row wraps from the left
/// edge, but the gutter spans still must not count as content.
fn wrap_unified_row<'a>(
    spans: &[Span<'a>],
    content_start: Option<usize>,
    flow_start: Option<usize>,
    width: usize,
) -> Vec<Vec<Span<'a>>> {
    match flow_start {
        Some(n) => {
            let lead = spans
                .iter()
                .take(n)
                .map(|span| span.content.chars().count())
                .sum();
            wrap_spans_lead(spans, lead, width)
        }
        None => wrap_spans_hanging(spans, content_start, width),
    }
}

fn unified_row_height(
    lines: &[Line],
    idx: usize,
    content_start: Option<usize>,
    flow_start: Option<usize>,
    wrap: bool,
    viewport_width: usize,
) -> usize {
    if !wrap || viewport_width == 0 {
        return 1;
    }
    lines.get(idx).map_or(1, |line| {
        wrap_unified_row(&line.spans, content_start, flow_start, viewport_width).len()
    })
}

pub(super) fn render_unified_diff(frame: &mut Frame, app: &mut App, area: Rect) {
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

    let comment_width = inner.width.saturating_sub(1) as usize;
    frame.render_widget(block, area);

    // Update viewport height for scroll calculations
    app.diff_state.viewport_height = inner.height as usize;
    app.diff_inner_area = Some(inner);

    // Reset comment input annotation offset (will be set if a comment input box is rendered)
    app.comment_input_annotation_offset = None;

    let lw = app.lineno_width();

    // Build all diff lines for infinite scroll
    // Track line index to mark the current line (cursor position)
    // Roughly one line per annotation: reserving it keeps a large diff from
    // reallocating (and holding on to) the buffer several times a frame.
    let mut lines: Vec<Line> = Vec::with_capacity(app.line_annotations.len() + 16);
    // Rows whose content was windowed, by line index.
    let mut cuts: HashMap<usize, Cut> = HashMap::new();
    let visible_cols = Visible::new(
        Panner::Unified,
        app.diff_state.wrap_lines,
        app.diff_state.scroll_x,
        inner.width as usize,
        inner.height as usize,
    );
    let mut content_rows = HashSet::new();
    let mut line_idx: usize = 0;
    let current_line_idx = app.diff_state.cursor_line;

    // Only build the expensive per-diff-line spans for lines that are actually
    // visible. Everything else still pushes (cheap) so `lines.len()` keeps
    // matching `line_idx`, but the hot inner loops push `Line::default()` for
    // off-screen rows. In Comment mode the scroll offset may be adjusted after
    // building, so fall back to a full build there.
    let (visible_start, visible_end) = crate::ui::diff_view::diff_visible_range(app, inner);
    let search_style = styles::search_match_style(&app.theme);
    let remote_index = app.build_remote_thread_index();

    // Records per-comment bar info — populated at each line-level comment
    // call site and consumed by the bar paint pass at the end of render.
    let mut comment_bars: Vec<crate::ui::diff_view::CommentBarAnchor> = Vec::new();

    crate::ui::pr_info_panel::append_pr_info_section(
        app,
        &mut lines,
        &mut line_idx,
        current_line_idx,
    );

    let review_section = crate::ui::diff_view::append_review_comments_section(
        app,
        &mut lines,
        &mut line_idx,
        current_line_idx,
        inner.width as usize,
        (visible_start, visible_end),
    );
    let mut input = review_section;

    crate::ui::pr_info_panel::append_issue_comments_section(
        app,
        &mut lines,
        &mut line_idx,
        current_line_idx,
        comment_width,
        (visible_start, visible_end),
    );

    for (file_idx, file) in app.diff_files.iter().enumerate() {
        // Single-file view hides every file except the one the cursor is
        // currently on. Navigation (`}`/`{`, file list) flips
        // `current_file_idx` and the next render shows the new file.
        if app.is_single_file_view && file_idx != app.diff_state.current_file_idx {
            continue;
        }
        // File-tree include/exclude filters hide files from the diff too.
        // Must stay in lockstep with `App::file_render_height`, which counts
        // these files as zero lines.
        if !app.file_passes_filter(file) {
            continue;
        }
        let path = file.display_path();
        let file_body = append_file_preamble(
            app,
            &mut lines,
            &mut line_idx,
            current_line_idx,
            file_idx,
            file,
            inner.width as usize,
            (visible_start, visible_end),
            &mut input,
        );
        if file_body == FileBody::Collapsed {
            continue;
        }
        if file_body == FileBody::Hunks {
            // Get line comments for this file
            let line_comments = app
                .session
                .files
                .get(path)
                .map(|r| &r.line_comments)
                .unwrap_or(&crate::ui::diff_view::EMPTY_LINE_COMMENTS);

            let mut old_line_rows: std::collections::HashMap<u32, usize> =
                std::collections::HashMap::new();
            let mut new_line_rows: std::collections::HashMap<u32, usize> =
                std::collections::HashMap::new();
            for (hunk_idx, hunk) in file.hunks.iter().enumerate() {
                if append_gap_and_hunk_header(
                    app,
                    &mut lines,
                    &mut line_idx,
                    current_line_idx,
                    (visible_start, visible_end),
                    file,
                    file_idx,
                    hunk_idx,
                    |lines, line_idx, expanded_line| {
                        let line_search = app
                            .search_paint_at(*line_idx)
                            .map(|needle| (needle, search_style));
                        render_expanded_context_line(
                            lines,
                            &mut content_rows,
                            &mut cuts,
                            visible_cols,
                            line_idx,
                            current_line_idx,
                            expanded_line,
                            &app.theme,
                            lw,
                            app.relative_line_numbers,
                            line_search,
                        );
                    },
                ) {
                    continue;
                }

                // Diff lines
                let word_ranges = app.hunk_word_ranges(file_idx, hunk_idx);
                let box_extra_indent = lw.saturating_sub(4);
                let inline_comment_width = comment_width;
                for (line_in_hunk, diff_line) in hunk.lines.iter().enumerate() {
                    // Hot path: skip span/style allocation entirely for diff
                    // lines outside the viewport. Comment handling below still
                    // runs so `line_idx` stays exact and any comment box that
                    // crosses into the viewport is rendered.
                    if line_idx < visible_start || line_idx >= visible_end {
                        lines.push(Line::default());
                        line_idx += 1;
                    } else {
                        let base_style = match diff_line.origin {
                            LineOrigin::Addition => styles::diff_add_style(&app.theme),
                            LineOrigin::Deletion => styles::diff_del_style(&app.theme),
                            LineOrigin::Context => styles::diff_context_style(&app.theme),
                        };
                        let style = base_style;
                        // A commit message is prose, not code: render it without
                        // line numbers, matching the side-by-side view.
                        let line_num_str = crate::ui::diff_view::line_number_cell(
                            crate::ui::diff_view::unified_display_lineno(
                                diff_line,
                                app.relative_line_numbers,
                                line_idx,
                                current_line_idx,
                                file.is_commit_message,
                            ),
                            lw,
                            crate::ui::diff_view::stage_cell(diff_line),
                        );
                        let prefix = crate::ui::diff_view::unified_line_origin_marker(diff_line);

                        let indicator = cursor_indicator(line_idx, current_line_idx);

                        let line_num_style = styles::dim_style(&app.theme);

                        let mut line_spans = vec![
                            Span::styled(
                                indicator,
                                styles::current_line_indicator_style(&app.theme),
                            ),
                            Span::styled(line_num_str, line_num_style),
                            Span::styled(
                                format!("{prefix} "),
                                styles::diff_marker_style(
                                    &app.theme,
                                    diff_line.origin,
                                    diff_line.highlighted_spans.is_some(),
                                ),
                            ),
                        ];
                        let content_start = line_spans.len();
                        content_rows.insert(line_idx);

                        // A very long line is cut to what this frame shows.
                        // Everything after the indicator scrolls with it.
                        let lead = line_spans[1..].iter().map(|s| s.content.width()).sum();
                        let window = LineWindow::new(diff_line, visible_cols.with_lead(lead));
                        if window.cut != Cut::default() {
                            cuts.insert(line_idx, window.cut);
                        }
                        let diff_line: &DiffLine = &window.line;

                        if let Some(ref highlighted) = diff_line.highlighted_spans {
                            for (span_style, span_text) in highlighted {
                                let live_style = styles::patch_highlighted_span_bg(
                                    *span_style,
                                    &app.theme,
                                    diff_line.origin,
                                );
                                line_spans.push(Span::styled(span_text.clone(), live_style));
                            }
                        } else {
                            line_spans.push(Span::styled(diff_line.content.clone(), style));
                        }

                        // Mark add/del lines with their effective EOL style so we can paint full
                        // row backgrounds later (including wrapped visual rows).
                        let eol_marker = matches!(
                            diff_line.origin,
                            LineOrigin::Addition | LineOrigin::Deletion
                        )
                        .then(|| {
                            let eol_style = match diff_line.highlighted_spans.as_ref() {
                                // For syntax-highlighted lines (including empty highlighted lines),
                                // use syntax diff background so row fill matches code spans.
                                Some(_) => {
                                    let syntax_bg = match diff_line.origin {
                                        LineOrigin::Addition => app.theme.syntax_add_bg,
                                        LineOrigin::Deletion => app.theme.syntax_del_bg,
                                        LineOrigin::Context => app.theme.panel_bg,
                                    };
                                    let base = line_spans.last().map(|s| s.style).unwrap_or(style);
                                    base.bg(syntax_bg)
                                }
                                // Non-highlighted lines keep classic diff background.
                                None => line_spans.last().map(|s| s.style).unwrap_or(style),
                            };
                            // Zero-width marker span carrying the background style.
                            Span::styled(String::new(), eol_style)
                        });

                        // After the EOL marker, which copies the last span's
                        // style: a changed last word must not tint the row fill.
                        if let Some(changed) = window.changed(
                            word_ranges
                                .as_deref()
                                .and_then(|ranges| ranges.get(line_in_hunk))
                                .and_then(|changed| changed.as_deref()),
                        ) {
                            let content_spans = line_spans.split_off(content_start);
                            line_spans.extend(crate::ui::text_utils::apply_word_emphasis_spans(
                                content_spans,
                                changed,
                                styles::word_emphasis_style(
                                    &app.theme,
                                    diff_line.origin,
                                    diff_line.highlighted_spans.is_some(),
                                ),
                            ));
                        }

                        let search = window.search(
                            app.search_paint_at(line_idx)
                                .map(|needle| (needle, search_style)),
                        );
                        if let Some((matcher, style)) = as_matcher(&search) {
                            let content_spans = line_spans.split_off(content_start);
                            line_spans.extend(crate::ui::text_utils::apply_search_highlight_spans(
                                content_spans,
                                matcher,
                                style,
                            ));
                        }
                        line_spans.extend(eol_marker);

                        lines.push(Line::from(line_spans));
                        line_idx += 1;
                    }

                    // Row of the source line just emitted — shared by every
                    // comment anchored at this line so their bars cap on the
                    // real source row, not on each other's borders.
                    let source_line_row = line_idx.saturating_sub(1);
                    if let Some(old_ln) = diff_line.old_lineno {
                        old_line_rows.insert(old_ln, source_line_row);
                    }
                    if let Some(new_ln) = diff_line.new_lineno {
                        new_line_rows.insert(new_ln, source_line_row);
                    }

                    // Show line comments for both old side (deleted lines) and new side (added/context)
                    // Old side comments (for deleted lines)
                    if let Some(old_ln) = diff_line.old_lineno {
                        // Check if we're adding/editing a comment on this line (old side)
                        let is_line_comment_mode = app.input_mode == InputMode::Comment
                            && !app.comment_is_file_level
                            && file_idx == app.diff_state.current_file_idx
                            && app.comment_line == Some((old_ln, LineSide::Old));

                        if let Some(comments) = line_comments.get(&old_ln) {
                            for comment in comments {
                                if comment.side == Some(LineSide::Old)
                                    && app.comment_visible(comment)
                                {
                                    // Skip if this comment is being edited
                                    let is_being_edited = is_line_comment_mode
                                        && app.editing_comment_id.as_ref() == Some(&comment.id);

                                    if is_being_edited {
                                        let line_range = app
                                            .comment_line_range
                                            .map(|(r, _)| r)
                                            .or_else(|| Some(LineRange::single(old_ln)));
                                        let (input_lines, cursor_info) =
                                            comment_panel::format_comment_input_lines(
                                                &app.theme,
                                                comment_type_presentation(app, &app.comment_type),
                                                &app.comment_buffer,
                                                app.comment_cursor,
                                                line_range,
                                                true,
                                                inline_comment_width,
                                                app.comment_vim_mode_label()
                                                    .as_ref()
                                                    .map(|(t, w)| (t.as_str(), *w)),
                                                app.supports_keyboard_enhancement,
                                            );
                                        input.cursor_logical_line =
                                            Some(line_idx + cursor_info.line_offset);
                                        input.cursor_column =
                                            1 + box_extra_indent as u16 + cursor_info.column;
                                        input.input_box_range = Some((
                                            line_idx,
                                            line_idx + input_lines.len().saturating_sub(1),
                                        ));
                                        let annotations_replaced = App::comment_display_lines(
                                            comment,
                                            inner.width as usize,
                                        );
                                        input.annotation_offset = Some((
                                            line_idx,
                                            input_lines.len(),
                                            annotations_replaced,
                                        ));

                                        for mut input_line in input_lines {
                                            indent_comment_box_line(
                                                &mut input_line,
                                                box_extra_indent,
                                            );
                                            let indicator =
                                                cursor_indicator(line_idx, current_line_idx);
                                            input_line.spans.insert(
                                                0,
                                                Span::styled(
                                                    indicator,
                                                    styles::current_line_indicator_style(
                                                        &app.theme,
                                                    ),
                                                ),
                                            );
                                            lines.push(input_line);
                                            line_idx += 1;
                                        }
                                        push_comment_bar(
                                            &mut comment_bars,
                                            source_line_row,
                                            line_range,
                                            &old_line_rows,
                                        );
                                    } else {
                                        let line_range = comment
                                            .line_range
                                            .or_else(|| Some(LineRange::single(old_ln)));
                                        let rows = App::comment_display_lines(
                                            comment,
                                            inner.width as usize,
                                        );
                                        // The bar is recorded either way: it is
                                        // painted above the box, so it can be on
                                        // screen while the box itself is not.
                                        if !comment_box_visible(
                                            line_idx,
                                            rows,
                                            (visible_start, visible_end),
                                        ) {
                                            skip_comment_box(&mut lines, &mut line_idx, rows);
                                        } else {
                                            let comment_lines = comment_panel::format_comment_lines(
                                                &app.theme,
                                                comment_type_presentation(
                                                    app,
                                                    &comment.comment_type,
                                                ),
                                                &comment.content,
                                                line_range,
                                                inline_comment_width,
                                                (comment.author != app.username)
                                                    .then_some(comment.author.as_str()),
                                            );
                                            for mut comment_line in comment_lines {
                                                indent_comment_box_line(
                                                    &mut comment_line,
                                                    box_extra_indent,
                                                );
                                                let is_current = line_idx == current_line_idx;
                                                let indicator =
                                                    if is_current { "▶" } else { " " };
                                                comment_line.spans.insert(
                                                    0,
                                                    Span::styled(
                                                        indicator,
                                                        styles::current_line_indicator_style(
                                                            &app.theme,
                                                        ),
                                                    ),
                                                );
                                                lines.push(comment_line);
                                                line_idx += 1;
                                            }
                                        }
                                        push_comment_bar(
                                            &mut comment_bars,
                                            source_line_row,
                                            line_range,
                                            &old_line_rows,
                                        );
                                    }
                                }
                            }
                        }

                        // Render remote review threads anchored at this old-side line.
                        render_remote_threads_for_anchor(
                            &mut lines,
                            &mut line_idx,
                            current_line_idx,
                            source_line_row,
                            app,
                            &remote_index,
                            path,
                            old_ln,
                            LineSide::Old,
                            box_extra_indent,
                            &old_line_rows,
                            &mut comment_bars,
                        );

                        // Render inline input for new line comment (old side)
                        if is_line_comment_mode && app.editing_comment_id.is_none() {
                            let line_range = app
                                .comment_line_range
                                .map(|(r, _)| r)
                                .or_else(|| Some(LineRange::single(old_ln)));
                            let (input_lines, cursor_info) =
                                comment_panel::format_comment_input_lines(
                                    &app.theme,
                                    comment_type_presentation(app, &app.comment_type),
                                    &app.comment_buffer,
                                    app.comment_cursor,
                                    line_range,
                                    false,
                                    inline_comment_width,
                                    app.comment_vim_mode_label()
                                        .as_ref()
                                        .map(|(t, w)| (t.as_str(), *w)),
                                    app.supports_keyboard_enhancement,
                                );
                            input.cursor_logical_line = Some(line_idx + cursor_info.line_offset);
                            input.cursor_column = 1 + box_extra_indent as u16 + cursor_info.column;
                            input.input_box_range =
                                Some((line_idx, line_idx + input_lines.len().saturating_sub(1)));
                            input.annotation_offset = Some((line_idx, input_lines.len(), 0));

                            for mut input_line in input_lines {
                                indent_comment_box_line(&mut input_line, box_extra_indent);
                                let indicator = cursor_indicator(line_idx, current_line_idx);
                                input_line.spans.insert(
                                    0,
                                    Span::styled(
                                        indicator,
                                        styles::current_line_indicator_style(&app.theme),
                                    ),
                                );
                                lines.push(input_line);
                                line_idx += 1;
                            }
                            push_comment_bar(
                                &mut comment_bars,
                                source_line_row,
                                line_range,
                                &old_line_rows,
                            );
                        }
                    }

                    // New side comments (for added/context lines)
                    if let Some(new_ln) = diff_line.new_lineno {
                        // Check if we're adding/editing a comment on this line (new side)
                        let is_line_comment_mode = app.input_mode == InputMode::Comment
                            && !app.comment_is_file_level
                            && file_idx == app.diff_state.current_file_idx
                            && app.comment_line == Some((new_ln, LineSide::New));

                        if let Some(comments) = line_comments.get(&new_ln) {
                            for comment in comments {
                                if comment.side != Some(LineSide::Old)
                                    && app.comment_visible(comment)
                                {
                                    // Skip if this comment is being edited
                                    let is_being_edited = is_line_comment_mode
                                        && app.editing_comment_id.as_ref() == Some(&comment.id);

                                    if is_being_edited {
                                        let line_range = app
                                            .comment_line_range
                                            .map(|(r, _)| r)
                                            .or_else(|| Some(LineRange::single(new_ln)));
                                        let (input_lines, cursor_info) =
                                            comment_panel::format_comment_input_lines(
                                                &app.theme,
                                                comment_type_presentation(app, &app.comment_type),
                                                &app.comment_buffer,
                                                app.comment_cursor,
                                                line_range,
                                                true,
                                                inline_comment_width,
                                                app.comment_vim_mode_label()
                                                    .as_ref()
                                                    .map(|(t, w)| (t.as_str(), *w)),
                                                app.supports_keyboard_enhancement,
                                            );
                                        input.cursor_logical_line =
                                            Some(line_idx + cursor_info.line_offset);
                                        input.cursor_column =
                                            1 + box_extra_indent as u16 + cursor_info.column;
                                        input.input_box_range = Some((
                                            line_idx,
                                            line_idx + input_lines.len().saturating_sub(1),
                                        ));
                                        let annotations_replaced = App::comment_display_lines(
                                            comment,
                                            inner.width as usize,
                                        );
                                        input.annotation_offset = Some((
                                            line_idx,
                                            input_lines.len(),
                                            annotations_replaced,
                                        ));

                                        for mut input_line in input_lines {
                                            indent_comment_box_line(
                                                &mut input_line,
                                                box_extra_indent,
                                            );
                                            let indicator =
                                                cursor_indicator(line_idx, current_line_idx);
                                            input_line.spans.insert(
                                                0,
                                                Span::styled(
                                                    indicator,
                                                    styles::current_line_indicator_style(
                                                        &app.theme,
                                                    ),
                                                ),
                                            );
                                            lines.push(input_line);
                                            line_idx += 1;
                                        }
                                        push_comment_bar(
                                            &mut comment_bars,
                                            source_line_row,
                                            line_range,
                                            &new_line_rows,
                                        );
                                    } else {
                                        let line_range = comment
                                            .line_range
                                            .or_else(|| Some(LineRange::single(new_ln)));
                                        let rows = App::comment_display_lines(
                                            comment,
                                            inner.width as usize,
                                        );
                                        // The bar is recorded either way: it is
                                        // painted above the box, so it can be on
                                        // screen while the box itself is not.
                                        if !comment_box_visible(
                                            line_idx,
                                            rows,
                                            (visible_start, visible_end),
                                        ) {
                                            skip_comment_box(&mut lines, &mut line_idx, rows);
                                        } else {
                                            let comment_lines = comment_panel::format_comment_lines(
                                                &app.theme,
                                                comment_type_presentation(
                                                    app,
                                                    &comment.comment_type,
                                                ),
                                                &comment.content,
                                                line_range,
                                                inline_comment_width,
                                                (comment.author != app.username)
                                                    .then_some(comment.author.as_str()),
                                            );
                                            for mut comment_line in comment_lines {
                                                indent_comment_box_line(
                                                    &mut comment_line,
                                                    box_extra_indent,
                                                );
                                                let indicator =
                                                    cursor_indicator(line_idx, current_line_idx);
                                                comment_line.spans.insert(
                                                    0,
                                                    Span::styled(
                                                        indicator,
                                                        styles::current_line_indicator_style(
                                                            &app.theme,
                                                        ),
                                                    ),
                                                );
                                                lines.push(comment_line);
                                                line_idx += 1;
                                            }
                                        }
                                        push_comment_bar(
                                            &mut comment_bars,
                                            source_line_row,
                                            line_range,
                                            &new_line_rows,
                                        );
                                    }
                                }
                            }
                        }

                        // Render remote review threads anchored at this new-side line.
                        render_remote_threads_for_anchor(
                            &mut lines,
                            &mut line_idx,
                            current_line_idx,
                            source_line_row,
                            app,
                            &remote_index,
                            path,
                            new_ln,
                            LineSide::New,
                            box_extra_indent,
                            &new_line_rows,
                            &mut comment_bars,
                        );

                        // Render inline input for new line comment (new side)
                        if is_line_comment_mode && app.editing_comment_id.is_none() {
                            let line_range = app
                                .comment_line_range
                                .map(|(r, _)| r)
                                .or_else(|| Some(LineRange::single(new_ln)));
                            let (input_lines, cursor_info) =
                                comment_panel::format_comment_input_lines(
                                    &app.theme,
                                    comment_type_presentation(app, &app.comment_type),
                                    &app.comment_buffer,
                                    app.comment_cursor,
                                    line_range,
                                    false,
                                    inline_comment_width,
                                    app.comment_vim_mode_label()
                                        .as_ref()
                                        .map(|(t, w)| (t.as_str(), *w)),
                                    app.supports_keyboard_enhancement,
                                );
                            input.cursor_logical_line = Some(line_idx + cursor_info.line_offset);
                            input.cursor_column = 1 + box_extra_indent as u16 + cursor_info.column;
                            input.input_box_range =
                                Some((line_idx, line_idx + input_lines.len().saturating_sub(1)));
                            input.annotation_offset = Some((line_idx, input_lines.len(), 0));

                            for mut input_line in input_lines {
                                indent_comment_box_line(&mut input_line, box_extra_indent);
                                let indicator = cursor_indicator(line_idx, current_line_idx);
                                input_line.spans.insert(
                                    0,
                                    Span::styled(
                                        indicator,
                                        styles::current_line_indicator_style(&app.theme),
                                    ),
                                );
                                lines.push(input_line);
                                line_idx += 1;
                            }
                            push_comment_bar(
                                &mut comment_bars,
                                source_line_row,
                                line_range,
                                &new_line_rows,
                            );
                        }
                    }
                }
            }
        }

        append_eof_gap(
            app,
            &mut lines,
            &mut line_idx,
            current_line_idx,
            (visible_start, visible_end),
            file,
            file_idx,
            |lines, line_idx, expanded_line| {
                let line_search = app
                    .search_paint_at(*line_idx)
                    .map(|needle| (needle, search_style));
                render_expanded_context_line(
                    lines,
                    &mut content_rows,
                    &mut cuts,
                    visible_cols,
                    line_idx,
                    current_line_idx,
                    expanded_line,
                    &app.theme,
                    lw,
                    app.relative_line_numbers,
                    line_search,
                );
            },
        );

        // Inter-file spacing. In single-file view, the row doubles as a
        // hint naming the next file and the key that moves into it, so
        // the user always knows what's on the other side of the edge.
        // Falls back to a plain blank on the last file (or in multi-file
        // mode) where the indicator is already pulling its weight.
        let indicator = cursor_indicator(line_idx, current_line_idx);
        let next_hint_path = if app.is_single_file_view {
            crate::ui::diff_view::next_visible_file_path(app)
        } else {
            None
        };
        if let Some(next_path) = next_hint_path {
            lines.push(Line::from(vec![
                Span::styled(indicator, styles::current_line_indicator_style(&app.theme)),
                Span::styled(
                    crate::ui::diff_view::spacing_next_file_hint_text(
                        &next_path,
                        app.supports_keyboard_enhancement,
                    ),
                    Style::default()
                        .fg(app.theme.fg_secondary)
                        .add_modifier(Modifier::DIM),
                ),
            ]));
        } else {
            lines.push(Line::from(Span::styled(
                indicator,
                styles::current_line_indicator_style(&app.theme),
            )));
        }
        line_idx += 1;
    }

    app.comment_input_annotation_offset = input.annotation_offset;

    // Auto-scroll so the comment input box stays visible while the user types.
    // Without this, adding a comment near the bottom/top of the viewport would
    // place the input box off-screen and the user couldn't see what they type.
    let wrap = app.diff_state.wrap_lines;
    let viewport_width = inner.width as usize;
    let gutter_wrap = app.wrap_style == WrapStyle::Gutter;
    let content_start =
        |idx: usize| (gutter_wrap && content_rows.contains(&idx)).then_some(GUTTER_SPANS);
    let flow_start =
        |idx: usize| (!gutter_wrap && content_rows.contains(&idx)).then_some(GUTTER_SPANS);
    scroll_comment_input_into_view(
        &mut app.diff_state.scroll_offset,
        input.input_box_range,
        input.cursor_logical_line,
        inner.height as usize,
        lines.len(),
        |idx| {
            unified_row_height(
                &lines,
                idx,
                content_start(idx),
                flow_start(idx),
                wrap,
                viewport_width,
            )
        },
    );

    let visible_lines_unscrolled: Vec<Line> = lines
        .into_iter()
        .skip(app.diff_state.scroll_offset)
        .take(inner.height as usize)
        .collect();

    // Calculate the width of each line for max_content_width and visible line count
    let line_widths: Vec<usize> = visible_lines_unscrolled
        .iter()
        .enumerate()
        .map(|(i, line)| {
            let cut = cuts.get(&(app.diff_state.scroll_offset + i));
            line.spans
                .iter()
                .map(|span| span.content.width())
                .sum::<usize>()
                + cut.map_or(0, |cut| cut.total)
        })
        .collect();

    let max_content_width = line_widths.iter().copied().max().unwrap_or(0);

    app.diff_state.max_content_width = max_content_width;

    let scroll_offset = app.diff_state.scroll_offset;
    // Single pass: wrap each logical line once, producing both the visual
    // rows to render and the per-line height used by every row-mapping
    // consumer below, so the two can't disagree.
    let (row_heights, wrapped_lines): (Vec<usize>, Option<Vec<Line>>) =
        if wrap && viewport_width > 0 {
            let mut heights = Vec::with_capacity(visible_lines_unscrolled.len());
            let mut out: Vec<Line> = Vec::new();
            for (i, line) in visible_lines_unscrolled.iter().enumerate() {
                let rows = wrap_unified_row(
                    &line.spans,
                    content_start(scroll_offset + i),
                    flow_start(scroll_offset + i),
                    viewport_width,
                );
                heights.push(rows.len());
                out.extend(rows.into_iter().map(Line::from));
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

    let max_scroll_x = max_content_width.saturating_sub(viewport_width);
    if app.diff_state.scroll_x > max_scroll_x {
        app.diff_state.scroll_x = max_scroll_x;
    }
    if app.diff_state.wrap_lines {
        app.diff_state.scroll_x = 0;
    }

    let scroll_x = app.diff_state.scroll_x;
    // Only the no-wrap path needs owned per-row copies for the pan transform;
    // the wrap path has already consumed `visible_lines_unscrolled` by reference.
    let visible_lines: Vec<Line> = match wrapped_lines {
        Some(out) => out,
        None => visible_lines_unscrolled
            .iter()
            .enumerate()
            .map(|(i, line)| {
                let cut = cuts.get(&(scroll_offset + i));
                let before = cut.map_or(0, |cut| cut.before);
                apply_horizontal_scroll(line.clone(), scroll_x.saturating_sub(before))
            })
            .collect(),
    };

    // Paint per-visual-row add/del backgrounds across full row width.
    paint_unified_diff_rows_with(
        frame,
        inner,
        &visible_lines_unscrolled,
        &row_heights,
        |_idx, line| unified_line_bg_style(line, &app.theme),
    );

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
        fixed_gutters: false,
        lineno_width: lw,
        // Flow-wrap wraps the whole row from the left edge; its continuations
        // have no gutter. Gutter-wrap pads them to start after the lineno.
        continuation_rows_have_gutter: app.wrap_style == WrapStyle::Gutter,
    };

    // Section-marker row tint (hunk headers + expand/hidden stubs). Painted
    // before the paragraph so cursor-line and selection overlays still win
    // on the active row.
    crate::ui::diff_view::paint_section_highlight(frame, &overlay_ctx);

    // Keep paragraph bg unset so pre-painted per-row diff backgrounds remain visible.
    let diff = Paragraph::new(visible_lines).style(Style::default().fg(app.theme.fg_primary));
    frame.render_widget(diff, inner);

    // Cursor-line bg has to land after the paragraph: spans on +/- lines carry
    // explicit diff_add_bg/diff_del_bg that would mask a pre-paint over the code.
    paint_cursor_line_highlight(frame, inner, &visible_lines_unscrolled, &row_heights, app);

    if let Some(sel) = app.visual_selection {
        paint_visual_selection_overlay(frame, inner, app, sel, &app.theme);
    }

    // File-section header rules extended to the full viewport width.
    crate::ui::diff_view::paint_file_header_fill(frame, &overlay_ctx);

    // Comment-box overlays painted last so the box + bar always win on their
    // single cells regardless of cursor-line / selection underlays.
    crate::ui::diff_view::paint_comment_box_bar(frame, &overlay_ctx);
    crate::ui::diff_view::paint_comment_box_right_border(frame, &overlay_ctx);

    // Calculate screen position for comment cursor if in Comment mode
    if let Some(cursor_logical_line) = input.cursor_logical_line {
        let scroll_offset = app.diff_state.scroll_offset;
        // Use visible_line_count which accounts for line wrapping
        let visible_lines_count = app.diff_state.visible_line_count.max(1);

        // Check if the cursor line is visible (after scrolling)
        if cursor_logical_line >= scroll_offset
            && cursor_logical_line < scroll_offset + visible_lines_count
        {
            // Calculate screen row - need to account for wrapping
            let logical_offset = cursor_logical_line - scroll_offset;

            // Calculate visual row by summing wrapped line heights
            let mut visual_row: u16 = 0;
            let viewport_width = inner.width as usize;

            if app.diff_state.wrap_lines && viewport_width > 0 {
                // Sum the word-wrap-accurate heights of the lines before the
                // cursor so the terminal cursor lands on the right visual row.
                for i in 0..logical_offset {
                    visual_row += row_heights.get(i).copied().unwrap_or(1) as u16;
                }
            } else {
                visual_row = logical_offset as u16;
            }

            // Account for diff area position (inner starts at diff block's inner area)
            let screen_col = inner.x + input.cursor_column;
            let screen_row_abs = inner.y + visual_row;

            app.comment_cursor_screen_pos = Some((screen_col, screen_row_abs));
        }
    }
}

/// Render remote review threads anchored at `(path, line, side)` into the
/// growing line buffer. No-op when no visible threads anchor here (the index
/// is empty under `:comments hide`). Resolved/outdated threads use muted styling
/// per the spec; visible-but-resolved threads only render under `:comments all`.
#[allow(clippy::too_many_arguments)]
fn render_remote_threads_for_anchor(
    lines: &mut Vec<ratatui::text::Line<'static>>,
    line_idx: &mut usize,
    current_line_idx: usize,
    source_line_row: usize,
    app: &App,
    remote_index: &RemoteThreadIndex,
    file_path: &std::path::Path,
    line: u32,
    side: LineSide,
    box_extra_indent: usize,
    side_rows: &std::collections::HashMap<u32, usize>,
    comment_bars: &mut Vec<crate::ui::diff_view::CommentBarAnchor>,
) {
    if app.forge_review_threads.is_empty() {
        return;
    }
    let visibility = app.session.remote_comments_visibility;
    for &thread_idx in app
        .remote_threads_at(remote_index, file_path, line, side)
        .iter()
    {
        let thread = &app.forge_review_threads[thread_idx];
        let Some(muted) = visibility.render_decision(thread) else {
            continue;
        };

        // Render the entire thread as one fused box so it reads as a
        // single discussion unit.
        let thread_lines =
            comment_panel::format_remote_thread_lines(&app.theme, thread, muted, app.forge_kind());
        for mut comment_line in thread_lines {
            indent_comment_box_line(&mut comment_line, box_extra_indent);
            let indicator = cursor_indicator(*line_idx, current_line_idx);
            comment_line.spans.insert(
                0,
                ratatui::text::Span::styled(
                    indicator,
                    styles::current_line_indicator_style(&app.theme),
                ),
            );
            lines.push(comment_line);
            *line_idx += 1;
        }
        push_comment_bar(
            comment_bars,
            source_line_row,
            Some(crate::model::LineRange::single(line)),
            side_rows,
        );
    }
}

/// Render a single expanded context line (shared by unified + side-by-side via unified path)
#[allow(clippy::too_many_arguments)]
fn render_expanded_context_line(
    lines: &mut Vec<Line<'_>>,
    content_rows: &mut HashSet<usize>,
    cuts: &mut HashMap<usize, Cut>,
    visible_cols: Visible,
    line_idx: &mut usize,
    current_line_idx: usize,
    expanded_line: &crate::model::DiffLine,
    theme: &Theme,
    lw: usize,
    relative_line_numbers: bool,
    search: Option<(&crate::ui::text_utils::SearchPattern, Style)>,
) {
    #[cfg(test)]
    crate::ui::diff_view::EXPANDED_ROWS_BUILT.with(|v| v.set(v.get() + 1));
    // The line number field and two spaces scroll with the content.
    let window = LineWindow::new(expanded_line, visible_cols.with_lead(lw + 3));
    if window.cut != Cut::default() {
        cuts.insert(*line_idx, window.cut);
    }
    let search = window.search(search);
    let search = as_matcher(&search);
    let expanded_line: &crate::model::DiffLine = &window.line;
    let indicator = cursor_indicator(*line_idx, current_line_idx);
    let line_num = crate::ui::diff_view::expanded_context_lineno_field(
        expanded_line,
        lw,
        relative_line_numbers,
        *line_idx,
        current_line_idx,
    );
    let mut line_spans = vec![
        Span::styled(indicator, styles::current_line_indicator_style(theme)),
        Span::styled(line_num, styles::expanded_context_style(theme)),
        Span::styled("  ", styles::expanded_context_style(theme)),
    ];
    let content_start = line_spans.len();
    content_rows.insert(*line_idx);
    line_spans.push(Span::styled(
        expanded_line.content.clone(),
        styles::expanded_context_style(theme),
    ));
    if let Some((needle, hl)) = search {
        let content_spans = line_spans.split_off(content_start);
        line_spans.extend(crate::ui::text_utils::apply_search_highlight_spans(
            content_spans,
            needle,
            hl,
        ));
    }
    lines.push(Line::from(line_spans));
    *line_idx += 1;
}

#[cfg(test)]
mod remote_comments_snapshot_tests {
    //! Render-snapshot tests for inline remote review threads in the
    //! unified diff. We drive `ui::render` against `TestBackend` and check
    //! for the provider badge text on the expected row.
    use crate::app::{
        AnnotatedLine, App, DiffSource, DiffViewMode, InputMode, PullRequestDiffSource, SelPoint,
        VisualSelection, WrapStyle,
    };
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
        // Two-line file with one context line and one addition so we have
        // a stable `line=2` anchor for the test thread.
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

    fn header_only_diff_file_at(path: &str) -> DiffFile {
        let hunks = Vec::new();
        let content_hash = DiffFile::compute_content_hash(&hunks);
        DiffFile {
            is_unavailable: false,
            old_path: Some(PathBuf::from(path)),
            new_path: Some(PathBuf::from(path)),
            status: FileStatus::Modified,
            hunks,
            is_binary: false,
            is_too_large: false,
            is_commit_message: false,
            content_hash,
        }
    }

    fn thread(
        id: &str,
        author: &str,
        body: &str,
        line: u32,
        resolved: bool,
        outdated: bool,
    ) -> RemoteReviewThread {
        RemoteReviewThread {
            id: id.to_string(),
            path: "src/lib.rs".to_string(),
            line: Some(line),
            side: RemoteCommentSide::Right,
            is_resolved: resolved,
            is_outdated: outdated,
            comments: vec![RemoteReviewComment {
                id: format!("{id}-root"),
                author: Some(author.to_string()),
                body: body.to_string(),
                url: "https://example.com/x".to_string(),
                ..Default::default()
            }],
        }
    }

    fn make_pr_app() -> App {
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
        App::build(
            Box::new(SnapshotVcs {
                info: vcs_info.clone(),
            }),
            vcs_info,
            Theme::dark(),
            None,
            false,
            vec![sample_diff_file()],
            session,
            DiffSource::PullRequest(Box::new(pr)),
            InputMode::Normal,
            Vec::new(),
            None,
            None,
        )
        .expect("build app")
    }

    fn make_revision_app(diff_files: Vec<DiffFile>) -> App {
        let vcs_info = VcsInfo {
            root_path: PathBuf::from("/tmp/tuicr"),
            head_commit: "headsha".to_string(),
            branch_name: None,
            vcs_type: VcsType::Git,
        };
        let session = ReviewSession::new(
            vcs_info.root_path.clone(),
            "headsha".to_string(),
            None,
            SessionDiffSource::CommitRange,
        );
        App::build(
            Box::new(SnapshotVcs {
                info: vcs_info.clone(),
            }),
            vcs_info,
            Theme::dark(),
            None,
            false,
            diff_files,
            session,
            DiffSource::CommitRange(vec!["HEAD".to_string()]),
            InputMode::Normal,
            Vec::new(),
            None,
            None,
        )
        .expect("build app")
    }

    fn draw(app: &mut App) -> Buffer {
        let backend = TestBackend::new(140, 30);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| render(frame, app))
            .expect("draw frame");
        terminal.backend().buffer().clone()
    }

    fn draw_diff(app: &mut App) -> Buffer {
        let backend = TestBackend::new(100, 12);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                crate::ui::diff_view::render_diff_view(frame, app, Rect::new(0, 0, 100, 12))
            })
            .expect("draw diff");
        terminal.backend().buffer().clone()
    }

    fn draw_unified_diff(app: &mut App) -> Buffer {
        let backend = TestBackend::new(100, 12);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| super::render_unified_diff(frame, app, Rect::new(0, 0, 100, 12)))
            .expect("draw unified diff");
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

    #[test]
    fn viewport_position_counts_wrapping_and_ignores_the_final_separator() {
        use crate::ui::scroll_position::{ScrollPosition, diff_position};

        for mode in [DiffViewMode::Unified, DiffViewMode::SideBySide] {
            for wrap_style in [WrapStyle::Flow, WrapStyle::Gutter] {
                let mut file = sample_diff_file();
                file.hunks[0].lines[1].content = "long text ".repeat(200);
                let mut app = make_revision_app(vec![file]);
                app.show_file_list = true;
                app.diff_view_mode = mode;
                app.wrap_style = wrap_style;
                app.diff_state.wrap_lines = true;
                app.rebuild_annotations();
                draw_diff(&mut app);
                assert_eq!(diff_position(&app), ScrollPosition::Top, "{mode:?}");

                app.jump_to_bottom();
                draw_diff(&mut app);
                assert!(
                    matches!(diff_position(&app), ScrollPosition::Percent(_)),
                    "a partially visible final wrapped line is not Bot: {mode:?}",
                );

                app.diff_state.wrap_lines = false;
                app.diff_state.scroll_offset = 0;
                draw_diff(&mut app);
                assert_eq!(diff_position(&app), ScrollPosition::All, "{mode:?}");

                app.jump_to_bottom();
                let buffer = draw_diff(&mut app);
                assert!(
                    matches!(
                        diff_position(&app),
                        ScrollPosition::All | ScrollPosition::Bottom
                    ),
                    "the trailing separator must not prevent Bot/All: {mode:?}",
                );
                assert!(body_text(&buffer).contains(" All ┘"));
            }
        }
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

    fn wrapping_diff_file(count: u32) -> DiffFile {
        let lines: Vec<DiffLine> = (1..=count)
            .map(|i| DiffLine {
                origin: LineOrigin::Addition,
                content: format!("line {i} {}", "x".repeat(120)),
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
    fn should_align_wrapped_diff_content_after_blank_gutters() {
        for origin in [
            LineOrigin::Addition,
            LineOrigin::Deletion,
            LineOrigin::Context,
        ] {
            for relative in [false, true] {
                let mut file = wrapping_diff_file(1);
                let line = &mut file.hunks[0].lines[0];
                line.origin = origin;
                line.old_lineno = (origin != LineOrigin::Addition).then_some(1);
                line.new_lineno = (origin != LineOrigin::Deletion).then_some(1);
                let mut app = make_revision_app(vec![file]);
                app.relative_line_numbers = relative;
                app.wrap_style = WrapStyle::Gutter;
                app.set_diff_wrap(true);
                let _ = draw_unified_diff(&mut app);
                let inner = app.diff_inner_area.unwrap();
                let gutter = crate::app::unified_gutter(app.lineno_width());
                let content_width = (inner.width - gutter) as usize;
                app.diff_files[0].hunks[0].lines[0].content = "x".repeat(2 * content_width + 5);
                app.rebuild_annotations();
                let buffer = draw_unified_diff(&mut app);
                let annotation_idx = app
                    .line_annotations
                    .iter()
                    .position(|annotation| {
                        matches!(annotation, crate::app::AnnotatedLine::DiffLine { .. })
                    })
                    .unwrap();
                let rows: Vec<usize> = app
                    .diff_row_to_annotation
                    .iter()
                    .enumerate()
                    .filter_map(|(row, &idx)| (idx == annotation_idx).then_some(row))
                    .collect();
                assert_eq!(rows.len(), 3);
                assert_eq!(
                    crate::ui::row_height::annotation_row_height(&app, annotation_idx),
                    3
                );
                for (i, row) in rows.into_iter().enumerate() {
                    let y = inner.y + row as u16;
                    assert_eq!(buffer[(inner.x + gutter, y)].symbol(), "x");
                    if i == 0 {
                        let marker = if origin == LineOrigin::Context {
                            " "
                        } else {
                            "▌"
                        };
                        assert_eq!(buffer[(inner.x + gutter - 2, y)].symbol(), marker);
                    } else {
                        for x in inner.x..inner.x + gutter {
                            assert_eq!(buffer[(x, y)].symbol(), " ");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn should_not_leave_a_gutter_only_row_when_flow_wrapped_word_does_not_fit_beside_the_gutter() {
        for relative in [false, true] {
            let mut app = make_revision_app(vec![wrapping_diff_file(1)]);
            app.relative_line_numbers = relative;
            app.wrap_style = WrapStyle::Flow;
            app.set_diff_wrap(true);
            let _ = draw_unified_diff(&mut app);
            let inner = app.diff_inner_area.unwrap();
            let gutter = crate::app::unified_gutter(app.lineno_width());
            // A single word that fits a fresh row but not what is left beside the gutter.
            let word = "x".repeat(inner.width as usize - 2);
            app.diff_files[0].hunks[0].lines[0].content = word.clone();
            app.rebuild_annotations();
            let buffer = draw_unified_diff(&mut app);
            let annotation_idx = app
                .line_annotations
                .iter()
                .position(|annotation| {
                    matches!(annotation, crate::app::AnnotatedLine::DiffLine { .. })
                })
                .unwrap();
            let rows: Vec<usize> = app
                .diff_row_to_annotation
                .iter()
                .enumerate()
                .filter_map(|(row, &idx)| (idx == annotation_idx).then_some(row))
                .collect();
            // The word fills the first row after the gutter and continues below it.
            assert_eq!(rows.len(), 2);
            let first = inner.y + rows[0] as u16;
            assert_eq!(buffer[(inner.x + gutter, first)].symbol(), "x");
            let drawn = (inner.x..inner.right())
                .map(|x| buffer[(x, first)].symbol().to_string())
                .collect::<String>();
            assert_eq!(drawn.matches('x').count() as u16, inner.width - gutter);
            assert_eq!(
                crate::ui::row_height::annotation_row_height(&app, annotation_idx),
                2
            );
        }
    }

    #[test]
    fn should_not_overwrite_wrapped_file_header_text_with_fill() {
        // Word wrapping breaks at the space, so how much of the last row is
        // text depends on the path length; sweep the boundary.
        for len in 80..110 {
            let path = format!("{} tail.rs", "x".repeat(len));
            let mut app = make_revision_app(vec![header_only_diff_file_at(&path)]);
            app.set_diff_wrap(true);
            let body = body_text(&draw_unified_diff(&mut app));

            assert!(
                body.contains("tail.rs") && body.contains("[M]"),
                "len {len}:\n{body}"
            );
        }
    }

    #[test]
    fn should_align_wrapped_code_after_comment_input_box() {
        let mut file = wrapping_diff_file(2);
        file.hunks[0].lines[0].content = "before the box".to_string();
        file.hunks[0].lines[1].content = "y".repeat(190);
        let mut app = make_revision_app(vec![file]);
        app.wrap_style = WrapStyle::Gutter;
        app.set_diff_wrap(true);
        let _ = draw_unified_diff(&mut app);
        app.enter_comment_mode(false, Some((1, LineSide::New)));
        let mut terminal = Terminal::new(TestBackend::new(100, 40)).unwrap();
        terminal
            .draw(|frame| super::render_unified_diff(frame, &mut app, Rect::new(0, 0, 100, 40)))
            .unwrap();
        let buffer = terminal.backend().buffer();
        assert!(body_text(buffer).contains("Type your comment..."));
        let inner = app.diff_inner_area.unwrap();
        let gutter = crate::app::unified_gutter(app.lineno_width());
        let rows: Vec<_> = (inner.y..inner.bottom())
            .filter(|&y| buffer[(inner.x + gutter, y)].symbol() == "y")
            .collect();
        assert_eq!(rows.len(), 3);
        assert_eq!(buffer[(inner.x + gutter - 2, rows[0])].symbol(), "▌");
        for &y in &rows[1..] {
            for x in inner.x..inner.x + gutter {
                assert_eq!(buffer[(x, y)].symbol(), " ");
            }
        }
    }

    #[test]
    fn should_wrap_from_left_edge_by_default() {
        let mut app = make_revision_app(vec![wrapping_diff_file(1)]);
        app.set_diff_wrap(true);
        let buffer = draw_unified_diff(&mut app);
        let inner = app.diff_inner_area.unwrap();
        let annotation_idx = app
            .line_annotations
            .iter()
            .position(|annotation| matches!(annotation, AnnotatedLine::DiffLine { .. }))
            .unwrap();
        let continuation = app
            .diff_row_to_annotation
            .iter()
            .enumerate()
            .filter(|&(_, &idx)| idx == annotation_idx)
            .nth(1)
            .unwrap()
            .0;
        assert_eq!(
            buffer[(inner.x, inner.y + continuation as u16)].symbol(),
            "x"
        );
    }

    #[test]
    fn selection_marker_matches_existing_row_colors_in_both_views() {
        use ratatui::style::Color;
        let matching = Color::Rgb(36, 45, 56);
        for mode in [DiffViewMode::Unified, DiffViewMode::SideBySide] {
            for wrap in [false, true] {
                for marker in [None, Some(matching)] {
                    let mut file = wrapping_diff_file(2);
                    for line in &mut file.hunks[0].lines {
                        line.content = "x".repeat(110);
                    }
                    let mut app = make_revision_app(vec![file]);
                    app.diff_view_mode = mode;
                    app.wrap_style = WrapStyle::Gutter;
                    app.theme.selection_marker = marker;
                    app.theme.cursor_line_bg = matching;
                    app.theme.bg_highlight = matching;
                    app.set_diff_wrap(wrap);
                    draw_diff(&mut app);
                    let indices: Vec<_> = app
                        .line_annotations
                        .iter()
                        .enumerate()
                        .filter_map(|(idx, ann)| {
                            matches!(
                                ann,
                                AnnotatedLine::DiffLine { .. }
                                    | AnnotatedLine::SideBySideLine { .. }
                            )
                            .then_some(idx)
                        })
                        .collect();
                    assert_eq!(indices.len(), 2);
                    app.diff_state.cursor_line = indices[0];
                    app.diff_state.scroll_offset = indices[0];
                    let buffer = draw_diff(&mut app);
                    let inner = app.diff_inner_area.unwrap();
                    let cursor_bg = app.theme.cursor_line_bg;
                    let mut cursor_rows = 0;
                    for (row, &idx) in app.diff_row_to_annotation.iter().enumerate() {
                        if idx == indices[0] {
                            cursor_rows += 1;
                            let y = inner.y + row as u16;
                            for x in inner.x..inner.right() {
                                assert_eq!(
                                    buffer[(x, y)].bg,
                                    cursor_bg,
                                    "{mode:?}, wrap={wrap}, x={x}, y={y}"
                                );
                            }
                        }
                    }
                    assert!(cursor_rows > 0);
                    if wrap {
                        assert!(cursor_rows > 1);
                    }
                    let caret = buffer
                        .content
                        .iter()
                        .find(|cell| cell.symbol() == "▶")
                        .expect("cursor marker");
                    assert_eq!(caret.fg, marker.unwrap_or(app.theme.border_focused));

                    app.enter_visual_mode_at_cursor();
                    app.diff_state.cursor_line = indices[1];
                    app.extend_visual_to_cursor();
                    let buffer = draw_diff(&mut app);
                    let geom = app.pane_geometry(inner, LineSide::New);
                    let selection_bg = app.theme.bg_highlight;
                    for idx in indices {
                        let rows: Vec<_> = app
                            .diff_row_to_annotation
                            .iter()
                            .enumerate()
                            .filter(|(_, annotation)| **annotation == idx)
                            .collect();
                        assert!(!rows.is_empty(), "both selected lines must be visible");
                        for (row, _) in rows {
                            let y = inner.y + row as u16;
                            assert_eq!(
                                buffer[(geom.content_x_start, y)].bg,
                                selection_bg,
                                "{mode:?}, wrap={wrap}"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn should_select_word_wrapped_rows_by_their_drawn_text() {
        for mode in [DiffViewMode::Unified, DiffViewMode::SideBySide] {
            let mut app = make_revision_app(vec![wrapping_diff_file(1)]);
            app.diff_view_mode = mode;
            app.wrap_style = WrapStyle::Gutter;
            app.cursor_line_highlight = false;
            app.set_diff_wrap(true);
            let _ = draw_diff(&mut app);
            let inner = app.diff_inner_area.unwrap();
            let geom = app.pane_geometry(inner, LineSide::New);
            let width = geom.content_width;
            let content = format!("{} {} ccccc", "a".repeat(width - 3), "b".repeat(width - 2));
            let total = content.chars().count();
            app.diff_files[0].hunks[0].lines[0].content = content;
            app.rebuild_annotations();
            let _ = draw_diff(&mut app);
            let annotation_idx = app
                .line_annotations
                .iter()
                .position(|annotation| {
                    matches!(
                        annotation,
                        AnnotatedLine::DiffLine { .. } | AnnotatedLine::SideBySideLine { .. }
                    )
                })
                .unwrap();
            let rows: Vec<u16> = app
                .diff_row_to_annotation
                .iter()
                .enumerate()
                .filter(|&(_, &idx)| idx == annotation_idx)
                .map(|(row, _)| inner.y + row as u16)
                .collect();
            assert_eq!(rows.len(), 3, "{mode:?}");

            // Rows hold "a… ", "b… " and "ccccc", so each starts after the
            // previous row's text rather than at a multiple of the width.
            let row_starts: Vec<usize> = rows
                .iter()
                .map(|&y| {
                    app.cell_to_sel_point(geom.content_x_start, y)
                        .unwrap()
                        .char_offset
                })
                .collect();
            assert_eq!(row_starts, [0, width - 2, 2 * width - 3], "{mode:?}");

            let point = |char_offset| SelPoint {
                annotation_idx,
                char_offset,
                side: LineSide::New,
            };
            app.visual_selection = Some(VisualSelection {
                anchor: point(0),
                head: point(total),
            });
            let buffer = draw_diff(&mut app);
            let selected = |col: usize, y: u16| {
                buffer[(geom.content_x_start + col as u16, y)].bg == app.theme.bg_highlight
            };
            assert!(selected(width - 3, rows[0]), "{mode:?}");
            assert!(!selected(width - 2, rows[0]), "{mode:?}");
            assert!(selected(4, rows[2]), "{mode:?}");
        }
    }

    #[test]
    fn should_select_wide_chars_by_the_cells_they_are_drawn_in() {
        for mode in [DiffViewMode::Unified, DiffViewMode::SideBySide] {
            for wrap in [true, false] {
                let case = format!("{mode:?} wrap={wrap}");
                let mut app = make_revision_app(vec![wrapping_diff_file(1)]);
                app.diff_view_mode = mode;
                app.wrap_style = WrapStyle::Gutter;
                app.cursor_line_highlight = false;
                app.set_diff_wrap(wrap);
                let _ = draw_diff(&mut app);
                let inner = app.diff_inner_area.unwrap();
                let geom = app.pane_geometry(inner, LineSide::New);
                // Each row holds `per_row` two-cell chars.
                let per_row = geom.content_width / 2;
                let row_count = if wrap { 2 } else { 1 };
                let content = "中".repeat(per_row * row_count);
                let total = content.chars().count();
                app.diff_files[0].hunks[0].lines[0].content = content;
                app.rebuild_annotations();
                let _ = draw_diff(&mut app);
                let annotation_idx = app
                    .line_annotations
                    .iter()
                    .position(|annotation| {
                        matches!(
                            annotation,
                            AnnotatedLine::DiffLine { .. } | AnnotatedLine::SideBySideLine { .. }
                        )
                    })
                    .unwrap();
                let rows: Vec<u16> = app
                    .diff_row_to_annotation
                    .iter()
                    .enumerate()
                    .filter(|&(_, &idx)| idx == annotation_idx)
                    .map(|(row, _)| inner.y + row as u16)
                    .collect();
                assert_eq!(rows.len(), row_count, "{case}");

                // Both cells of a wide char map to that char.
                for (row_idx, &y) in rows.iter().enumerate() {
                    for col in 0..2 * per_row {
                        let x = geom.content_x_start + col as u16;
                        let offset = app.cell_to_sel_point(x, y).unwrap().char_offset;
                        assert_eq!(offset, row_idx * per_row + col / 2, "{case} col {col}");
                    }
                }

                let point = |char_offset| SelPoint {
                    annotation_idx,
                    char_offset,
                    side: LineSide::New,
                };
                app.visual_selection = Some(VisualSelection {
                    anchor: point(0),
                    head: point(total),
                });
                // A wide char's style lives on its first cell; the terminal
                // never receives the cell it covers.
                let buffer = draw_diff(&mut app);
                let selected = |col: usize, y: u16| {
                    buffer[(geom.content_x_start + col as u16, y)].bg == app.theme.bg_highlight
                };
                for &y in &rows {
                    assert!(
                        (0..per_row).all(|k| selected(2 * k, y)),
                        "{case}: row {y} is not fully selected"
                    );
                }

                app.visual_selection = Some(VisualSelection {
                    anchor: point(1),
                    head: point(2),
                });
                let buffer = draw_diff(&mut app);
                let selected = |k: usize| {
                    buffer[(geom.content_x_start + 2 * k as u16, rows[0])].bg
                        == app.theme.bg_highlight
                };
                assert_eq!(
                    (0..3).map(selected).collect::<Vec<_>>(),
                    [false, true, false],
                    "{case}"
                );
            }
        }
    }

    #[test]
    fn should_show_comment_input_at_eof_when_lines_wrap() {
        let mut app = make_revision_app(vec![wrapping_diff_file(40)]);
        app.diff_state.wrap_lines = true;
        let _ = draw_unified_diff(&mut app);
        app.jump_to_bottom();
        app.enter_comment_mode(false, Some((40, LineSide::New)));
        let buffer = draw_unified_diff(&mut app);
        let body = body_text(&buffer);
        assert!(
            body.contains("Type your comment..."),
            "expected the comment input box to be visible in:\n{body}"
        );
    }

    #[test]
    fn should_render_commit_message_without_line_numbers_in_unified() {
        let mut app = make_revision_app(vec![commit_message_file(
            "COMMITMSG summary\n\nsecond body line",
        )]);
        let buf = draw_unified_diff(&mut app);

        let mut checked = 0;
        for y in 0..buf.area.height {
            let cells: Vec<String> = (0..buf.area.width)
                .map(|x| buf[(x, y)].symbol().to_string())
                .collect();
            let row: String = cells.concat();
            let Some(byte_col) = row
                .find("COMMITMSG")
                .or_else(|| row.find("second body line"))
            else {
                continue;
            };
            checked += 1;
            // No line-number gutter: nothing but whitespace precedes the text.
            let col = row[..byte_col].chars().count();
            let gutter: String = cells[..col].concat();
            assert!(
                gutter.chars().all(|c| c.is_whitespace() || c == '│'),
                "commit message row {y} should have no line number, got gutter {gutter:?}"
            );
        }
        assert_eq!(
            checked, 2,
            "expected both message body lines to render, got {checked}"
        );
    }

    #[test]
    fn should_render_unresolved_remote_comment_inline_in_unified_diff() {
        // given a PR app with one unresolved remote thread anchored on
        // the addition line
        let mut app = make_pr_app();
        app.forge_review_threads = vec![thread("t1", "alice", "looks good?", 2, false, false)];
        app.rebuild_annotations();
        let buffer = draw(&mut app);
        // then — the badge appears somewhere in the rendered frame
        let body = body_text(&buffer);
        assert!(
            body.contains("[github @alice]"),
            "expected [github @alice] badge in:\n{body}"
        );
        assert!(
            body.contains("looks good?"),
            "expected remote comment body in:\n{body}"
        );
    }

    #[test]
    fn should_render_remote_comment_outside_hunks_under_file_header_in_unified_diff() {
        // given a thread on line 40 while the only hunk covers lines 1-2 (#823)
        let mut app = make_pr_app();
        app.forge_review_threads = vec![thread("t1", "alice", "far away", 40, false, false)];
        app.rebuild_annotations();
        // then the thread renders, labelled with its line, below the header
        let body = body_text(&draw(&mut app));
        assert_eq!(body.matches("far away").count(), 1, "in:\n{body}");
        assert!(body.contains("L40"), "expected L40 label in:\n{body}");
        let header = body.find("src/lib.rs").expect("file header");
        let hunk = body.find("@@ -1,1 +1,2 @@").expect("hunk header");
        let comment = body.find("far away").unwrap();
        assert!(header < comment && comment < hunk, "in:\n{body}");
    }

    // Revision diffs with `wrap = true` render the file-header rule without a
    // cursor gutter. The right-edge fill overlay must measure that exact row:
    // treating it like guttered diff content truncated `README.md [M]` to
    // `README` in `tuicr -r HEAD`.
    #[test]
    fn should_render_full_file_header_for_revision_diff() {
        let mut app = make_revision_app(vec![header_only_diff_file_at("README.md")]);
        app.diff_state.wrap_lines = true;

        let body = body_text(&draw_unified_diff(&mut app));

        assert!(
            body.contains("═══ README.md [M] "),
            "expected full README.md file header in:\n{body}"
        );
    }

    fn single_file_view_on_first_of(paths: &[&str]) -> App {
        let mut app =
            make_revision_app(paths.iter().map(|p| header_only_diff_file_at(p)).collect());
        app.is_single_file_view = true;
        app.diff_state.current_file_idx = 0;
        app.rebuild_annotations();
        app
    }

    #[test]
    fn should_hint_down_into_next_file_when_key_releases_are_reported() {
        // given single-file view on the first file, where j walks on after a release
        let mut app = single_file_view_on_first_of(&["a.rs", "b.rs"]);
        app.supports_keyboard_enhancement = true;
        // when
        let body = body_text(&draw_unified_diff(&mut app));
        // then
        assert!(
            body.contains("\u{2193}  b.rs"),
            "expected the next-file hint to name Down in:\n{body}"
        );
    }

    #[test]
    fn should_hint_next_file_key_when_key_releases_are_not_reported() {
        // given single-file view on the first file, where j stops at the edge
        let mut app = single_file_view_on_first_of(&["a.rs", "b.rs"]);
        app.supports_keyboard_enhancement = false;
        // when
        let body = body_text(&draw_unified_diff(&mut app));
        // then
        assert!(
            body.contains("}  b.rs"),
            "expected the next-file hint to name }} in:\n{body}"
        );
        assert!(
            !body.contains('\u{2193}'),
            "expected no Down hint in:\n{body}"
        );
    }

    #[test]
    fn should_skip_filtered_out_file_in_single_file_next_hint() {
        let mut app = single_file_view_on_first_of(&[
            "a.rs",
            "very_long_filtered_out_path_that_would_wrap.rs",
            "c.rs",
        ]);
        app.supports_keyboard_enhancement = false;
        app.begin_file_tree_prompt(crate::app::FileTreePrompt::Exclude);
        app.file_tree_prompt_insert_str("filtered_out");
        app.commit_file_tree_prompt();
        app.diff_state.wrap_lines = true;
        app.diff_state.viewport_width = 20;

        let body = body_text(&draw_unified_diff(&mut app));
        assert!(
            body.contains("}  c.rs"),
            "expected next-file hint to skip filtered file and name c.rs in:\n{body}"
        );
        assert!(
            !body.contains("filtered_out"),
            "expected filtered-out file not to appear in next-file hint:\n{body}"
        );
        let spacing_idx = app
            .line_annotations
            .iter()
            .position(|a| matches!(a, AnnotatedLine::Spacing))
            .expect("spacing annotation");
        assert_eq!(
            crate::ui::row_height::annotation_row_height(&app, spacing_idx),
            1,
            "row_height should measure the visible c.rs hint, not the long filtered-out path"
        );
    }

    #[test]
    fn should_omit_single_file_next_hint_when_remaining_files_are_filtered_out() {
        let mut app = single_file_view_on_first_of(&[
            "a.rs",
            "very_long_filtered_out_path_that_would_wrap.rs",
        ]);
        app.supports_keyboard_enhancement = false;
        app.begin_file_tree_prompt(crate::app::FileTreePrompt::Exclude);
        app.file_tree_prompt_insert_str("filtered_out");
        app.commit_file_tree_prompt();
        app.diff_state.wrap_lines = true;
        app.diff_state.viewport_width = 20;

        let body = body_text(&draw_unified_diff(&mut app));
        assert!(
            !body.contains("filtered_out"),
            "expected no next-file hint when all later files are filtered out:\n{body}"
        );
        assert!(
            !body.contains("}  "),
            "expected no next-file key hint on the last visible file:\n{body}"
        );
        let spacing_idx = app
            .line_annotations
            .iter()
            .position(|a| matches!(a, AnnotatedLine::Spacing))
            .expect("spacing annotation");
        assert_eq!(
            crate::ui::row_height::annotation_row_height(&app, spacing_idx),
            1,
            "row_height should measure a blank indicator when no later file passes the filter"
        );
    }

    #[test]
    fn empty_review_placeholder_does_not_overwrite_review_comments_or_comment_editor() {
        let mut app = make_revision_app(Vec::new());
        app.diff_source = DiffSource::Staged;
        app.rebuild_annotations();

        // Truly empty staged review renders the placeholder.
        let empty = body_text(&draw(&mut app));
        assert!(
            empty.contains("No staged changes"),
            "expected placeholder on empty staged review:\n{empty}"
        );

        // Opening the review-level comment editor suppresses the placeholder.
        app.input_mode = InputMode::Comment;
        app.comment_is_review_level = true;
        let editing = body_text(&draw(&mut app));
        assert!(
            !editing.contains("No staged changes"),
            "placeholder should not overwrite open comment editor:\n{editing}"
        );

        // Persisted review-level comments suppress the placeholder even in Normal mode.
        app.input_mode = InputMode::Normal;
        app.comment_is_review_level = false;
        app.session.review_comments.push(crate::model::Comment::new(
            "overall note".to_string(),
            crate::model::CommentType::None,
            None,
        ));
        app.rebuild_annotations();
        let with_comment = body_text(&draw(&mut app));
        assert!(
            with_comment.contains("overall note"),
            "expected review-level comment to remain visible:\n{with_comment}"
        );
        assert!(
            !with_comment.contains("No staged changes"),
            "placeholder should not overwrite review-level comments:\n{with_comment}"
        );
    }

    #[test]
    fn should_render_resolved_remote_comment_only_under_comments_all() {
        // given a PR app with one resolved remote thread
        let mut app = make_pr_app();
        app.forge_review_threads = vec![thread(
            "t1", "alice", "old note", 2, /* resolved */ true, false,
        )];
        // default Unresolved visibility — should not render
        app.rebuild_annotations();
        let before = body_text(&draw(&mut app));
        assert!(
            !before.contains("[github @alice"),
            "resolved thread leaked under Unresolved:\n{before}"
        );

        // when — flip to All
        assert!(app.set_remote_comments_visibility(PrCommentsVisibility::All));
        // then — the resolved badge appears with the "resolved" marker
        let after = body_text(&draw(&mut app));
        assert!(
            after.contains("[github @alice resolved]"),
            "expected resolved badge in:\n{after}"
        );
    }

    #[test]
    fn should_hide_all_remote_comments_when_comments_hide() {
        // given
        let mut app = make_pr_app();
        app.forge_review_threads = vec![thread("t1", "alice", "blocker", 2, false, false)];
        app.rebuild_annotations();
        // sanity: visible by default
        let before = body_text(&draw(&mut app));
        assert!(before.contains("[github @alice]"));

        assert!(app.set_remote_comments_visibility(PrCommentsVisibility::Hide));
        // then
        let after = body_text(&draw(&mut app));
        assert!(
            !after.contains("[github @alice"),
            "comment leaked under Hide:\n{after}"
        );
    }

    #[test]
    fn should_render_outdated_marker_for_outdated_thread_under_all() {
        // given
        let mut app = make_pr_app();
        app.forge_review_threads = vec![thread(
            "t1",
            "bob",
            "stale anchor",
            2,
            false,
            /* outdated */ true,
        )];
        // when — switch to all so the outdated thread is visible
        app.set_remote_comments_visibility(PrCommentsVisibility::All);
        let body = body_text(&draw(&mut app));
        // then
        assert!(
            body.contains("[github @bob outdated]"),
            "expected outdated badge in:\n{body}"
        );
    }

    #[test]
    fn should_render_review_level_remote_thread_in_review_comments_section() {
        // given — a review-level thread (line: None, path: "") as produced by
        // GitLab individual_note: true discussions
        let mut app = make_pr_app();
        app.forge_review_threads = vec![RemoteReviewThread {
            id: "rv1".to_string(),
            path: String::new(),
            line: None,
            side: RemoteCommentSide::Right,
            is_resolved: false,
            is_outdated: false,
            comments: vec![RemoteReviewComment {
                id: "rv1-root".to_string(),
                author: Some("carol".to_string()),
                body: "overall this looks fine".to_string(),
                ..Default::default()
            }],
        }];
        app.rebuild_annotations();
        let buffer = draw(&mut app);
        let body = body_text(&buffer);
        // then — the badge and body appear in the rendered frame
        assert!(
            body.contains("carol"),
            "expected author in review comments:\n{body}"
        );
        assert!(
            body.contains("overall this looks fine"),
            "expected body in review comments:\n{body}"
        );
    }

    #[test]
    fn should_not_render_review_level_thread_when_comments_hidden() {
        let mut app = make_pr_app();
        app.forge_review_threads = vec![RemoteReviewThread {
            id: "rv1".to_string(),
            path: String::new(),
            line: None,
            side: RemoteCommentSide::Right,
            is_resolved: false,
            is_outdated: false,
            comments: vec![RemoteReviewComment {
                id: "rv1-root".to_string(),
                author: Some("carol".to_string()),
                body: "should be hidden".to_string(),
                ..Default::default()
            }],
        }];
        app.set_remote_comments_visibility(PrCommentsVisibility::Hide);
        let buffer = draw(&mut app);
        let body = body_text(&buffer);
        assert!(
            !body.contains("should be hidden"),
            "review-level thread leaked under Hide:\n{body}"
        );
    }

    #[test]
    fn should_wrap_long_line_in_unified_view_when_wrap_enabled() {
        let marker = "TAIL_MARKER_END";
        let long = format!("{}{}", "x".repeat(180), marker);
        let hunk = DiffHunk {
            header: "@@ -0,0 +1,1 @@".to_string(),
            lines: vec![DiffLine {
                origin: LineOrigin::Addition,
                content: long,
                old_lineno: None,
                new_lineno: Some(1),
                raw_content: None,
                highlighted_spans: None,
                stage: None,
            }],
            old_start: 0,
            old_count: 0,
            new_start: 1,
            new_count: 1,
        };
        let hunks = vec![hunk];
        let content_hash = DiffFile::compute_content_hash(&hunks);
        let file = DiffFile {
            is_unavailable: false,
            old_path: Some(PathBuf::from("src/lib.rs")),
            new_path: Some(PathBuf::from("src/lib.rs")),
            status: FileStatus::Modified,
            hunks,
            is_binary: false,
            is_too_large: false,
            is_commit_message: false,
            content_hash,
        };
        let mut app = make_revision_app(vec![file]);

        // With wrap disabled, the tail marker past column 80 is clipped off.
        app.set_diff_wrap(false);
        app.rebuild_annotations();
        let mut terminal = Terminal::new(TestBackend::new(80, 20)).unwrap();
        terminal
            .draw(|frame| super::render_unified_diff(frame, &mut app, Rect::new(0, 0, 80, 20)))
            .expect("draw without wrap");
        let unwrapped_body = body_text(terminal.backend().buffer());
        assert!(
            !unwrapped_body.contains(marker),
            "tail marker should be clipped when wrap is disabled:\n{unwrapped_body}"
        );

        // With wrap enabled, the long line wraps across multiple rows and the
        // distinct tail marker becomes visible.
        app.set_diff_wrap(true);
        app.rebuild_annotations();
        let mut terminal = Terminal::new(TestBackend::new(80, 20)).unwrap();
        terminal
            .draw(|frame| super::render_unified_diff(frame, &mut app, Rect::new(0, 0, 80, 20)))
            .expect("draw with wrap");
        let wrapped_body = body_text(terminal.backend().buffer());
        assert!(
            wrapped_body.contains(marker),
            "tail marker of wrapped long line should appear in body:\n{wrapped_body}"
        );
        let content_rows = wrapped_body
            .lines()
            .filter(|row| row.contains("xxxx") || row.contains(marker))
            .count();
        assert!(
            content_rows >= 3,
            "195-char line in 80-col viewport should wrap onto at least 3 rows, got {content_rows}:\n{wrapped_body}"
        );
        assert_eq!(app.diff_state.visible_line_count, 4);
    }

    /// Comment boxes outside the viewport are replaced with blank placeholder
    /// rows instead of being formatted. The rows still have to be there, and in
    /// the right number, or every row below the comment would shift — so this
    /// also scrolls to the row `line_annotations` assigned the comment and
    /// expects the box to be there.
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

        let mut app = make_revision_app(vec![file]);
        app.session
            .get_file_mut(&path)
            .expect("file registered in session")
            .add_line_comment(
                100,
                Comment::new(NEEDLE.to_string(), CommentType::from_id("note"), None),
            );
        app.rebuild_annotations();

        // Top of the file: the comment is ~100 rows below a 12-row viewport.
        let buffer = draw_unified_diff(&mut app);
        let body = body_text(&buffer);
        assert!(
            !body.contains(NEEDLE),
            "off-screen comment should not be visible:\n{body}"
        );
        assert!(
            body.contains("line 1"),
            "diff content should still render:\n{body}"
        );

        // Scroll to the row the annotation builder says the comment occupies.
        // If the culled box had emitted the wrong number of placeholder rows,
        // this index would point somewhere else and the body would not appear.
        let comment_row = app
            .line_annotations
            .iter()
            .position(|a| matches!(a, AnnotatedLine::LineComment { .. }))
            .expect("comment annotated in the document");
        app.diff_state.scroll_offset = comment_row;
        app.diff_state.cursor_line = comment_row;

        let buffer = draw_unified_diff(&mut app);
        let body = body_text(&buffer);
        assert!(
            body.contains(NEEDLE),
            "comment scrolled into view should render at its annotated row:\n{body}"
        );
    }

    #[test]
    fn should_reach_last_line_scrolling_down_through_wrapped_content() {
        // Many long lines that wrap to several visual rows each, so far fewer
        // logical lines fit per screen than the viewport height. This is
        // what makes `visible_line_count` (wrap-aware) diverge sharply from
        // `viewport_height`. A short, uniquely-named last line lets us detect
        // whether repeated `j` ever scrolls it into view.
        let long: String = "x".repeat(200);
        let mut lines: Vec<DiffLine> = (0..30)
            .map(|i| DiffLine {
                origin: LineOrigin::Addition,
                content: long.clone(),
                old_lineno: None,
                new_lineno: Some(i + 1),
                raw_content: None,
                highlighted_spans: None,
                stage: None,
            })
            .collect();
        lines.push(DiffLine {
            origin: LineOrigin::Addition,
            content: "LASTLINEMARKER".to_string(),
            old_lineno: None,
            new_lineno: Some(31),
            raw_content: None,
            highlighted_spans: None,
            stage: None,
        });
        let hunk = DiffHunk {
            header: "@@ -0,0 +1,31 @@".to_string(),
            lines,
            old_start: 0,
            old_count: 0,
            new_start: 1,
            new_count: 31,
        };
        let hunks = vec![hunk];
        let content_hash = DiffFile::compute_content_hash(&hunks);
        let file = DiffFile {
            is_unavailable: false,
            old_path: Some(PathBuf::from("src/lib.rs")),
            new_path: Some(PathBuf::from("src/lib.rs")),
            status: FileStatus::Modified,
            hunks,
            is_binary: false,
            is_too_large: false,
            is_commit_message: false,
            content_hash,
        };
        let mut app = make_revision_app(vec![file]);
        app.set_diff_wrap(true);
        app.rebuild_annotations();

        let backend = TestBackend::new(80, 20);
        let mut terminal = Terminal::new(backend).unwrap();

        // Drive `j` one keypress at a time, re-rendering between presses so
        // `visible_line_count` is refreshed the way it would be in the real
        // render loop. Far more presses than there are logical lines, so a
        // working implementation has ample opportunity to reach the end.
        let max_presses = app.total_lines() * 3;
        for _ in 0..max_presses {
            terminal
                .draw(|frame| super::render_unified_diff(frame, &mut app, Rect::new(0, 0, 80, 20)))
                .expect("draw");
            app.cursor_down(1);
        }
        terminal
            .draw(|frame| super::render_unified_diff(frame, &mut app, Rect::new(0, 0, 80, 20)))
            .expect("draw");
        let body = body_text(terminal.backend().buffer());

        assert_eq!(
            app.diff_state.cursor_line,
            app.max_cursor_line(),
            "cursor should saturate at the last navigable line"
        );
        assert!(
            body.contains("LASTLINEMARKER"),
            "scrolling down should eventually reveal the last line; view got stuck:\n{body}"
        );
    }

    #[test]
    fn should_extend_comment_bar_over_wrapped_rows_when_wrap_enabled() {
        use crate::model::{Comment, CommentType};

        let long: String = "x".repeat(200);
        let hunk = DiffHunk {
            header: "@@ -0,0 +1,1 @@".to_string(),
            lines: vec![DiffLine {
                origin: LineOrigin::Addition,
                content: long.clone(),
                old_lineno: None,
                new_lineno: Some(1),
                raw_content: None,
                highlighted_spans: None,
                stage: None,
            }],
            old_start: 0,
            old_count: 0,
            new_start: 1,
            new_count: 1,
        };
        let hunks = vec![hunk];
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
        let mut app = make_revision_app(vec![file]);
        app.set_diff_wrap(true);
        // Gutter-wrap preserves the gutter column on wrapped continuation
        // rows, so the bar can safely extend across them without overwriting
        // the source text (flow-wrap's continuations start at column 0 and
        // stamping there would clobber content — see `s09-...` findings).
        app.wrap_style = WrapStyle::Gutter;

        let file_review = app
            .session
            .get_file_mut(&path)
            .expect("file registered in session");
        file_review.add_line_comment(
            1,
            Comment::new(
                "needs a rename".to_string(),
                CommentType::from_id("note"),
                None,
            ),
        );
        app.rebuild_annotations();

        let backend = TestBackend::new(80, 20);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| super::render_unified_diff(frame, &mut app, Rect::new(0, 0, 80, 20)))
            .expect("draw");
        let buffer = terminal.backend().buffer();

        let mut cap: Option<(u16, u16)> = None;
        let mut cap_count = 0;
        for y in 0..buffer.area.height {
            for x in 0..buffer.area.width {
                if buffer[(x, y)].symbol() == "╭" {
                    cap = Some((x, y));
                    cap_count += 1;
                }
            }
        }
        assert_eq!(
            cap_count, 1,
            "expected exactly one ╭ cap in the gutter, got {cap_count}"
        );
        let (bar_x, cap_y) = cap.unwrap();

        let mut box_top_y: Option<u16> = None;
        for y in (cap_y + 1)..buffer.area.height {
            if buffer[(bar_x, y)].symbol() == "├" {
                box_top_y = Some(y);
                break;
            }
        }
        let box_top_y = box_top_y.expect("expected ├ box top below the ╭ cap");
        assert!(
            box_top_y > cap_y + 1,
            "test needs at least one row between cap and box top; cap_y={cap_y} box_top_y={box_top_y}"
        );

        for y in (cap_y + 1)..box_top_y {
            let glyph = buffer[(bar_x, y)].symbol();
            assert_eq!(
                glyph, "│",
                "expected │ at ({bar_x},{y}) between cap ({cap_y}) and box top ({box_top_y}), got {glyph:?}"
            );
        }
    }

    #[test]
    fn should_not_overwrite_wrapped_source_text_in_flow_wrap_mode() {
        use crate::model::{Comment, CommentType};

        // Flow-wrap wraps the row from column 0, so the gutter does NOT
        // appear on continuation rows. The comment-box bar must leave those
        // continuation cells alone instead of stamping `│` onto source text.
        let long: String = "x".repeat(200);
        let hunk = DiffHunk {
            header: "@@ -0,0 +1,1 @@".to_string(),
            lines: vec![DiffLine {
                origin: LineOrigin::Addition,
                content: long.clone(),
                old_lineno: None,
                new_lineno: Some(1),
                raw_content: None,
                highlighted_spans: None,
                stage: None,
            }],
            old_start: 0,
            old_count: 0,
            new_start: 1,
            new_count: 1,
        };
        let hunks = vec![hunk];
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
        let mut app = make_revision_app(vec![file]);
        app.set_diff_wrap(true);
        // Default wrap_style is Flow.
        let file_review = app
            .session
            .get_file_mut(&path)
            .expect("file registered in session");
        file_review.add_line_comment(
            1,
            Comment::new(
                "needs a rename".to_string(),
                CommentType::from_id("note"),
                None,
            ),
        );
        app.rebuild_annotations();

        let backend = TestBackend::new(80, 20);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| super::render_unified_diff(frame, &mut app, Rect::new(0, 0, 80, 20)))
            .expect("draw");
        let buffer = terminal.backend().buffer();

        let mut cap: Option<(u16, u16)> = None;
        for y in 0..buffer.area.height {
            for x in 0..buffer.area.width {
                if buffer[(x, y)].symbol() == "╭" {
                    cap = Some((x, y));
                }
            }
        }
        let (bar_x, cap_y) = cap.expect("expected one ╭ cap");

        // Continuation rows of the long addition sit between cap and box top,
        // and their content fills the whole row with `x`. The cell under the
        // bar column on those rows must remain `x`, not get rewritten to `│`.
        let box_top_y = (cap_y + 1..buffer.area.height)
            .find(|&y| buffer[(bar_x, y)].symbol() == "├")
            .expect("expected ├ box top");
        let mut continuation_rows_with_x = 0;
        for y in (cap_y + 1)..box_top_y {
            if buffer[(bar_x, y)].symbol() == "x" {
                continuation_rows_with_x += 1;
            }
        }
        assert!(
            continuation_rows_with_x > 0,
            "flow-wrap continuation rows must preserve their source text under the bar column (found zero `x`s)"
        );
    }

    #[test]
    fn addition_line_background_reflects_live_theme_not_a_stale_cached_span() {
        use ratatui::style::{Color, Style};

        fn find_text_cell(buffer: &Buffer, needle: &str) -> (u16, u16) {
            for y in buffer.area.y..buffer.area.y + buffer.area.height {
                for x in buffer.area.x..buffer.area.x + buffer.area.width {
                    if buffer[(x, y)].symbol() == &needle[..1] {
                        let matches = needle.chars().enumerate().all(|(offset, ch)| {
                            buffer[(x + offset as u16, y)].symbol() == ch.to_string()
                        });
                        if matches {
                            return (x, y);
                        }
                    }
                }
            }
            panic!("could not find {needle:?} in rendered buffer");
        }

        // Marker background baked into `highlighted_spans`, standing in for
        // "highlighted under whatever theme was active when the diff was
        // loaded." No real syntax highlighter produces this exact color.
        let marker_bg = Color::Rgb(1, 2, 3);
        let lines = vec![DiffLine {
            origin: LineOrigin::Addition,
            content: "added".to_string(),
            old_lineno: None,
            new_lineno: Some(1),
            raw_content: None,
            highlighted_spans: Some(vec![(
                Style::default().fg(Color::White).bg(marker_bg),
                "added".to_string(),
            )]),
            stage: None,
        }];
        let hunk = DiffHunk {
            header: "@@ -0,0 +1,1 @@".to_string(),
            lines,
            old_start: 1,
            old_count: 0,
            new_start: 1,
            new_count: 1,
        };
        let hunks = vec![hunk];
        let content_hash = DiffFile::compute_content_hash(&hunks);
        let diff_file = DiffFile {
            is_unavailable: false,
            old_path: None,
            new_path: Some(PathBuf::from("src/lib.rs")),
            status: FileStatus::Added,
            hunks,
            is_binary: false,
            is_too_large: false,
            is_commit_message: false,
            content_hash,
        };

        let mut app = make_revision_app(vec![diff_file]);
        let expected_bg = app.theme.syntax_add_bg;
        assert_ne!(
            expected_bg, marker_bg,
            "test needs the live theme's bg to differ from the stale marker"
        );

        let buffer = draw_unified_diff(&mut app);
        let (x, y) = find_text_cell(&buffer, "added");

        assert_eq!(
            buffer[(x, y)].bg,
            expected_bg,
            "rendered addition-line background must come from the live theme, \
             not the cached span's baked-in color"
        );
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

    fn screen_rows(buffer: &Buffer) -> Vec<String> {
        (0..buffer.area.height)
            .map(|y| {
                (0..buffer.area.width)
                    .map(|x| buffer[(x, y)].symbol().to_string())
                    .collect()
            })
            .collect()
    }

    #[test]
    fn should_draw_stage_markers_beside_line_numbers() {
        let mut file = relative_numbering_file();
        for line in &mut file.hunks[0].lines {
            line.stage = match line.origin {
                LineOrigin::Deletion => Some(StageState::Staged),
                LineOrigin::Addition => Some(StageState::Unstaged),
                LineOrigin::Context => None,
            };
        }
        let mut app = make_revision_app(vec![file]);
        let rows = screen_rows(&draw_unified_diff(&mut app));
        let row = |word: &str| rows.iter().find(|r| r.contains(word)).unwrap().clone();
        assert!(
            row("charlie").contains("42●▌ charlie"),
            "{:?}",
            row("charlie")
        );
        assert!(row("delta").contains("52○▌ delta"), "{:?}", row("delta"));
        assert!(row("alpha").contains("50   alpha"), "{:?}", row("alpha"));
    }

    #[test]
    fn should_leave_the_stage_cell_blank_without_marks() {
        let mut app = make_revision_app(vec![relative_numbering_file()]);
        let rows = screen_rows(&draw_unified_diff(&mut app));
        let row = rows.iter().find(|r| r.contains("charlie")).unwrap();
        assert!(row.contains("42 ▌ charlie"), "{row:?}");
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

    fn row_text(buffer: &Buffer, y: u16) -> String {
        (0..buffer.area.width)
            .map(|x| buffer[(x, y)].symbol().to_string())
            .collect()
    }

    #[test]
    fn minimal_ui_drops_chrome_and_keeps_the_diff() {
        use ratatui::style::{Color, Style};

        let mut app = make_revision_app(vec![sample_diff_file()]);
        let highlight = Color::Rgb(9, 8, 7);
        app.diff_files[0].hunks[0].lines[1].highlighted_spans =
            Some(vec![(Style::default().fg(highlight), "second".to_string())]);
        let path = app.diff_files[0].display_path().clone();
        app.session.review_comments.push(crate::model::Comment::new(
            "review note stays".to_string(),
            crate::model::CommentType::from_id("note"),
            None,
        ));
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
        app.rebuild_annotations();

        let buffer = draw(&mut app);
        assert!(row_text(&buffer, 0).contains("tuicr"));
        assert!(row_text(&buffer, buffer.area.height - 1).contains("NORMAL"));
        let diff = app.diff_area.unwrap();
        let inner = app.diff_inner_area.unwrap();
        assert_eq!(inner.y, diff.y + 1, "the diff frame should inset the body");

        app.minimal_ui = true;
        app.apply_minimal_ui_start();
        app.rebuild_annotations();
        assert!(!app.is_cursor_in_overview());
        assert_eq!(app.current_file_path(), Some(&path));

        let buffer = draw(&mut app);
        let text = body_text(&buffer);
        assert!(
            !row_text(&buffer, 0).contains("tuicr"),
            "minimal mode has no brand header:\n{text}"
        );
        assert!(
            !row_text(&buffer, buffer.area.height - 1).contains("NORMAL"),
            "idle minimal mode has no footer:\n{text}"
        );
        assert!(!text.contains("Overview"), "{text}");
        assert!(text.contains("src/lib.rs"), "{text}");
        assert!(text.contains("@@"), "{text}");
        assert!(text.contains("line note stays"), "{text}");
        assert!(text.contains("Files"), "{text}");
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

        // Review-level rows are still rendered; the opening scroll just
        // starts below them.
        app.diff_state.scroll_offset = 0;
        let text = body_text(&draw(&mut app));
        assert!(text.contains("review note stays"), "{text}");

        app.show_file_list = false;
        let text = body_text(&draw(&mut app));
        assert!(!text.contains("Files"), "{text}");
        assert!(text.contains("src/lib.rs"), "{text}");

        app.show_file_list = true;
        draw(&mut app);
        let idle_diff_area = app.diff_area;
        app.set_error("reload failed");
        let text = body_text(&draw(&mut app));
        assert!(text.contains("reload failed"), "{text}");
        assert_eq!(
            app.diff_area, idle_diff_area,
            "a message must not shift the diff by a footer row"
        );
        app.message = None;
        app.dirty = true;
        draw(&mut app);
        assert_eq!(app.diff_area, idle_diff_area);
        app.dirty = false;

        app.message = None;
        app.input_mode = InputMode::Command;
        app.command_buffer = "w".to_string();
        let text = body_text(&draw(&mut app));
        assert!(text.contains(":w"), "{text}");

        app.input_mode = InputMode::Search;
        app.search_buffer = "fn".to_string();
        let text = body_text(&draw(&mut app));
        assert!(text.contains("/fn"), "{text}");

        app.input_mode = InputMode::Comment;
        let text = body_text(&draw(&mut app));
        assert!(text.contains("COMMENT"), "{text}");

        app.input_mode = InputMode::Confirm;
        app.pending_confirm = Some(crate::app::ConfirmAction::CopyAndQuit);
        let text = body_text(&draw(&mut app));
        assert!(text.contains("CONFIRM"), "{text}");

        app.input_mode = InputMode::Help;
        app.pending_confirm = None;
        let text = body_text(&draw(&mut app));
        assert!(text.contains("HELP"), "{text}");

        app.input_mode = InputMode::Normal;
        app.dirty = true;
        let text = body_text(&draw(&mut app));
        assert!(text.contains("modified"), "{text}");

        app.dirty = false;
        app.forge_review_threads_loading = true;
        let text = body_text(&draw(&mut app));
        assert!(text.contains("loading remote comments"), "{text}");
    }

    #[test]
    fn should_show_absolute_number_on_cursor_row_with_relative_numbers() {
        let mut app = make_revision_app(vec![relative_numbering_file()]);
        app.relative_line_numbers = true;
        let find = |app: &App, old: Option<u32>, new: Option<u32>| {
            app.line_annotations
                .iter()
                .position(|annotation| {
                    matches!(
                        annotation,
                        AnnotatedLine::DiffLine { old_lineno, new_lineno, .. }
                            if *old_lineno == old && *new_lineno == new
                    )
                })
                .unwrap()
        };
        let alpha = find(&app, Some(40), Some(50));
        let bravo = find(&app, Some(41), Some(51));
        let charlie = find(&app, Some(42), None);
        let delta = find(&app, None, Some(52));

        app.diff_state.cursor_line = bravo;
        let buffer = draw_unified_diff(&mut app);
        assert_eq!(gutter_numbers(&app, &buffer, bravo), vec![51]);
        assert_eq!(gutter_numbers(&app, &buffer, alpha), vec![1]);
        assert_eq!(gutter_numbers(&app, &buffer, charlie), vec![1]);
        assert_eq!(gutter_numbers(&app, &buffer, delta), vec![2]);

        // A deleted line has only an old-side number, as in absolute mode.
        app.diff_state.cursor_line = charlie;
        let buffer = draw_unified_diff(&mut app);
        assert_eq!(gutter_numbers(&app, &buffer, charlie), vec![42]);
        assert_eq!(gutter_numbers(&app, &buffer, bravo), vec![1]);
        assert_eq!(gutter_numbers(&app, &buffer, delta), vec![1]);
    }

    /// The change bar of a syntax-colored line sits on the same background
    /// as the rest of the row, so the row shows one green.
    #[test]
    fn should_paint_a_syntax_colored_row_in_one_background() {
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

        let hunks = vec![DiffHunk {
            header: "@@ -0,0 +1,1 @@".to_string(),
            lines: vec![DiffLine {
                origin: LineOrigin::Addition,
                content: "let total = 14;".to_string(),
                raw_content: None,
                old_lineno: None,
                new_lineno: Some(1),
                highlighted_spans: None,
                stage: None,
            }],
            old_start: 0,
            old_count: 0,
            new_start: 1,
            new_count: 1,
        }];
        let content_hash = DiffFile::compute_content_hash(&hunks);
        let file = DiffFile {
            old_path: None,
            new_path: Some(PathBuf::from("src/lib.rs")),
            status: FileStatus::Added,
            hunks,
            is_binary: false,
            is_too_large: false,
            is_unavailable: false,
            is_commit_message: false,
            content_hash,
        };
        let mut app = make_revision_app(vec![file]);
        app.theme = Theme::catppuccin_macchiato();
        app.rebuild_annotations();
        app.color_visible_hunks(12);

        let buffer = draw_diff(&mut app);

        assert!(
            app.diff_files[0].hunks[0].lines[0]
                .highlighted_spans
                .is_some(),
            "the test needs a syntax-colored line"
        );
        let (text_x, y) = locate(&buffer, "let total");
        let (bar_x, _) = locate(&buffer, "▌");
        for x in bar_x..text_x + 3 {
            assert_eq!(
                buffer[(x, y)].bg,
                app.theme.syntax_add_bg,
                "cell {x} ({:?})",
                buffer[(x, y)].symbol()
            );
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

    fn changed_number_file() -> DiffFile {
        let lines = vec![
            DiffLine {
                origin: LineOrigin::Deletion,
                content: "let total = 17;".to_string(),
                raw_content: None,
                old_lineno: Some(1),
                new_lineno: None,
                highlighted_spans: None,
                stage: None,
            },
            DiffLine {
                origin: LineOrigin::Addition,
                content: "let total = 14;".to_string(),
                raw_content: None,
                old_lineno: None,
                new_lineno: Some(1),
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
            old_path: Some(PathBuf::from("src/lib.rs")),
            new_path: Some(PathBuf::from("src/lib.rs")),
            status: FileStatus::Modified,
            hunks,
            is_binary: false,
            is_too_large: false,
            is_unavailable: false,
            is_commit_message: false,
            content_hash,
        }
    }

    #[test]
    fn should_emphasize_only_the_changed_word_of_a_paired_line_in_unified() {
        let mut app = make_revision_app(vec![changed_number_file()]);
        app.rebuild_annotations();
        app.color_visible_hunks(12);

        let buffer = draw_diff(&mut app);

        for (idx, needle) in [(0, "= 17;"), (1, "= 14;")] {
            let line = &app.diff_files[0].hunks[0].lines[idx];
            let emphasis = word_emphasis_bg(&app, line).expect("rgb theme blends");
            let (x, y) = find_cell(&buffer, needle);
            assert_ne!(buffer[(x, y)].bg, emphasis, "{needle}: `=` is unchanged");
            assert_eq!(
                buffer[(x + 2, y)].bg,
                emphasis,
                "{needle}: the number changed"
            );
            assert_eq!(
                buffer[(x + 3, y)].bg,
                emphasis,
                "{needle}: the number changed"
            );
            assert_ne!(
                buffer[(x + 4, y)].bg,
                emphasis,
                "{needle}: `;` is unchanged"
            );
        }
    }

    #[test]
    fn should_not_emphasize_words_when_word_diff_is_off() {
        let mut app = make_revision_app(vec![changed_number_file()]);
        app.rebuild_annotations();
        app.color_visible_hunks(12);
        app.set_word_diff(false);

        let buffer = draw_diff(&mut app);

        let line = &app.diff_files[0].hunks[0].lines[1];
        let emphasis = word_emphasis_bg(&app, line).expect("rgb theme blends");
        let (x, y) = find_cell(&buffer, "= 14;");
        assert_ne!(buffer[(x + 2, y)].bg, emphasis);
    }
}
