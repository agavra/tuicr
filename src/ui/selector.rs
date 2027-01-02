use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph},
};

use unicode_width::UnicodeWidthStr;

use crate::app::{App, TargetTab, sessions_tab};
use crate::forge::selector::{PrTabStatus, PrTabView};
use crate::forge::traits::PullRequestListScope;
use crate::input::{Action, KeyContext};
use crate::ui::commit_row::{
    CURSOR_GLYPH, CommitRowSpec, format_relative_short, render_commit_row,
};
use crate::ui::scroll_position::{ScrollPosition, render_border_position};
use crate::ui::status_bar;
use crate::ui::styles;
use crate::ui::text_utils::truncate_or_pad;

const TAB_LOCAL: &str = "Local";
const TAB_PULL_REQUESTS: &str = "Pull Requests";
const TAB_SESSIONS: &str = "Sessions";

pub(super) fn render_commit_select(frame: &mut Frame, app: &mut App) {
    let area = frame.area();

    // Layout: top bar (brand + tabs + right-slot status), bordered body,
    // footer. The tabs live INSIDE the top bar — no separate strip row.
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1), // top bar (brand + tabs + status)
            Constraint::Min(0),    // body block (full borders)
            Constraint::Length(1), // footer
        ])
        .split(area);

    render_top_bar(frame, app, chunks[0]);

    let body_area = chunks[1];
    let mut body_block = Block::default()
        .borders(Borders::ALL)
        .border_style(styles::border_style(&app.theme, true))
        .style(styles::panel_style(&app.theme));
    // The Sessions tab lists only this checkout's reviews, which is not
    // obvious from rows whose slug is trimmed to the review target. Name the
    // scope in the border title rather than spending a row or slug width on a
    // repo that is the same for every row.
    if app.target_tab == TargetTab::Sessions {
        body_block = body_block.title(format!(" Reviews \u{00b7} {} ", app.sessions_tab.scope()));
    }
    let inner = body_block.inner(body_area);
    frame.render_widget(body_block, body_area);

    let position = match app.target_tab {
        TargetTab::Local => {
            render_local_target_tab(frame, app, inner);
            let total = app.visible_commit_count.min(app.commit_list.len())
                + usize::from(app.can_show_more_commits());
            Some(ScrollPosition::new(
                app.commit_list_scroll_offset,
                inner.height as usize,
                total,
            ))
        }
        TargetTab::PullRequests => render_pull_requests_tab(frame, app, inner),
        TargetTab::Sessions => render_sessions_tab(frame, app, inner),
    };
    if let Some(position) = position {
        render_border_position(
            frame,
            body_area,
            position,
            styles::border_style(&app.theme, true),
            0,
        );
    }

    render_target_selector_footer(frame, app, chunks[2]);
}

/// Combined top bar: brand on the left, tab chips, then a right slot
/// carrying `git:<branch>` (Local tab) or the PR-tab status hint. The entire
/// row uses `status_bar_bg` so the active tab's `bg_highlight` reads as a
/// chip popping out of the strip.
fn render_top_bar(frame: &mut Frame, app: &App, area: Rect) {
    let theme = &app.theme;
    let active = app.target_tab;
    let local_active = active == TargetTab::Local;
    let pr_active = active == TargetTab::PullRequests;
    let sessions_active = active == TargetTab::Sessions;

    let strip_bg = theme.status_bar_bg;
    let strip_style = Style::default().bg(strip_bg).fg(theme.fg_dim);
    let brand_style = Style::default()
        .bg(strip_bg)
        .fg(theme.fg_primary)
        .add_modifier(Modifier::BOLD);
    let active_chip = Style::default()
        .bg(theme.bg_highlight)
        .fg(theme.fg_primary)
        .add_modifier(Modifier::BOLD);
    let inactive_chip = Style::default().bg(strip_bg).fg(theme.fg_dim);

    let mut spans: Vec<Span<'static>> = Vec::new();
    spans.push(Span::styled(" tuicr  ", brand_style));
    spans.push(Span::styled(
        format!(" {TAB_LOCAL} "),
        if local_active {
            active_chip
        } else {
            inactive_chip
        },
    ));
    spans.push(Span::styled(" ".to_string(), strip_style));
    spans.push(Span::styled(
        format!(" {TAB_PULL_REQUESTS} "),
        if pr_active {
            active_chip
        } else {
            inactive_chip
        },
    ));
    spans.push(Span::styled(" ".to_string(), strip_style));
    spans.push(Span::styled(
        format!(" {TAB_SESSIONS} "),
        if sessions_active {
            active_chip
        } else {
            inactive_chip
        },
    ));

    let left_width: usize = spans.iter().map(|s| s.content.chars().count()).sum();

    let (right_span, right_width) = match active {
        TargetTab::PullRequests => pr_status_hint_span(app, strip_bg),
        TargetTab::Sessions => {
            let count = app.sessions_tab.rows().len();
            // `<n> saved`, not `<n> sessions`: mirrors the PR tab's
            // `<n> loaded` and stays correct at a count of one.
            let content = format!(" {count} saved ");
            let width = content.chars().count();
            (Span::styled(content, strip_style), width)
        }
        TargetTab::Local => match app.local_vcs_info() {
            Some(info) => {
                let branch = info.branch_name.as_deref().unwrap_or("detached");
                let content = format!(" {}:{branch} ", info.vcs_type);
                let width = content.width();
                (Span::styled(content, strip_style), width)
            }
            None => (Span::styled(String::new(), strip_style), 0),
        },
    };

    let total_width = area.width as usize;
    let pad = total_width.saturating_sub(left_width + right_width);
    spans.push(Span::styled(" ".repeat(pad), strip_style));
    if right_width > 0 {
        spans.push(right_span);
    }

    frame.render_widget(Paragraph::new(Line::from(spans)).style(strip_style), area);
}

/// Right-slot status hint for the PR tab. Idle ready states show
/// `<count> loaded · /<filter>` (filter only when set). Loading shows a
/// braille spinner + label. Error renders in error color. The caller
/// supplies the strip bg so the hint blends with the tab strip's bar.
fn pr_status_hint_span(app: &App, strip_bg: ratatui::style::Color) -> (Span<'static>, usize) {
    let theme = &app.theme;
    let view = app.pr_tab.view();
    let base = Style::default().bg(strip_bg).fg(theme.fg_secondary);
    let (content, style) = match &view.status {
        PrTabStatus::Disabled(reason) => (format!("{reason} — Shift-Tab to go back "), base),
        PrTabStatus::Idle => {
            let prefix = pr_scope_prefix(app, view.scope);
            (format!(" {prefix}waiting… "), base)
        }
        PrTabStatus::Loading => {
            let glyph = pr_open_spinner_glyph(std::time::Duration::from_millis(
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis() as u64)
                    .unwrap_or(0),
            ));
            let prefix = pr_scope_prefix(app, view.scope);
            (format!("{glyph} {prefix}loading… "), base)
        }
        PrTabStatus::LoadingMore => {
            let glyph = pr_open_spinner_glyph(std::time::Duration::from_millis(
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis() as u64)
                    .unwrap_or(0),
            ));
            let prefix = pr_scope_prefix(app, view.scope);
            (format!("{glyph} {prefix}loading more… "), base)
        }
        PrTabStatus::Error(msg) => (
            format!("error \u{00b7} {msg} "),
            styles::error_inline_style(theme).bg(strip_bg),
        ),
        PrTabStatus::Ready => {
            let mut s = format!(
                "{}{} loaded",
                pr_scope_prefix(app, view.scope),
                view.rows.len()
            );
            if !view.filter.is_empty() {
                s.push_str(&format!(" \u{00b7} /{}", view.filter));
            }
            s.push(' ');
            (s, base)
        }
    };
    let width = content.width();
    (Span::styled(content, style), width)
}

fn pr_scope_prefix(app: &App, scope: PullRequestListScope) -> String {
    match scope {
        PullRequestListScope::Open => String::new(),
        other => format!("{} · ", app.pr_scope_label(other)),
    }
}

fn render_local_target_tab(frame: &mut Frame, app: &mut App, area: Rect) {
    // Update viewport height for scroll calculations
    let height = area.height as usize;
    app.commit_list_viewport_height = height;
    app.commit_list_inner_area = Some(area);
    app.pr_list_inner_area = None;
    if height > 0 {
        let cursor = app.commit_list_cursor;
        app.commit_list_scroll_offset = app
            .commit_list_scroll_offset
            .clamp(cursor.saturating_sub(height - 1), cursor);
    }

    let total_commits = app.commit_list.len();
    let visible_count = app.visible_commit_count.min(total_commits);

    let mut items: Vec<Line> = app
        .commit_list
        .iter()
        .take(visible_count)
        .enumerate()
        .map(|(i, commit)| {
            render_commit_row(&CommitRowSpec {
                commit,
                available_width: area.width,
                is_cursor: i == app.commit_list_cursor,
                is_selected: app.is_commit_selected(i),
                is_reviewed: false,
                is_empty: app.is_empty_worktree_row(commit),
                theme: &app.theme,
            })
        })
        .collect();

    if app.can_show_more_commits() {
        items.push(overflow_row(
            &app.theme,
            app.commit_list_cursor == visible_count,
            "show more commits",
        ));
    }

    let visible_items: Vec<Line> = items
        .into_iter()
        .skip(app.commit_list_scroll_offset)
        .take(height)
        .collect();

    let list = Paragraph::new(visible_items).style(styles::panel_style(&app.theme));
    frame.render_widget(list, area);
}

fn overflow_row<'a>(theme: &crate::theme::Theme, is_cursor: bool, label: &'a str) -> Line<'a> {
    let style = if is_cursor {
        styles::selected_style(theme)
    } else {
        Style::default().fg(theme.fg_dim)
    };
    let pointer = if is_cursor {
        format!("{CURSOR_GLYPH} ")
    } else {
        "  ".to_string()
    };
    Line::from(vec![
        Span::styled(pointer, styles::selection_marker_style(theme, style)),
        Span::styled(format!("    \u{2026} {label}"), style),
    ])
}

fn render_pull_requests_tab(
    frame: &mut Frame,
    app: &mut App,
    area: Rect,
) -> Option<ScrollPosition> {
    app.commit_list_inner_area = None;
    app.pr_list_inner_area = Some(area);
    app.pr_list_viewport_height = area.height as usize;
    app.pr_tab
        .ensure_cursor_visible(app.pr_list_viewport_height);

    let view = app.pr_tab.view();
    render_pr_list(frame, app, area, &view);
    // Loading, disabled and error panels do not display a scrollable list.
    matches!(view.status, PrTabStatus::Ready).then(|| {
        ScrollPosition::new(
            view.scroll_offset,
            area.height as usize,
            view.rows.len() + usize::from(view.has_load_more),
        )
    })
}

/// Persisted review sessions for this checkout, newest first. Rows mirror the
/// PR tab's column layout: cursor, kind, slug, then a dim metadata tail.
fn render_sessions_tab(frame: &mut Frame, app: &mut App, area: Rect) -> Option<ScrollPosition> {
    app.commit_list_inner_area = None;
    app.pr_list_inner_area = None;
    app.sessions_list_viewport_height = area.height as usize;
    app.sessions_tab
        .ensure_cursor_visible(app.sessions_list_viewport_height);

    let theme = &app.theme;
    if area.height == 0 {
        return None;
    }

    if let Some(error) = app.sessions_tab.error() {
        let line = Line::from(vec![
            Span::styled("  error \u{00b7} ", styles::error_inline_style(theme)),
            Span::styled(
                format!("Failed to list saved reviews: {error}"),
                Style::default().fg(theme.fg_primary),
            ),
        ]);
        frame.render_widget(
            Paragraph::new(vec![line]).style(styles::panel_style(theme)),
            area,
        );
        return None;
    }

    if app.sessions_tab.is_empty() {
        let show_empty = app.keymap.try_label(
            KeyContext::Targets,
            &[Action::SessionsTabToggleShowEmpty],
            app.leader_key,
        );
        let hint = match show_empty {
            Some(key) if !app.sessions_tab.show_empty() => {
                format!("  No saved reviews for this checkout — press {key} to show empty ones")
            }
            _ => "  No saved reviews for this checkout".to_string(),
        };
        let line = Line::from(Span::styled(hint, Style::default().fg(theme.fg_dim)));
        frame.render_widget(
            Paragraph::new(vec![line]).style(styles::panel_style(theme)),
            area,
        );
        return Some(ScrollPosition::All);
    }

    let height = area.height as usize;
    let scroll = app.sessions_tab.scroll();
    let cursor = app.sessions_tab.cursor();
    let mut lines: Vec<Line> = Vec::new();
    for (i, row) in app
        .sessions_tab
        .rows()
        .iter()
        .enumerate()
        .skip(scroll)
        .take(height)
    {
        let is_cursor = i == cursor;
        let pointer_str = if is_cursor {
            format!("{CURSOR_GLYPH} ")
        } else {
            "  ".to_string()
        };
        let pointer_style = if is_cursor {
            styles::selected_style(theme)
        } else {
            Style::default().fg(theme.fg_secondary)
        };

        let kind = truncate_or_pad(sessions_tab::kind_label(row.kind), 5);
        // Omit the repeated `owner/repo@` prefix so the target stays visible
        // when the row is truncated. The border title names the repository.
        let target = row
            .slug
            .split_once('@')
            .map_or(row.slug.as_str(), |(_, rest)| rest);
        let slug = truncate_or_pad(target, 60);
        let updated = format_relative_short(&row.updated_at);
        let active = if row.active { " \u{00b7} open" } else { "" };

        lines.push(Line::from(vec![
            Span::styled(
                pointer_str,
                styles::selection_marker_style(theme, pointer_style),
            ),
            Span::styled("  ", Style::default()),
            Span::styled(kind, styles::hash_style(theme)),
            Span::styled(" ", Style::default()),
            Span::styled(slug, Style::default().fg(theme.fg_primary)),
            Span::styled(
                format!(
                    "  {} comments \u{00b7} {}/{} files \u{00b7} {}{}",
                    row.comment_count, row.reviewed_count, row.file_count, updated, active
                ),
                Style::default().fg(theme.fg_secondary),
            ),
        ]));
    }

    frame.render_widget(
        Paragraph::new(lines).style(styles::panel_style(theme)),
        area,
    );
    Some(ScrollPosition::new(
        scroll,
        height,
        app.sessions_tab.rows().len(),
    ))
}

/// Pointer, range-bar placeholder, `#number` and its trailing space.
const PR_ROW_LEAD_WIDTH: usize = 2 + 2 + 6 + 1;
const PR_TITLE_MIN_WIDTH: usize = 20;
const PR_AUTHOR_WIDTH: usize = 12;

/// The `  author · updated · commit 2mo [draft]` tail of each PR row. The
/// last-commit part appears only for forges that report it (GitHub); when
/// any row has one, the updated times are padded so it lines up.
fn pr_row_metadata(view: &PrTabView<'_>) -> Vec<String> {
    let updated: Vec<String> = view
        .rows
        .iter()
        .map(|row| {
            row.summary
                .updated_at
                .as_ref()
                .map(format_relative_short)
                .unwrap_or_else(|| "\u{2014}".to_string())
        })
        .collect();
    let has_last_commit = view
        .rows
        .iter()
        .any(|row| row.summary.last_commit_at.is_some());
    let updated_width = if has_last_commit {
        updated.iter().map(|u| u.chars().count()).max().unwrap_or(0)
    } else {
        0
    };

    view.rows
        .iter()
        .zip(updated)
        .map(|(row, updated)| {
            let author = truncate_or_pad(
                row.summary.author.as_deref().unwrap_or("?"),
                PR_AUTHOR_WIDTH,
            );
            let last_commit = row
                .summary
                .last_commit_at
                .as_ref()
                .map(|at| format!(" \u{00b7} commit {}", format_relative_short(at)))
                .unwrap_or_default();
            let updated = if last_commit.is_empty() {
                updated
            } else {
                format!("{updated:<updated_width$}")
            };
            let draft = if row.summary.is_draft { " [draft]" } else { "" };
            format!("  {author} \u{00b7} {updated}{last_commit}{draft}")
        })
        .collect()
}

fn render_pr_list(frame: &mut Frame, app: &App, area: Rect, view: &PrTabView<'_>) {
    let theme = &app.theme;
    if area.height == 0 {
        return;
    }

    // The tab-strip right slot already surfaces loading / error / disabled
    // hints concisely; the body only fills in when there's a useful action
    // (idle → tap Tab again, error → retry guidance). Disabled / Loading /
    // LoadingMore leave the body blank so we don't echo the same text twice.
    match view.status {
        PrTabStatus::Disabled(_) | PrTabStatus::Loading | PrTabStatus::LoadingMore => return,
        PrTabStatus::Idle => {
            let next_tab = app.keymap.try_label(
                KeyContext::Targets,
                &[Action::TargetSelectorTabNext],
                app.leader_key,
            );
            let hint = match next_tab {
                Some(key) => format!("  Press {key} again to load pull requests\u{2026}"),
                None => "  Pull requests are not loaded yet".to_string(),
            };
            let line = Line::from(Span::styled(hint, Style::default().fg(theme.fg_dim)));
            frame.render_widget(
                Paragraph::new(vec![line]).style(styles::panel_style(theme)),
                area,
            );
            return;
        }
        PrTabStatus::Error(msg) => {
            let line = Line::from(vec![
                Span::styled("  error \u{00b7} ", styles::error_inline_style(theme)),
                Span::styled(msg.to_string(), Style::default().fg(theme.fg_primary)),
            ]);
            frame.render_widget(
                Paragraph::new(vec![line]).style(styles::panel_style(theme)),
                area,
            );
            return;
        }
        PrTabStatus::Ready => {}
    }

    let spinner = app
        .pr_open_state
        .as_ref()
        .map(|s| pr_open_spinner_glyph(s.started_at.elapsed()));

    // Metadata trails the title, so the title column takes the width the
    // metadata leaves: a wide terminal shows long titles in full, and a
    // narrow one shrinks the title rather than cutting the dates off. It
    // stays the same width on every row so the metadata lands at the same x.
    let metadata: Vec<String> = pr_row_metadata(view);
    let metadata_width = metadata.iter().map(|m| m.width()).max().unwrap_or(0);
    let title_width = (area.width as usize)
        .saturating_sub(PR_ROW_LEAD_WIDTH + metadata_width)
        .max(PR_TITLE_MIN_WIDTH);

    let mut lines: Vec<Line> = Vec::new();
    for (i, (row, metadata)) in view.rows.iter().zip(metadata).enumerate() {
        let is_cursor = i == view.cursor;
        let is_loading = matches!(
            (spinner, app.pr_open_state.as_ref()),
            (Some(_), Some(s)) if s.matches(&row.summary.repository, row.summary.number)
        );

        let pointer_str = if is_loading {
            format!("{} ", spinner.unwrap_or("⠋"))
        } else if is_cursor {
            format!("{CURSOR_GLYPH} ")
        } else {
            "  ".to_string()
        };
        let pointer_style = if is_loading || is_cursor {
            styles::selected_style(theme)
        } else {
            Style::default().fg(theme.fg_secondary)
        };

        // PRs are single-select. Mirror the commit-row column layout for
        // visual consistency (leading cursor + a placeholder column where
        // the range bar lives on commit rows).
        let number = format!("#{:<5}", row.summary.number);
        let title = truncate_or_pad(&row.summary.title, title_width);

        lines.push(Line::from(vec![
            Span::styled(
                pointer_str,
                styles::selection_marker_style(theme, pointer_style),
            ),
            Span::styled("  ", Style::default()),
            Span::styled(number, styles::hash_style(theme)),
            Span::styled(" ", Style::default()),
            Span::styled(title, Style::default().fg(theme.fg_primary)),
            Span::styled(metadata, Style::default().fg(theme.fg_secondary)),
        ]));
    }

    if view.has_load_more {
        let load_idx = view.rows.len();
        let is_cursor = view.cursor == load_idx;
        lines.push(overflow_row(theme, is_cursor, "load more pull requests"));
    }

    if lines.is_empty() {
        let msg = if view.filter.is_empty() {
            "  No open pull requests"
        } else {
            "  No pull requests match the filter"
        };
        lines.push(Line::from(Span::styled(
            msg,
            Style::default().fg(theme.fg_dim),
        )));
    }

    let visible: Vec<Line> = lines
        .into_iter()
        .skip(view.scroll_offset)
        .take(area.height as usize)
        .collect();
    let paragraph = Paragraph::new(visible).style(styles::panel_style(theme));
    frame.render_widget(paragraph, area);
}

/// Braille spinner frames advanced every ~100ms based on elapsed time.
/// Stable across redraws because the start instant lives on `App`.
pub(crate) fn pr_open_spinner_glyph(elapsed: std::time::Duration) -> &'static str {
    const FRAMES: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
    const FRAME_MS: u128 = 100;
    let idx = (elapsed.as_millis() / FRAME_MS) as usize % FRAMES.len();
    FRAMES[idx]
}

fn render_target_selector_footer(frame: &mut Frame, app: &App, area: Rect) {
    let theme = &app.theme;

    // While editing the PR filter, the footer becomes a vim-style input
    // line: left slot carries `/<draft>|`, right slot the apply/cancel hint.
    if let Some(draft) = app.pr_filter_draft.as_ref() {
        let left = vec![Span::styled(
            format!(" /{draft}"),
            Style::default().fg(theme.fg_primary),
        )];
        let (message_span, message_width) =
            status_bar::build_message_span(app.message.as_ref(), theme);
        let (right_span, right_width) = if message_width > 0 {
            (message_span, message_width)
        } else {
            let hint = " enter apply \u{00b7} esc cancel ";
            (
                Span::styled(hint, Style::default().fg(theme.fg_secondary)),
                hint.width(),
            )
        };
        let spans = status_bar::build_right_aligned_spans(
            left,
            right_span,
            right_width,
            area.width as usize,
        );
        let footer = Paragraph::new(Line::from(spans)).style(styles::status_bar_style(theme));
        frame.render_widget(footer, area);

        // Set the terminal cursor at the end of the filter buffer so users
        // see where typing will land.
        let cursor_x = area
            .x
            .saturating_add(2)
            .saturating_add(u16::try_from(draft.width()).unwrap_or(u16::MAX));
        let cursor_y = area.y;
        frame.set_cursor_position(ratatui::layout::Position {
            x: cursor_x.min(area.x + area.width.saturating_sub(1)),
            y: cursor_y,
        });
        return;
    }

    let mode_span = Span::styled(" SELECT ", styles::mode_style(theme));

    let hints = if app.message.is_some() {
        String::new()
    } else {
        let down_up = [Action::CursorDown(1), Action::CursorUp(1)];
        let hints =
            |items: &[(&[Action], &str)]| status_bar::hint_line(app, KeyContext::Targets, items);
        match app.target_tab {
            TargetTab::Local => {
                let keys = hints(&[
                    (&down_up, "navigate"),
                    (&[Action::ToggleSelect], "range"),
                    (&[Action::Select], "confirm"),
                ]);
                if keys.is_empty() {
                    "   :q quit".to_string()
                } else {
                    format!("{keys} · :q quit")
                }
            }
            TargetTab::PullRequests => {
                // Name the scope the key switches to next, which depends on
                // the scopes the forge supports.
                let next_scope = app
                    .pr_tab
                    .repository()
                    .map(|repo| app.pr_tab.scope().next_for(repo.kind))
                    .unwrap_or(PullRequestListScope::ReviewRequested);
                let scope = match next_scope {
                    PullRequestListScope::Open => "all PRs".to_string(),
                    other => app.pr_scope_label(other).to_string(),
                };
                hints(&[
                    (&down_up, "navigate"),
                    (&[Action::Select], "open"),
                    (&[Action::TogglePrReviewRequestedFilter], &scope),
                    (&[Action::EnterSearchMode], "filter"),
                    (&[Action::ExitMode], "back"),
                ])
            }
            TargetTab::Sessions => {
                let empty = if app.sessions_tab.show_empty() {
                    "hide empty"
                } else {
                    "show empty"
                };
                hints(&[
                    (&down_up, "navigate"),
                    (&[Action::Select], "resume"),
                    (&[Action::SessionsTabDelete], "delete"),
                    (&[Action::SessionsTabToggleShowEmpty], empty),
                    (&[Action::ExitMode], "back"),
                ])
            }
        }
    };
    let hints_span = Span::styled(hints, Style::default().fg(theme.fg_secondary));

    let selected_count = match app.commit_selection_range {
        Some((start, end)) if app.target_tab == TargetTab::Local => end - start + 1,
        _ => 0,
    };

    let (right_span, right_width) = if app.message.is_some() {
        status_bar::build_message_span(app.message.as_ref(), theme)
    } else if selected_count > 0 {
        let text = format!(" {selected_count} selected ");
        let width = text.len();
        (Span::styled(text, Style::default().fg(theme.fg_dim)), width)
    } else {
        (Span::raw(""), 0)
    };
    let (left_spans, right_span, right_width) = if app.message.is_some() {
        // Render the message next to the mode label so selector hints cannot
        // push it beyond the visible footer.
        (vec![mode_span, right_span], Span::raw(""), 0)
    } else {
        (vec![mode_span, hints_span], right_span, right_width)
    };

    let spans = status_bar::build_right_aligned_spans(
        left_spans,
        right_span,
        right_width,
        area.width as usize,
    );

    let footer = Paragraph::new(Line::from(spans))
        .style(styles::status_bar_style(theme))
        .block(Block::default());
    frame.render_widget(footer, area);
}

#[cfg(test)]
mod selector_render_snapshot_tests {
    //! Render-snapshot tests for the review-target selector. We drive the
    //! real `render` against ratatui's `TestBackend` and assert on the
    //! resulting character grid (plus a few style checks for the active
    //! tab highlight).
    use super::pr_status_hint_span;
    use crate::app::{App, DiffSource, InputMode};
    use crate::error::Result as TuicrResult;
    use crate::error::TuicrError;
    use crate::forge::selector::PullRequestsTab;
    use crate::forge::traits::{ForgeRepository, PullRequestSummary};
    use crate::model::{DiffFile, DiffLine, FileStatus, ReviewSession, SessionDiffSource};
    use crate::review_store::SessionSummary;
    use crate::syntax::SyntaxHighlighter;
    use crate::theme::Theme;
    use crate::ui::render;
    use crate::vcs::CommitInfo;
    use crate::vcs::traits::{VcsBackend, VcsChangeStatus, VcsInfo, VcsType};
    use chrono::{TimeZone, Utc};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::buffer::Buffer;
    use ratatui::style::Modifier;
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

    fn commit(i: usize) -> CommitInfo {
        CommitInfo {
            id: format!("abc{i}"),
            short_id: format!("abc{i}"),
            branch_name: None,
            summary: format!("commit {i}"),
            body: None,
            author: "tester".to_string(),
            time: Utc.with_ymd_and_hms(2026, 1, 1, 0, 0, 0).unwrap(),
        }
    }

    fn make_app(commits: Vec<CommitInfo>) -> App {
        let vcs_info = VcsInfo {
            root_path: PathBuf::from("/tmp"),
            head_commit: "head".to_string(),
            branch_name: Some("main".to_string()),
            vcs_type: VcsType::Git,
        };
        let session = ReviewSession::new(
            vcs_info.root_path.clone(),
            vcs_info.head_commit.clone(),
            vcs_info.branch_name.clone(),
            SessionDiffSource::WorkingTree,
        );
        App::build(
            Box::new(SnapshotVcs {
                info: vcs_info.clone(),
            }),
            vcs_info,
            Theme::dark(),
            None,
            false,
            Vec::new(),
            session,
            DiffSource::WorkingTree,
            InputMode::CommitSelect,
            commits,
            None,
            None,
        )
        .expect("build app")
    }

    fn repo() -> ForgeRepository {
        ForgeRepository::github("github.com", "agavra", "tuicr")
    }

    fn pr(number: u64, title: &str, author: &str) -> PullRequestSummary {
        PullRequestSummary {
            repository: repo(),
            number,
            title: title.to_string(),
            author: Some(author.to_string()),
            head_ref_name: format!("feat/{number}"),
            base_ref_name: "main".to_string(),
            updated_at: Some(Utc.with_ymd_and_hms(2026, 5, 1, 0, 0, 0).unwrap()),
            last_commit_at: None,
            url: format!("https://github.com/agavra/tuicr/pull/{number}"),
            state: "OPEN".to_string(),
            is_draft: false,
        }
    }

    fn draw_at(app: &mut App, width: u16, height: u16) -> Buffer {
        let backend = TestBackend::new(width, height);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| render(frame, app))
            .expect("draw frame");
        terminal.backend().buffer().clone()
    }

    fn draw(app: &mut App) -> Buffer {
        draw_at(app, 120, 24)
    }

    fn draw_inline_at(app: &mut App, width: u16) -> Buffer {
        let backend = TestBackend::new(width, 5);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                let area = frame.area();
                crate::ui::inline_commit_selector::render_inline_commit_selector(frame, app, area);
            })
            .expect("draw inline selector");
        terminal.backend().buffer().clone()
    }

    fn row_text(buffer: &Buffer, y: u16) -> String {
        (0..buffer.area.width)
            .map(|x| buffer[(x, y)].symbol().to_string())
            .collect()
    }

    #[test]
    fn should_show_inline_viewport_position_in_either_commit_order() {
        use crate::app::CommitOrder;

        for order in [CommitOrder::Descending, CommitOrder::Ascending] {
            let mut app = make_app((0..9).map(commit).collect());
            app.review_commits = app.commit_list.clone();
            app.commit_order = order;
            for (offset, cursor_row, expected) in [
                (0, 0, " Top ┘"),
                (3, 4, " 50% ┘"),
                (3, 5, " 50% ┘"),
                (3, 8, " Bot ┘"),
            ] {
                app.commit_list_scroll_offset = offset;
                app.commit_list_cursor = app.commit_data_index(cursor_row);
                let buffer = draw_inline_at(&mut app, 120);
                let footer = row_text(&buffer, 4);
                assert!(footer.ends_with(expected), "{order:?}: {footer}");
            }

            app.review_commits.truncate(2);
            app.commit_list_cursor = 0;
            app.commit_list_scroll_offset = 0;
            let buffer = draw_inline_at(&mut app, 120);
            assert!(row_text(&buffer, 4).ends_with(" All ┘"));
        }
    }

    #[test]
    fn should_count_the_commit_pickers_show_more_row_in_viewport_position() {
        let mut app = make_app((0..20).map(commit).collect());
        app.visible_commit_count = 10;
        app.has_more_commit = true;
        for (offset, cursor, expected) in [(0, 0, " Top ┘"), (1, 2, " 33% ┘"), (3, 10, " Bot ┘")]
        {
            app.commit_list_scroll_offset = offset;
            app.commit_list_cursor = cursor;
            let buffer = draw_at(&mut app, 120, 12);
            assert!(row_text(&buffer, 10).ends_with(expected));
        }

        app.visible_commit_count = 20;
        let buffer = draw_at(&mut app, 120, 12);
        assert!(row_text(&buffer, 10).ends_with(" 23% ┘"));

        let mut app = make_app(vec![commit(0), commit(1)]);
        let buffer = draw_at(&mut app, 120, 12);
        assert!(row_text(&buffer, 10).ends_with(" All ┘"));
    }

    /// True when at least one cell in [x_start, x_end) on row `y` carries
    /// the BOLD modifier — the active-label cue in the new flat design.
    fn any_bold_in_range(buffer: &Buffer, y: u16, x_start: u16, x_end: u16) -> bool {
        (x_start..x_end.min(buffer.area.width))
            .any(|x| buffer[(x, y)].style().add_modifier.contains(Modifier::BOLD))
    }

    /// Locate the inclusive x-range of a substring on row `y`. Panics if
    /// the substring is not present.
    fn locate(buffer: &Buffer, y: u16, needle: &str) -> (u16, u16) {
        let line = row_text(buffer, y);
        let byte_idx = line
            .find(needle)
            .unwrap_or_else(|| panic!("expected to find {needle:?} on row {y}, got {line:?}"));
        let start = byte_idx as u16;
        let end = start + needle.len() as u16;
        (start, end)
    }

    const TAB_STRIP_ROW: u16 = 0;

    #[test]
    fn should_resize_branch_columns_on_fullscreen_and_inline_selectors() {
        // given
        let mut wide_commit = commit(0);
        wide_commit.branch_name = Some("feat/responsive-branch-alpha".to_string());
        let mut fullscreen_app = make_app(vec![wide_commit.clone()]);
        let mut inline_app = make_app(vec![wide_commit.clone()]);
        inline_app.review_commits = vec![wide_commit];

        // when
        let compact_fullscreen = draw_at(&mut fullscreen_app, 100, 24);
        let wide_fullscreen = draw_at(&mut fullscreen_app, 160, 24);
        let compact_inline = draw_inline_at(&mut inline_app, 100);
        let wide_inline = draw_inline_at(&mut inline_app, 160);

        // then
        assert!(!row_text(&compact_fullscreen, 2).contains("branch-alpha]"));
        assert!(row_text(&wide_fullscreen, 2).contains("branch-alpha]"));
        assert!(!row_text(&compact_inline, 1).contains("branch-alpha]"));
        assert!(row_text(&wide_inline, 1).contains("branch-alpha]"));
    }

    /// True when at least one cell in [x_start, x_end) on row `y` carries
    /// the given background color.
    fn any_bg_in_range(
        buffer: &Buffer,
        y: u16,
        x_start: u16,
        x_end: u16,
        bg: ratatui::style::Color,
    ) -> bool {
        (x_start..x_end.min(buffer.area.width)).any(|x| buffer[(x, y)].style().bg == Some(bg))
    }

    #[test]
    fn should_render_both_tab_labels_with_active_chip_bg_when_local_active() {
        // given — plain app, Local is active by default
        let mut app = make_app(vec![commit(0), commit(1)]);
        let highlight_bg = app.theme.bg_highlight;
        // when
        let buffer = draw(&mut app);
        // then — tab strip shows every label in the single bg-filled row
        let strip = row_text(&buffer, TAB_STRIP_ROW);
        assert!(
            strip.contains("Local")
                && strip.contains("Pull Requests")
                && strip.contains("Sessions"),
            "tab strip missing labels: {strip:?}"
        );
        // and — the active "Local" chip carries the highlight bg
        let (lo, hi) = locate(&buffer, TAB_STRIP_ROW, "Local");
        assert!(
            any_bg_in_range(&buffer, TAB_STRIP_ROW, lo, hi, highlight_bg),
            "active Local chip should carry bg_highlight"
        );
        // and the active label is BOLD
        assert!(
            any_bold_in_range(&buffer, TAB_STRIP_ROW, lo, hi),
            "active Local label should be BOLD"
        );
        // inactive "Pull Requests" is NOT highlighted
        let (lo, hi) = locate(&buffer, TAB_STRIP_ROW, "Pull Requests");
        assert!(
            !any_bg_in_range(&buffer, TAB_STRIP_ROW, lo, hi, highlight_bg),
            "inactive Pull Requests chip should NOT carry bg_highlight"
        );
    }

    #[test]
    fn should_right_align_the_local_branch_indicator_by_display_width() {
        let mut app = make_app(vec![commit(0)]);

        for branch in ["abcdefghij", "界界界界界"] {
            app.vcs_info.branch_name = Some(branch.to_string());
            let buffer = draw_at(&mut app, 60, 24);
            let prefix = "git:";
            let start = 60 - 1 - (prefix.width() + branch.width()) as u16;

            assert_eq!(buffer[(start, TAB_STRIP_ROW)].symbol(), "g");
            let last = branch.chars().last().unwrap();
            let last_width = unicode_width::UnicodeWidthChar::width(last).unwrap() as u16;
            assert_eq!(
                buffer[(60 - 1 - last_width, TAB_STRIP_ROW)].symbol(),
                last.to_string()
            );
        }
    }

    #[test]
    fn should_show_disabled_hint_in_status_slot_when_pr_tab_active_without_forge() {
        // given
        let mut app = make_app(vec![commit(0)]);
        app.target_tab = crate::app::TargetTab::PullRequests;
        // when
        let buffer = draw(&mut app);
        // then — tab strip carries the disabled reason in its right slot
        let strip = row_text(&buffer, TAB_STRIP_ROW);
        assert!(
            strip.contains("remote on this repo"),
            "expected disabled hint in tab strip, got: {strip:?}"
        );
    }

    #[test]
    fn should_bold_pr_tab_label_when_pr_tab_active() {
        // given
        let mut app = make_app(vec![commit(0)]);
        app.forge_repository = Some(repo());
        app.pr_tab = PullRequestsTab::new(Some(repo()));
        app.target_tab = crate::app::TargetTab::PullRequests;
        // when
        let buffer = draw(&mut app);
        // then
        let (lo, hi) = locate(&buffer, TAB_STRIP_ROW, "Pull Requests");
        assert!(any_bold_in_range(&buffer, TAB_STRIP_ROW, lo, hi));
        let (lo, hi) = locate(&buffer, TAB_STRIP_ROW, "Local");
        assert!(!any_bold_in_range(&buffer, TAB_STRIP_ROW, lo, hi));
    }

    #[test]
    fn selection_marker_leaves_commit_hashes_and_pr_numbers_on_theme_accent() {
        use ratatui::style::Color;
        let matching = Color::Rgb(36, 45, 56);
        let mut app = make_app(vec![commit(0), commit(1)]);
        app.theme = Theme::github_dark();
        app.theme.selection_marker = Some(matching);
        app.theme.bg_highlight = matching;
        app.commit_selection_range = Some((0, 1));
        app.review_commits = app.commit_list.clone();
        for buffer in [draw(&mut app), draw_inline_at(&mut app, 120)] {
            for hash in ["abc0", "abc1"] {
                let y = (0..buffer.area.height)
                    .find(|&y| row_text(&buffer, y).contains(hash))
                    .unwrap();
                let x = (0..buffer.area.width)
                    .find(|&x| buffer[(x, y)].symbol() == "a")
                    .unwrap();
                assert_eq!(buffer[(x, y)].fg, app.theme.cursor_color);
                let bar = (0..buffer.area.width)
                    .find(|&x| buffer[(x, y)].symbol() == "▌")
                    .unwrap();
                assert_eq!(buffer[(bar, y)].fg, matching);
            }
            let pointer = buffer
                .content
                .iter()
                .find(|cell| cell.symbol() == "▸")
                .unwrap();
            assert_eq!(pointer.fg, matching);
            assert_eq!(pointer.bg, matching);
        }

        app.forge_repository = Some(repo());
        let mut tab = PullRequestsTab::new(Some(repo()));
        tab.start_initial_load();
        tab.apply_initial_load(Ok((vec![pr(148, "Review selection", "alice")], false)));
        app.pr_tab = tab;
        app.target_tab = crate::app::TargetTab::PullRequests;
        let buffer = draw(&mut app);
        let number = buffer
            .content
            .iter()
            .find(|cell| cell.symbol() == "#")
            .unwrap();
        assert_eq!(number.fg, app.theme.cursor_color);
        assert_ne!(number.fg, matching);
        let pointer = buffer
            .content
            .iter()
            .find(|cell| cell.symbol() == "▸")
            .unwrap();
        assert_eq!(pointer.fg, matching);
        assert_eq!(pointer.bg, matching);
    }

    #[test]
    fn should_render_loaded_pr_rows_with_number_title_author() {
        // given — two loaded PRs
        let mut app = make_app(vec![commit(0)]);
        app.forge_repository = Some(repo());
        let mut tab = PullRequestsTab::new(Some(repo()));
        tab.start_initial_load();
        tab.apply_initial_load(Ok((
            vec![
                pr(148, "Add forge-backed PR review", "alice"),
                pr(125, "Support fetching/pushing reviews", "ypares"),
            ],
            false,
        )));
        app.pr_tab = tab;
        app.target_tab = crate::app::TargetTab::PullRequests;
        // when
        let buffer = draw(&mut app);
        // then
        let body = (2..buffer.area.height)
            .map(|y| row_text(&buffer, y))
            .collect::<Vec<_>>()
            .join("\n");
        for needle in [
            "#148",
            "Add forge-backed PR review",
            "alice",
            "#125",
            "Support fetching/pushing reviews",
            "ypares",
        ] {
            assert!(body.contains(needle), "missing {needle:?} in:\n{body}");
        }
    }

    fn app_with_prs(prs: Vec<PullRequestSummary>) -> App {
        let mut app = make_app(vec![commit(0)]);
        app.forge_repository = Some(repo());
        let mut tab = PullRequestsTab::new(Some(repo()));
        tab.start_initial_load();
        tab.apply_initial_load(Ok((prs, false)));
        app.pr_tab = tab;
        app.target_tab = crate::app::TargetTab::PullRequests;
        app
    }

    #[test]
    fn should_show_pr_viewport_position_after_scrolling_loading_and_filtering() {
        let mut app = app_with_prs(
            (0..12)
                .map(|i| pr(i, &format!("PR {i:02}"), "alice"))
                .collect(),
        );
        let PullRequestsTab::Loaded { has_more, .. } = &mut app.pr_tab else {
            panic!("expected loaded PRs");
        };
        *has_more = true;
        let buffer = draw_at(&mut app, 120, 12);
        assert!(row_text(&buffer, 10).ends_with(" Top ┘"));

        for _ in 0..8 {
            app.pr_tab.cursor_down();
        }
        let buffer = draw_at(&mut app, 120, 12);
        assert!(row_text(&buffer, 10).ends_with(" 20% ┘"));
        for _ in 0..4 {
            app.pr_tab.cursor_down();
        }
        let buffer = draw_at(&mut app, 120, 12);
        assert!(row_text(&buffer, 10).ends_with(" Bot ┘"));
        assert!(app.pr_tab.cursor_on_load_more());

        app.pr_tab.start_load_more().expect("load more request");
        app.pr_tab.apply_load_more(Ok((
            vec![
                pr(12, "PR 12", "alice"),
                pr(13, "PR 13", "alice"),
                pr(14, "PR 14", "alice"),
            ],
            false,
        )));
        let buffer = draw_at(&mut app, 120, 12);
        assert!(row_text(&buffer, 10).ends_with(" 71% ┘"));
        assert!(!app.pr_tab.cursor_on_load_more());

        app.pr_tab.set_filter("PR 11".into());
        let buffer = draw_at(&mut app, 120, 12);
        assert!(row_text(&buffer, 10).ends_with(" All ┘"));
        app.pr_tab.set_filter("no match".into());
        let buffer = draw_at(&mut app, 120, 12);
        assert!(row_text(&buffer, 10).ends_with(" All ┘"));
        assert!(row_containing(&buffer, "No pull requests match").contains("filter"));
    }

    #[test]
    fn should_not_show_pr_viewport_position_when_no_list_is_displayed() {
        let mut app = make_app(vec![commit(0)]);
        app.target_tab = crate::app::TargetTab::PullRequests;
        let check = |app: &mut App| {
            let buffer = draw_at(app, 120, 12);
            assert_eq!(row_text(&buffer, 10), format!("└{}┘", "─".repeat(118)));
        };
        app.pr_tab = PullRequestsTab::new(None);
        check(&mut app);
        app.pr_tab = PullRequestsTab::new(Some(repo()));
        check(&mut app);
        app.pr_tab.start_initial_load();
        check(&mut app);
        app.pr_tab.apply_initial_load(Err("cannot load PRs".into()));
        check(&mut app);

        app = app_with_prs(vec![pr(1, "PR 1", "alice")]);
        let PullRequestsTab::Loaded { has_more, .. } = &mut app.pr_tab else {
            panic!("expected loaded PRs");
        };
        *has_more = true;
        app.pr_tab.start_load_more().expect("load more request");
        check(&mut app);
    }

    fn pr_dated(
        number: u64,
        author: &str,
        updated_days: i64,
        commit_days: Option<i64>,
    ) -> PullRequestSummary {
        let mut summary = pr(number, &format!("PR number {number}"), author);
        summary.updated_at = Some(Utc::now() - chrono::Duration::days(updated_days));
        summary.last_commit_at = commit_days.map(|d| Utc::now() - chrono::Duration::days(d));
        summary
    }

    fn row_containing(buffer: &Buffer, needle: &str) -> String {
        (0..buffer.area.height)
            .map(|y| row_text(buffer, y))
            .find(|row| row.contains(needle))
            .unwrap_or_else(|| panic!("no row contains {needle:?}"))
    }

    #[test]
    fn should_render_last_commit_time_beside_updated_time() {
        // given — updated 2 days ago, last commit two months ago
        let mut app = app_with_prs(vec![
            pr_dated(148, "alice", 2, Some(60)),
            pr_dated(125, "ypares", 14, Some(3)),
        ]);
        // when
        let buffer = draw(&mut app);
        // then
        let first = row_containing(&buffer, "#148");
        let second = row_containing(&buffer, "#125");
        assert!(
            first.contains("alice        · 2d · commit 2mo"),
            "{first:?}"
        );
        assert!(
            second.contains("ypares       · 2w · commit 3d"),
            "{second:?}"
        );
        let column = |row: &str| row[..row.find("commit").unwrap()].chars().count();
        assert_eq!(
            column(&first),
            column(&second),
            "last-commit column should line up"
        );
    }

    #[test]
    fn should_show_long_pr_titles_in_full_on_wide_terminals() {
        // given — a title past the old 60-column cap on a 200-column terminal
        let mut long = pr_dated(148, "alice", 2, None);
        long.title = "A very long pull request title that used to be cut off at sixty columns \
                      on a wide terminal"
            .to_string();
        let mut app = app_with_prs(vec![long.clone(), pr_dated(125, "ypares", 14, None)]);
        // when
        let buffer = draw_at(&mut app, 200, 24);
        // then — the whole title shows and the authors still line up
        let first = row_containing(&buffer, "#148");
        let second = row_containing(&buffer, "#125");
        assert!(first.contains(&long.title), "{first:?}");
        let column = |row: &str, author: &str| row[..row.find(author).unwrap()].chars().count();
        assert_eq!(
            column(&first, "alice"),
            column(&second, "ypares"),
            "author column should line up"
        );
    }

    #[test]
    fn should_keep_dates_visible_beside_a_wide_glyph_title() {
        // given — a title of two-cell glyphs too long for a 200-column terminal
        let mut wide = pr_dated(148, "alice", 2, Some(60));
        wide.title = "界".repeat(80);
        let mut app = app_with_prs(vec![wide]);
        // when
        let buffer = draw_at(&mut app, 200, 24);
        // then — the title is cut by cells, not chars, so the tail still shows
        let row = row_containing(&buffer, "#148");
        assert!(row.contains("alice        · 2d · commit 2mo"), "{row:?}");
    }

    #[test]
    fn should_shrink_pr_title_to_keep_dates_visible_on_narrow_terminals() {
        for (commit_days, tail) in [
            (None, "alice        · 2d"),
            (Some(60), "alice        · 2d · commit 2mo"),
        ] {
            // given — a long title on an 80-column terminal
            let mut long = pr_dated(148, "alice", 2, commit_days);
            long.title =
                "A very long pull request title that would push the dates off screen".to_string();
            let mut app = app_with_prs(vec![long]);
            // when
            let buffer = draw_at(&mut app, 80, 24);
            // then
            let row = row_containing(&buffer, "#148");
            assert!(row.contains("A very long"), "{row:?}");
            assert!(row.contains(tail), "{row:?}");
        }
    }

    #[test]
    fn should_show_loaded_count_in_tab_strip_status_slot_when_ready() {
        // given
        let mut app = make_app(vec![commit(0)]);
        app.forge_repository = Some(repo());
        let mut tab = PullRequestsTab::new(Some(repo()));
        tab.start_initial_load();
        tab.apply_initial_load(Ok((
            vec![pr(1, "alpha", "a"), pr(2, "beta", "b"), pr(3, "gamma", "c")],
            false,
        )));
        app.pr_tab = tab;
        app.target_tab = crate::app::TargetTab::PullRequests;
        // when
        let buffer = draw(&mut app);
        // then — `3 loaded` lives in the tab-strip right slot
        let strip = row_text(&buffer, TAB_STRIP_ROW);
        assert!(
            strip.contains("3 loaded"),
            "expected '3 loaded' in tab strip, got: {strip:?}"
        );
    }

    #[test]
    fn should_show_requested_scope_in_tab_strip_status_slot() {
        // given
        let mut app = make_app(vec![commit(0)]);
        app.forge_repository = Some(repo());
        let mut tab = PullRequestsTab::new(Some(repo()));
        tab.toggle_scope_and_start_reload();
        tab.apply_initial_load(Ok((vec![pr(1, "alpha", "a")], false)));
        app.pr_tab = tab;
        app.target_tab = crate::app::TargetTab::PullRequests;
        // when
        let buffer = draw(&mut app);
        // then
        let strip = row_text(&buffer, TAB_STRIP_ROW);
        assert!(
            strip.contains("requested · 1 loaded"),
            "expected requested scope in tab strip, got: {strip:?}"
        );
        let footer = row_text(&buffer, buffer.area.height - 1);
        assert!(
            footer.contains("r requested (me)"),
            "expected footer toggle hint, got: {footer:?}"
        );
    }

    #[test]
    fn should_render_status_message_in_commit_selector_footer() {
        let mut app = make_app(vec![commit(0), commit(1)]);
        app.set_error("Failed to load commits");

        let buffer = draw(&mut app);

        let footer = row_text(&buffer, buffer.area.height - 1);
        assert!(
            footer.contains("Failed to load commits"),
            "expected status message in selector footer, got: {footer:?}"
        );
    }

    #[test]
    fn should_render_the_local_footer_with_every_key_unbound() {
        use crate::input::{Action, Binding, KeyContext, Keymap};
        let mut app = make_app(vec![commit(0), commit(1)]);
        let unbound: Vec<Binding> = ["j", "k", "<Down>", "<Up>", "<Space>", "<CR>"]
            .into_iter()
            .map(|keys| Binding::new(KeyContext::Targets, keys, Action::None))
            .collect();
        app.keymap = Keymap::build(app.leader_key, &unbound).0;

        let buffer = draw(&mut app);

        let footer = row_text(&buffer, buffer.area.height - 1);
        assert_eq!(footer.trim_end(), " SELECT    :q quit");
    }

    fn session_summary(slug: &str, comments: usize, active: bool) -> SessionSummary {
        SessionSummary {
            session_ref: crate::review_store::SessionRef::from_path("/tmp/s.json"),
            slug: slug.to_string(),
            kind: crate::review_store::SessionKind::Local,
            updated_at: Utc.with_ymd_and_hms(2026, 5, 1, 0, 0, 0).unwrap(),
            comment_count: comments,
            reviewed_count: 1,
            has_review_marks: false,
            file_count: 3,
            anchor: "main".to_string(),
            active,
        }
    }

    #[test]
    fn should_show_sessions_viewport_position_after_scrolling_resizing_and_loading() {
        let mut app = make_app(vec![]);
        app.sessions_tab.apply_load(Ok((0..12)
            .map(|i| session_summary(&format!("repo@review-{i}"), 1, false))
            .collect()));
        app.target_tab = crate::app::TargetTab::Sessions;
        let buffer = draw_at(&mut app, 120, 12);
        assert!(row_text(&buffer, 10).ends_with(" Top ┘"));
        for _ in 0..9 {
            app.sessions_tab.cursor_down();
        }
        let buffer = draw_at(&mut app, 120, 12);
        assert!(row_text(&buffer, 10).ends_with(" 50% ┘"));
        for _ in 0..2 {
            app.sessions_tab.cursor_down();
        }
        let buffer = draw_at(&mut app, 120, 12);
        assert!(row_text(&buffer, 10).ends_with(" Bot ┘"));
        for _ in 0..11 {
            app.sessions_tab.cursor_up();
        }
        let buffer = draw_at(&mut app, 120, 20);
        assert!(row_text(&buffer, 18).ends_with(" All ┘"));

        app.sessions_tab.apply_load(Ok(vec![]));
        let buffer = draw_at(&mut app, 120, 12);
        assert!(row_text(&buffer, 10).ends_with(" All ┘"));
        app.sessions_tab
            .apply_load(Err("cannot load sessions".into()));
        let buffer = draw_at(&mut app, 120, 12);
        assert_eq!(row_text(&buffer, 10), format!("└{}┘", "─".repeat(118)));
    }

    #[test]
    fn should_render_session_rows_with_slug_and_comment_count() {
        // given — the Sessions tab with one saved review
        let mut app = make_app(vec![commit(0)]);
        app.sessions_tab.apply_load(Ok(vec![session_summary(
            "repo@main/commits/aaa..bbb",
            7,
            true,
        )]));
        app.target_tab = crate::app::TargetTab::Sessions;
        // when
        let buffer = draw(&mut app);
        // then — the slug's target segment carries the review scope, so it
        // must be visible (the repo prefix lives in the border title)
        let body = (2..buffer.area.height)
            .map(|y| row_text(&buffer, y))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            body.contains("main/commits/aaa..bbb"),
            "expected the review target in body:\n{body}"
        );
        assert!(
            body.contains("7 comments"),
            "expected comment count in body:\n{body}"
        );
        assert!(
            body.contains("open"),
            "expected the active marker in body:\n{body}"
        );
    }

    #[test]
    fn resizing_sessions_tab_keeps_the_highlighted_review_visible() {
        let mut app = make_app(vec![]);
        app.sessions_tab.apply_load(Ok((0..10)
            .map(|i| session_summary(&format!("repo@review-{i}"), 1, false))
            .collect()));
        app.target_tab = crate::app::TargetTab::Sessions;
        draw_at(&mut app, 100, 30);
        for _ in 0..8 {
            app.sessions_tab.cursor_down();
        }
        let before = draw_at(&mut app, 100, 30);
        let selected = row_containing(&before, "▸");
        assert!(selected.contains("review-8"), "{selected}");
        let after = draw_at(&mut app, 100, 8);
        assert!(row_containing(&after, "▸").contains("review-8"));
    }

    #[test]
    fn should_name_the_checkout_in_the_sessions_border_title() {
        // given — the tab lists only this checkout's reviews, which the rows
        // no longer say now that the repo prefix is trimmed off the slug
        let mut app = make_app(vec![commit(0)]);
        app.sessions_tab.set_scope("owner/repo".to_string());
        app.sessions_tab.apply_load(Ok(vec![session_summary(
            "repo@main/commits/aaa..bbb",
            7,
            true,
        )]));
        app.target_tab = crate::app::TargetTab::Sessions;
        // when
        let buffer = draw(&mut app);
        // then — the scope is on the border, costing no row
        let border = row_text(&buffer, 1);
        assert!(
            border.contains("Reviews \u{00b7} owner/repo"),
            "expected a scope title on the body border, got: {border:?}"
        );
    }

    #[test]
    fn should_trim_the_repo_prefix_from_session_rows() {
        // given — a slug whose repo prefix is long enough to push the commit
        // range past the row's truncation point
        let mut app = make_app(vec![commit(0)]);
        app.sessions_tab.apply_load(Ok(vec![session_summary(
            "fairinternal/ai-verification-leanified-hl@main/commits/e4b5941..8b2838d",
            7,
            false,
        )]));
        app.target_tab = crate::app::TargetTab::Sessions;
        // when
        let buffer = draw(&mut app);
        // then — the target survives, the redundant prefix does not
        let body = (2..buffer.area.height)
            .map(|y| row_text(&buffer, y))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            body.contains("main/commits/e4b5941..8b2838d"),
            "the commit range is what rows are told apart by, body:\n{body}"
        );
        assert!(
            !body.contains("fairinternal/ai-verification-leanified-hl@"),
            "repo prefix is in the border title, not on every row, body:\n{body}"
        );
    }

    #[test]
    fn should_render_empty_state_when_no_saved_sessions() {
        // given
        let mut app = make_app(vec![commit(0)]);
        app.sessions_tab.apply_load(Ok(Vec::new()));
        app.target_tab = crate::app::TargetTab::Sessions;
        // when
        let buffer = draw(&mut app);
        // then
        let body = (2..buffer.area.height)
            .map(|y| row_text(&buffer, y))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            body.contains("No saved reviews"),
            "expected empty state, body:\n{body}"
        );
    }

    #[test]
    fn should_show_load_more_row_when_has_more_and_no_filter() {
        // given
        let mut app = make_app(vec![commit(0)]);
        app.forge_repository = Some(repo());
        let mut tab = PullRequestsTab::new(Some(repo()));
        tab.start_initial_load();
        tab.apply_initial_load(Ok((vec![pr(1, "alpha", "a")], true)));
        app.pr_tab = tab;
        app.target_tab = crate::app::TargetTab::PullRequests;
        // when
        let buffer = draw(&mut app);
        // then
        let body = (2..buffer.area.height)
            .map(|y| row_text(&buffer, y))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            body.contains("load more pull requests"),
            "expected load-more row, body:\n{body}"
        );
    }

    #[test]
    fn should_hide_load_more_row_when_filter_active() {
        // given
        let mut app = make_app(vec![commit(0)]);
        app.forge_repository = Some(repo());
        let mut tab = PullRequestsTab::new(Some(repo()));
        tab.start_initial_load();
        tab.apply_initial_load(Ok((vec![pr(1, "alpha", "a")], true)));
        tab.set_filter("alpha".to_string());
        app.pr_tab = tab;
        app.target_tab = crate::app::TargetTab::PullRequests;
        // when
        let buffer = draw(&mut app);
        // then
        let body = (2..buffer.area.height)
            .map(|y| row_text(&buffer, y))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            !body.contains("load more pull requests"),
            "load-more row should be hidden while filter is active:\n{body}"
        );
    }

    #[test]
    fn should_render_filter_draft_input_in_footer_when_editing() {
        // given
        let mut app = make_app(vec![commit(0)]);
        app.forge_repository = Some(repo());
        let mut tab = PullRequestsTab::new(Some(repo()));
        tab.start_initial_load();
        tab.apply_initial_load(Ok((vec![pr(1, "alpha", "a")], false)));
        app.pr_tab = tab;
        app.target_tab = crate::app::TargetTab::PullRequests;
        app.pr_filter_draft = Some("alp".to_string());
        // when
        let buffer = draw(&mut app);
        // then — footer (last row) carries `/alp` on the left and apply/cancel on the right
        let footer = row_text(&buffer, buffer.area.height - 1);
        assert!(
            footer.contains("/alp"),
            "expected filter draft in footer, got: {footer:?}"
        );
        assert!(
            footer.contains("apply") && footer.contains("cancel"),
            "expected apply/cancel hint in footer, got: {footer:?}"
        );
    }

    fn pr_filter_app() -> App {
        let mut app = make_app(vec![commit(0)]);
        app.forge_repository = Some(repo());
        let mut tab = PullRequestsTab::new(Some(repo()));
        tab.start_initial_load();
        tab.apply_initial_load(Ok((vec![pr(1, "alpha", "a")], false)));
        app.pr_tab = tab;
        app.target_tab = crate::app::TargetTab::PullRequests;
        app
    }

    #[test]
    fn should_place_filter_cursor_and_right_hint_by_display_width() {
        // given - "é" is two bytes and "界" is two cells
        let mut app = pr_filter_app();
        app.pr_filter_draft = Some("é界".to_string());
        // when
        let backend = TestBackend::new(120, 24);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| render(frame, &mut app))
            .expect("draw frame");
        let cursor = terminal.get_cursor_position().unwrap();
        let buffer = terminal.backend().buffer().clone();
        // then - cursor sits after ` /` plus three cells of draft
        assert_eq!(cursor.x, 5);
        let footer = row_text(&buffer, buffer.area.height - 1);
        assert!(footer.ends_with("esc cancel "), "{footer:?}");
    }

    #[test]
    fn should_clamp_filter_cursor_when_draft_width_exceeds_u16() {
        // given - 65,536 cells would wrap to 0 if narrowed with `as u16`
        let mut app = pr_filter_app();
        app.pr_filter_draft = Some("a".repeat(usize::from(u16::MAX) + 1));
        // when
        let backend = TestBackend::new(120, 24);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| render(frame, &mut app))
            .expect("draw frame");
        // then - cursor is pinned to the last column
        assert_eq!(terminal.get_cursor_position().unwrap().x, 119);
    }

    #[test]
    fn should_measure_committed_pr_filter_hint_by_display_width() {
        // given
        let mut app = pr_filter_app();
        app.pr_tab.set_filter("界界".to_string());
        // when
        let (span, width) = pr_status_hint_span(&app, ratatui::style::Color::Black);
        // then
        assert_eq!(width, UnicodeWidthStr::width(span.content.as_ref()));
    }

    #[test]
    fn should_render_error_state_in_tab_strip_status_slot_when_pr_load_failed() {
        // given
        let mut app = make_app(vec![commit(0)]);
        app.forge_repository = Some(repo());
        let mut tab = PullRequestsTab::new(Some(repo()));
        tab.start_initial_load();
        tab.apply_initial_load(Err("network down".to_string()));
        app.pr_tab = tab;
        app.target_tab = crate::app::TargetTab::PullRequests;
        // when
        let buffer = draw(&mut app);
        // then
        let strip = row_text(&buffer, TAB_STRIP_ROW);
        assert!(
            strip.contains("error") && strip.contains("network down"),
            "expected error in tab-strip status slot, got: {strip:?}"
        );
    }

    #[test]
    fn should_render_full_screen_messages_from_target_selector() {
        let mut app = make_app(vec![commit(0)]);
        app.target_tab = crate::app::TargetTab::PullRequests;
        app.set_error("forge API failure detail");
        app.enter_command_mode();
        app.command_buffer = "messages".to_string();
        crate::handler::handle_command_action(&mut app, crate::input::Action::SubmitInput);

        let buffer = draw(&mut app);
        let rendered = (0..buffer.area.height)
            .map(|y| row_text(&buffer, y))
            .collect::<Vec<_>>()
            .join("\n");

        let width = buffer.area.width;
        let height = buffer.area.height;
        assert_eq!(buffer[(0, 0)].symbol(), "┌");
        assert_eq!(buffer[(width - 1, 0)].symbol(), "┐");
        assert_eq!(buffer[(0, height - 1)].symbol(), "└");
        assert_eq!(buffer[(width - 1, height - 1)].symbol(), "┘");
        assert!(!row_text(&buffer, TAB_STRIP_ROW).contains("Pull Requests"));
        assert!(rendered.contains("Messages"), "got:\n{rendered}");
        assert!(
            rendered.contains("forge API failure detail"),
            "got:\n{rendered}"
        );
    }

    #[test]
    fn should_draw_confirm_prompt_only_while_keys_route_to_it() {
        let render_full = |app: &mut App| {
            let backend = TestBackend::new(120, 24);
            let mut terminal = Terminal::new(backend).unwrap();
            terminal
                .draw(|frame| crate::ui::app_layout::render(frame, app))
                .expect("draw frame");
            let buffer = terminal.backend().buffer().clone();
            (0..buffer.area.height)
                .map(|y| row_text(&buffer, y))
                .collect::<Vec<_>>()
                .join("\n")
        };
        let mut app = make_app(vec![commit(0)]);
        app.enter_confirm_mode(crate::app::ConfirmAction::DeleteSession);
        let rendered = render_full(&mut app);
        assert!(
            rendered.contains("Delete this saved review?"),
            "got:\n{rendered}"
        );

        // A prompt left behind after the mode moved on cannot be answered,
        // so it must not be drawn.
        app.input_mode = InputMode::Normal;
        let rendered = render_full(&mut app);
        assert!(
            !rendered.contains("Delete this saved review?"),
            "got:\n{rendered}"
        );
    }

    #[test]
    fn should_keep_target_selector_behind_command_and_help_overlays() {
        let mut app = make_app(vec![commit(0)]);
        app.target_tab = crate::app::TargetTab::PullRequests;

        app.enter_command_mode();
        app.command_buffer = "mes".to_string();
        let command_buffer = draw(&mut app);
        assert!(row_text(&command_buffer, TAB_STRIP_ROW).contains("Pull Requests"));
        assert!(row_text(&command_buffer, command_buffer.area.height - 1).contains(":mes"));
        crate::handler::handle_command_action(&mut app, crate::input::Action::ExitMode);
        assert_eq!(app.input_mode, InputMode::CommitSelect);

        app.toggle_help();
        let help_buffer = draw(&mut app);
        let rendered = (0..help_buffer.area.height)
            .map(|y| row_text(&help_buffer, y))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(row_text(&help_buffer, TAB_STRIP_ROW).contains("Pull Requests"));
        assert!(rendered.contains("Help"), "got:\n{rendered}");
        app.toggle_help();
        assert_eq!(app.input_mode, InputMode::CommitSelect);
    }

    #[test]
    fn should_render_loading_state_in_tab_strip_status_slot_when_pr_load_in_flight() {
        // given
        let mut app = make_app(vec![commit(0)]);
        app.forge_repository = Some(repo());
        let mut tab = PullRequestsTab::new(Some(repo()));
        tab.start_initial_load();
        app.pr_tab = tab;
        app.target_tab = crate::app::TargetTab::PullRequests;
        // when
        let buffer = draw(&mut app);
        // then
        let strip = row_text(&buffer, TAB_STRIP_ROW);
        assert!(
            strip.contains("loading"),
            "expected loading hint in tab strip, got: {strip:?}"
        );
    }

    #[test]
    fn should_render_spinner_glyph_in_place_of_cursor_for_loading_pr_row() {
        // given
        use crate::app::PrOpenRequest;
        use std::time::Instant;
        let mut app = make_app(vec![commit(0)]);
        app.forge_repository = Some(repo());
        let mut tab = PullRequestsTab::new(Some(repo()));
        tab.start_initial_load();
        tab.apply_initial_load(Ok((
            vec![
                pr(148, "Add forge-backed PR review", "alice"),
                pr(125, "Support fetching/pushing reviews", "ypares"),
            ],
            false,
        )));
        app.pr_tab = tab;
        app.target_tab = crate::app::TargetTab::PullRequests;
        app.pr_open_state = Some(PrOpenRequest {
            repository: repo(),
            pr_number: 148,
            started_at: Instant::now(),
        });
        // when
        let buffer = draw(&mut app);
        // then
        let frames = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
        let lines: Vec<String> = (2..buffer.area.height)
            .map(|y| row_text(&buffer, y))
            .collect();
        let loading_row = lines
            .iter()
            .find(|l| l.contains("#148"))
            .expect("#148 row missing");
        assert!(
            frames.iter().any(|g| loading_row.contains(g)),
            "loading row should contain a spinner glyph: {loading_row:?}"
        );
    }

    #[test]
    fn should_keep_cursor_pointer_on_other_rows_during_loading() {
        // given
        use crate::app::PrOpenRequest;
        use std::time::Instant;
        let mut app = make_app(vec![commit(0)]);
        app.forge_repository = Some(repo());
        let mut tab = PullRequestsTab::new(Some(repo()));
        tab.start_initial_load();
        tab.apply_initial_load(Ok((
            vec![
                pr(148, "Add forge-backed PR review", "alice"),
                pr(125, "Support fetching/pushing reviews", "ypares"),
            ],
            false,
        )));
        if let PullRequestsTab::Loaded { cursor, .. } = &mut tab {
            *cursor = 1;
        }
        app.pr_tab = tab;
        app.target_tab = crate::app::TargetTab::PullRequests;
        app.pr_open_state = Some(PrOpenRequest {
            repository: repo(),
            pr_number: 148,
            started_at: Instant::now(),
        });
        // when
        let buffer = draw(&mut app);
        // then — #125 row keeps the cursor arrow
        let lines: Vec<String> = (2..buffer.area.height)
            .map(|y| row_text(&buffer, y))
            .collect();
        let cursor_row = lines
            .iter()
            .find(|l| l.contains("#125"))
            .expect("#125 row missing");
        assert!(
            cursor_row.contains("\u{25b8}"),
            "cursor row should contain ▸ glyph: {cursor_row:?}"
        );
    }
}

#[cfg(test)]
mod pr_open_spinner_tests {
    use super::pr_open_spinner_glyph;
    use std::time::Duration;

    #[test]
    fn should_advance_braille_frame_every_100ms() {
        // given / when / then
        assert_eq!(pr_open_spinner_glyph(Duration::from_millis(0)), "⠋");
        assert_eq!(pr_open_spinner_glyph(Duration::from_millis(99)), "⠋");
        assert_eq!(pr_open_spinner_glyph(Duration::from_millis(100)), "⠙");
        assert_eq!(pr_open_spinner_glyph(Duration::from_millis(900)), "⠏");
        assert_eq!(pr_open_spinner_glyph(Duration::from_millis(1000)), "⠋");
    }
}
