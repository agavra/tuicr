use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph},
};

use crate::app::App;
use crate::app::guide::GuideGroup;
use crate::ui::comment_panel::markdown_body_lines;
use crate::ui::styles;

/// The guide panel takes at most this share of the content area's height.
const MAX_HEIGHT_PERCENT: u16 = 35;
const MIN_DIFF_ROWS: u16 = 8;

/// Splits `area` into the guide panel and what is left for the diff. The
/// panel is absent without an active guide or when the area is too short.
pub(crate) fn split(app: &App, area: Rect) -> (Option<Rect>, Rect) {
    if app.active_guide().is_none() || area.height < MIN_DIFF_ROWS + 4 {
        return (None, area);
    }
    let inner_width = area.width.saturating_sub(2) as usize;
    let wanted = body_lines(app, inner_width).len() as u16 + 2;
    let cap = (area.height * MAX_HEIGHT_PERCENT / 100)
        .max(4)
        .min(area.height - MIN_DIFF_ROWS);
    let height = wanted.min(cap);
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(height), Constraint::Min(0)])
        .split(area);
    (Some(chunks[0]), chunks[1])
}

pub(crate) fn render(frame: &mut Frame, app: &App, area: Rect) {
    let theme = &app.theme;
    let block = Block::default()
        .title(title(app))
        .borders(Borders::ALL)
        .style(styles::panel_style(theme))
        .border_style(styles::border_style(theme, false));
    let inner = block.inner(area);
    let mut lines = body_lines(app, inner.width as usize);
    let rows = inner.height as usize;
    if lines.len() > rows && rows > 0 {
        lines.truncate(rows);
        if let Some(last) = lines.last_mut() {
            *last = Line::from(Span::styled("\u{2026}", styles::dim_style(theme)));
        }
    }
    frame.render_widget(Paragraph::new(lines).block(block), area);
}

fn title(app: &App) -> Line<'static> {
    let theme = &app.theme;
    let Some(guide) = app.active_guide() else {
        return Line::default();
    };
    let mut spans = vec![
        Span::raw(" "),
        Span::styled("Guide", styles::mode_style(theme)),
        Span::raw(" "),
        Span::styled(
            guide.title.clone(),
            Style::default()
                .fg(theme.fg_primary)
                .add_modifier(Modifier::BOLD),
        ),
    ];
    let groups = app.guide_visible_groups();
    if let Some(group) = app.current_guide_group()
        && let Some(number) = app.guide_group_number(group)
    {
        spans.push(Span::styled(
            format!(" \u{00b7} section {number}/{} ", groups.len()),
            styles::dim_style(theme),
        ));
    } else {
        spans.push(Span::styled(
            format!(" \u{00b7} {} sections ", groups.len()),
            styles::dim_style(theme),
        ));
    }
    Line::from(spans)
}

fn body_lines(app: &App, width: usize) -> Vec<Line<'static>> {
    let theme = &app.theme;
    let Some(guide) = app.active_guide() else {
        return Vec::new();
    };
    let width = width.max(1);
    let mut lines = Vec::new();
    match app.current_guide_group() {
        None => {
            if !guide.intent.trim().is_empty() {
                lines.extend(markdown_body_lines(
                    theme,
                    &word_wrap(guide.intent.trim(), width),
                    width,
                ));
            }
            for group in app.guide_visible_groups() {
                lines.push(group_line(app, group));
            }
        }
        Some(group) => {
            lines.push(group_line(app, group));
            let overview = match group {
                GuideGroup::Section(idx) => guide
                    .sections
                    .get(idx)
                    .map(|s| s.overview.trim().to_string())
                    .unwrap_or_default(),
                _ => "Files the guide leaves out of its walkthrough.".to_string(),
            };
            if !overview.is_empty() {
                lines.extend(markdown_body_lines(
                    theme,
                    &word_wrap(&overview, width),
                    width,
                ));
            }
            if let Some(file) = app.diff_files.get(app.diff_state.current_file_idx)
                && let Some(summary) = guide.summary_for(file.display_path())
            {
                let name = file
                    .display_path()
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                lines.push(Line::default());
                lines.push(Line::from(vec![
                    Span::styled("\u{25b8} ", styles::dir_icon_style(theme)),
                    Span::styled(
                        name,
                        Style::default()
                            .fg(theme.fg_primary)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        format!("  {summary}"),
                        Style::default().fg(theme.fg_secondary),
                    ),
                ]));
            }
        }
    }
    lines
}

fn group_line(app: &App, group: GuideGroup) -> Line<'static> {
    let theme = &app.theme;
    let (reviewed, total) = app.guide_group_progress(group);
    let number = app
        .guide_group_number(group)
        .map(|n| format!("{n}. "))
        .unwrap_or_default();
    let done = total > 0 && reviewed == total;
    Line::from(vec![
        Span::styled(number, styles::dir_icon_style(theme)),
        Span::styled(
            app.guide_group_title(group),
            Style::default()
                .fg(theme.fg_primary)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!("  {reviewed}/{total} reviewed"),
            if done {
                styles::reviewed_style(theme)
            } else {
                styles::dim_style(theme)
            },
        ),
    ])
}

/// Breaks each line of `text` at spaces so no line is wider than `width`. A
/// word wider than `width` stays whole; the markdown renderer splits it.
fn word_wrap(text: &str, width: usize) -> String {
    use unicode_width::UnicodeWidthStr;

    let mut out: Vec<String> = Vec::new();
    for paragraph in text.split('\n') {
        let mut line = String::new();
        for word in paragraph.split(' ') {
            if !line.is_empty() && line.width() + 1 + word.width() > width {
                out.push(std::mem::take(&mut line));
            }
            if !line.is_empty() {
                line.push(' ');
            }
            line.push_str(word);
        }
        out.push(line);
    }
    out.join("\n")
}

#[cfg(test)]
mod tests {
    use super::word_wrap;

    #[test]
    fn should_wrap_at_spaces_within_the_width() {
        assert_eq!(word_wrap("one two three four", 9), "one two\nthree\nfour");
    }

    #[test]
    fn should_keep_paragraph_breaks() {
        assert_eq!(word_wrap("a b\nc", 10), "a b\nc");
    }
}
