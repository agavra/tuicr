//! Link chooser modal (`InputMode::LinkPicker`), laid out like the file
//! picker (`ui/file_picker.rs`); this module only renders `LinkPickerState`.

use crate::ui::app_layout::centered_rect;
use ratatui::{
    Frame,
    layout::{Alignment, Constraint, Layout},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, List, ListItem, ListState, Paragraph},
};

use crate::app::App;
use crate::ui::styles;

pub fn render_link_picker(frame: &mut Frame, app: &App) {
    let theme = &app.theme;
    let area = centered_rect(70, 50, app.diff_area.unwrap_or(frame.area()));
    frame.render_widget(Clear, area);

    let picker = &app.link_picker;
    let block = Block::default()
        .title(format!(" Open link ({}) ", picker.links.len()))
        .title_alignment(Alignment::Center)
        .borders(Borders::ALL)
        .style(styles::popup_style(theme))
        .border_style(styles::border_style(theme, true));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let [list_area, footer_area] =
        Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).areas(inner);

    let items: Vec<ListItem> = picker
        .links
        .iter()
        .map(|link| {
            let label = if link.image {
                link.placeholder_text()
            } else {
                link.label.clone()
            };
            let mut spans = vec![Span::raw(label)];
            // A bare URL is its own label.
            if link.image || link.label != link.url {
                spans.push(Span::raw("  "));
                spans.push(Span::styled(link.url.clone(), styles::dim_style(theme)));
            }
            ListItem::new(Line::from(spans))
        })
        .collect();
    let list = List::new(items)
        .style(styles::panel_style(theme))
        .highlight_style(styles::selected_style(theme));
    let mut state = ListState::default().with_selected(Some(picker.selected));
    frame.render_stateful_widget(list, list_area, &mut state);

    let hints = crate::ui::status_bar::key_hints(app, crate::input::KeyContext::LinkPicker);
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            hints.trim_start().to_string(),
            Style::default()
                .fg(theme.fg_secondary)
                .add_modifier(Modifier::DIM),
        ))),
        footer_area,
    );
}
