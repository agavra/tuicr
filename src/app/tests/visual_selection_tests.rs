use crate::app::*;

fn p(idx: usize, off: usize) -> SelPoint {
    SelPoint {
        annotation_idx: idx,
        char_offset: off,
        side: LineSide::New,
    }
}

#[test]
fn collapsed_starts_at_point() {
    let sel = VisualSelection::collapsed(p(5, 3));
    assert_eq!(sel.anchor, p(5, 3));
    assert_eq!(sel.head, p(5, 3));
}

#[test]
fn ordered_returns_anchor_head_when_already_in_order() {
    let sel = VisualSelection {
        anchor: p(1, 0),
        head: p(4, 8),
    };
    let (start, end) = sel.ordered();
    assert_eq!(start, p(1, 0));
    assert_eq!(end, p(4, 8));
}

#[test]
fn ordered_swaps_when_head_before_anchor_by_idx() {
    let sel = VisualSelection {
        anchor: p(4, 0),
        head: p(1, 0),
    };
    let (start, end) = sel.ordered();
    assert_eq!(start, p(1, 0));
    assert_eq!(end, p(4, 0));
}

#[test]
fn ordered_breaks_ties_on_idx_by_char_offset() {
    let sel = VisualSelection {
        anchor: p(7, 20),
        head: p(7, 5),
    };
    let (start, end) = sel.ordered();
    assert_eq!(start, p(7, 5));
    assert_eq!(end, p(7, 20));
}

/// With wrap off, a cell of a scrolled line stands for the character drawn in
/// it, for the mouse and for the highlight alike.
#[test]
fn panned_rows_select_the_text_drawn_under_the_mouse() {
    use crate::app::tests::render_perf_tests::{app_with, file};
    use ratatui::{Terminal, backend::TestBackend, buffer::Buffer};

    let draw = |app: &mut App| -> Buffer {
        let mut terminal = Terminal::new(TestBackend::new(60, 12)).unwrap();
        terminal
            .draw(|frame| crate::ui::render(frame, app))
            .unwrap();
        terminal.backend().buffer().clone()
    };
    // Distinct characters, some two cells wide, so a cell names its offset.
    let content: String = ('A'..='z')
        .chain('\u{4e00}'..='\u{4e20}')
        .chain('\u{100}'..='\u{140}')
        .collect();
    let chars: Vec<char> = content.chars().collect();

    for mode in [DiffViewMode::Unified, DiffViewMode::SideBySide] {
        for scroll_x in [0, 3, 6, 7, 20, 61, 62, 90, 400] {
            let mut diff_file = file("a.rs", 1);
            diff_file.hunks[0].lines[0].content = content.clone();
            diff_file.hunks[0].lines[0].highlighted_spans = None;
            let mut app = app_with(vec![diff_file]);
            app.show_file_list = false;
            app.cursor_line_highlight = false;
            app.diff_view_mode = mode;
            app.set_diff_wrap(false);
            app.rebuild_annotations();
            app.diff_state.scroll_x = scroll_x;
            let buffer = draw(&mut app);
            let case = format!("{mode:?} scroll_x={}", app.diff_state.scroll_x);

            let inner = app.diff_inner_area.unwrap();
            let (rel, &idx) = app
                .diff_row_to_annotation
                .iter()
                .enumerate()
                .find(|&(_, &idx)| app.content_for_side(idx, LineSide::New).is_some())
                .unwrap();
            let y = inner.y + rel as u16;
            let geom = app.pane_geometry(inner, LineSide::New);
            let mut seen = Vec::new();
            for x in geom.content_x_start..geom.content_x_end {
                let drawn = buffer[(x, y)].symbol().chars().next().unwrap_or(' ');
                // Blank: past the end, or half of a wide character.
                if drawn == ' ' {
                    continue;
                }
                let point = app.cell_to_sel_point(x, y).unwrap();
                assert_eq!(chars[point.char_offset], drawn, "{case} x={x}");
                seen.push((x, point.char_offset));
            }
            assert!(
                seen.len() > 6,
                "{case}: only {} characters seen",
                seen.len()
            );

            // Skip rows whose first character is cut in half by the pan.
            let first_cell = buffer[(geom.content_x_start, y)].symbol();
            if first_cell == " " {
                continue;
            }
            let (from, to) = (seen[2], seen[6]);
            app.visual_selection = Some(VisualSelection {
                anchor: p(idx, from.1),
                head: p(idx, to.1),
            });
            let buffer = draw(&mut app);
            for &(x, offset) in &seen {
                assert_eq!(
                    buffer[(x, y)].bg == app.theme.bg_highlight,
                    (from.1..to.1).contains(&offset),
                    "{case}: highlight of character {offset} at x={x}"
                );
            }
        }
    }
}
