use crate::app::App;
use crate::input::KeyContext;
use crate::ui::{app_layout::centered_rect, status_bar, styles};
use ratatui::{
    Frame,
    layout::{Alignment, Constraint, Layout},
    text::Line,
    widgets::{Block, Borders, Clear, List, ListItem, Paragraph},
};

pub fn render_apply_review(frame: &mut Frame, app: &mut App) {
    let area = centered_rect(85, 65, app.diff_area.unwrap_or(frame.area()));
    frame.render_widget(Clear, area);
    let filtered = app.apply_review.filtered_indices();
    let block = Block::default()
        .title(format!(
            " Apply reviewed state ({}/{}) ",
            filtered.len(),
            app.apply_review.sources.len()
        ))
        .title_alignment(Alignment::Center)
        .borders(Borders::ALL)
        .style(styles::popup_style(&app.theme))
        .border_style(styles::border_style(&app.theme, true));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let filtering = app.apply_review_filtering();
    let [filter_area, list_area, footer_area] = Layout::vertical([
        Constraint::Length(u16::from(filtering)),
        Constraint::Min(0),
        Constraint::Length(1),
    ])
    .areas(inner);
    if let Some(draft) = app.apply_review.draft.as_deref() {
        frame.render_widget(Paragraph::new(format!("/{draft}")), filter_area);
    }
    if filtered.is_empty() {
        frame.render_widget(
            Paragraph::new("No source reviews match").style(styles::dim_style(&app.theme)),
            list_area,
        );
    } else {
        let items: Vec<_> = filtered
            .iter()
            .map(|idx| {
                let source = &app.apply_review.sources[*idx];
                ListItem::new(vec![
                    Line::from(source.slug.clone()),
                    Line::from(format!(
                        "  {} · {}/{} files reviewed · updated {}",
                        source.anchor,
                        source.reviewed_count,
                        source.file_count,
                        source.updated_at.format("%Y-%m-%d %H:%M UTC")
                    ))
                    .style(styles::dim_style(&app.theme)),
                ])
            })
            .collect();
        let list = List::new(items)
            .style(styles::panel_style(&app.theme))
            .highlight_style(styles::selected_style(&app.theme));
        frame.render_stateful_widget(list, list_area, &mut app.apply_review.list_state);
    }
    let hints = if filtering {
        "type to filter · ↑/↓ move · ↵ apply · esc cancel filter".into()
    } else {
        status_bar::key_hints(app, KeyContext::ApplyReview)
    };
    frame.render_widget(
        Paragraph::new(hints).style(styles::dim_style(&app.theme)),
        footer_area,
    );
}
