//! Viewport position, independent of the cursor and reviewed marks.

use std::fmt;

use ratatui::{Frame, layout::Rect, style::Style, widgets::Paragraph};

use crate::app::{AnnotatedLine, App};

#[derive(Debug, PartialEq, Eq)]
pub(super) enum ScrollPosition {
    All,
    Top,
    Bottom,
    Percent(u8),
}

impl ScrollPosition {
    /// `visible` counts fully visible logical rows, not terminal rows. This
    /// keeps a partly drawn wrapped last line from looking like the bottom.
    pub(super) fn new(offset: usize, visible: usize, total: usize) -> Self {
        if total == 0 || (offset == 0 && visible >= total) {
            Self::All
        } else if offset == 0 {
            Self::Top
        } else if offset.saturating_add(visible) >= total {
            Self::Bottom
        } else {
            let percent = (offset as u128 * 100 / (total - visible) as u128) as u8;
            Self::Percent(percent)
        }
    }
}

impl fmt::Display for ScrollPosition {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::All => f.write_str("All"),
            Self::Top => f.write_str("Top"),
            Self::Bottom => f.write_str("Bot"),
            Self::Percent(percent) => write!(f, "{percent:>2}%"),
        }
    }
}

pub(super) fn diff_position(app: &App) -> ScrollPosition {
    let state = &app.diff_state;
    let mut visible = state.visible_line_count.min(state.viewport_height);
    // Navigation retains a minimum of one visible line even if that single
    // wrapped line is taller than the viewport. The ruler needs the actual
    // number of fully visible lines instead.
    if visible == 1
        && crate::ui::row_height::annotation_row_height(app, state.scroll_offset)
            > state.viewport_height
    {
        visible = 0;
    }
    // The final inter-file separator is decoration, not review content; `G`
    // deliberately stops on the preceding row too (`App::max_cursor_line`).
    let trailing_separator = usize::from(matches!(
        app.line_annotations.last(),
        Some(AnnotatedLine::Spacing)
    ));
    let total = app.total_lines().saturating_sub(trailing_separator);
    ScrollPosition::new(state.scroll_offset, visible, total)
}

/// Paint only the ruler's cells, after rendering has settled the scroll offset.
/// Leave corners and an existing left-aligned filter/prompt untouched.
pub(super) fn render_border_position(
    frame: &mut Frame,
    area: Rect,
    position: ScrollPosition,
    style: Style,
    left_width: usize,
) {
    let text = format!(" {position} ");
    let width = text.len();
    let available = usize::from(area.width.saturating_sub(2));
    let gap = usize::from(left_width > 0);
    if area.height < 3 || left_width.saturating_add(gap + width) > available {
        return;
    }
    let label_area = Rect::new(
        area.right() - 1 - width as u16,
        area.bottom() - 1,
        width as u16,
        1,
    );
    frame.render_widget(Paragraph::new(text).style(style), label_area);
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{
        Terminal,
        backend::TestBackend,
        widgets::{Block, Borders},
    };

    #[test]
    fn labels_follow_the_viewport_not_the_cursor() {
        for (offset, visible, total, expected) in [
            (0, 20, 0, "All"),
            (9, 20, 0, "All"),
            (0, 20, 1, "All"),
            (0, 20, 20, "All"),
            (0, 20, 21, "Top"),
            (1, 20, 21, "Bot"),
            (1, 20, 1000, " 0%"),
            (1, 20, 100, " 1%"),
            (3, 0, 100, " 3%"),
            (40, 20, 100, "50%"),
            (79, 20, 100, "98%"),
            (80, 20, 100, "Bot"),
            (99, 20, 100, "Bot"),
            (99, 0, 100, "99%"),
            (100, 0, 100, "Bot"),
            (999_999, 0, 1_000_000, "99%"),
            (1_000_000, 0, 1_000_000, "Bot"),
            (999_999, 20, 1_000_020, "99%"),
            (1_000_000, 20, 1_000_020, "Bot"),
            (0, 0, 1, "Top"),
            (1, 0, 2, "50%"),
            (0, 0, 0, "All"),
            (usize::MAX, 20, 100, "Bot"),
            (usize::MAX / 2, 0, usize::MAX, "49%"),
        ] {
            assert_eq!(
                ScrollPosition::new(offset, visible, total).to_string(),
                expected,
                "offset={offset}, visible={visible}, total={total}",
            );
            assert_eq!(
                ScrollPosition::new(offset, visible, total)
                    .to_string()
                    .len(),
                3
            );
        }
    }

    #[test]
    fn border_position_preserves_content_corners_and_left_footer() {
        let mut terminal = Terminal::new(TestBackend::new(24, 5)).unwrap();
        terminal
            .draw(|frame| {
                let block = Block::default()
                    .borders(Borders::ALL)
                    .title_bottom(" i:src ");
                let area = frame.area();
                let inner = block.inner(area);
                frame.render_widget(block, area);
                frame.render_widget(Paragraph::new("body"), inner);
                render_border_position(frame, area, ScrollPosition::Top, Style::default(), 7);
            })
            .unwrap();
        let buffer = terminal.backend().buffer();
        let bottom: String = (0..24).map(|x| buffer[(x, 4)].symbol()).collect();
        assert_eq!(bottom, "└ i:src ────────── Top ┘");
        assert_eq!(buffer[(1, 1)].symbol(), "b");
    }

    #[test]
    fn tiny_panes_and_long_prompts_keep_their_existing_border() {
        for (width, height, left_width) in [(4, 4, 0), (24, 2, 0), (24, 4, 20)] {
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            terminal
                .draw(|frame| {
                    let area = frame.area();
                    frame.render_widget(Block::default().borders(Borders::ALL), area);
                    render_border_position(
                        frame,
                        area,
                        ScrollPosition::All,
                        Style::default(),
                        left_width,
                    );
                })
                .unwrap();
            let buffer = terminal.backend().buffer();
            assert!(!buffer.content.iter().any(|cell| cell.symbol() == "A"));
            assert_eq!(buffer[(0, height - 1)].symbol(), "└");
            assert_eq!(buffer[(width - 1, height - 1)].symbol(), "┘");
        }
    }
}
