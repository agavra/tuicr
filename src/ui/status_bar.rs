use std::borrow::Cow;

use ratatui::{
    Frame,
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph},
};
use unicode_width::UnicodeWidthStr;

use crate::app::{App, DiffSource, InputMode, Message, MessageType};
use crate::input::KeyContext;
use crate::theme::Theme;
use crate::ui::commit_row::CURSOR_GLYPH;
use crate::ui::styles;

/// Maximum visible completion candidates in the command prompt popup.
const COMMAND_COMPLETION_MAX_ROWS: usize = 7;

pub fn build_message_span(message: Option<&Message>, theme: &Theme) -> (Span<'static>, usize) {
    if let Some(msg) = message {
        let (fg, bg) = match msg.message_type {
            MessageType::Info => (theme.message_info_fg, theme.message_info_bg),
            MessageType::Warning => (theme.message_warning_fg, theme.message_warning_bg),
            MessageType::Error => (theme.message_error_fg, theme.message_error_bg),
        };
        let detail = msg.content.replace(['\n', '\r'], " ");
        let content = if msg.message_type == MessageType::Error {
            format!(" [:messages] {detail} ")
        } else {
            format!(" {detail} ")
        };
        let width = content.width();
        (
            Span::styled(
                content,
                Style::default().fg(fg).bg(bg).add_modifier(Modifier::BOLD),
            ),
            width,
        )
    } else {
        (Span::raw(""), 0)
    }
}

pub fn build_right_aligned_spans<'a>(
    mut left_spans: Vec<Span<'a>>,
    message_span: Span<'a>,
    message_width: usize,
    total_width: usize,
) -> Vec<Span<'a>> {
    let left_width: usize = left_spans.iter().map(|s| s.content.width()).sum();
    let padding_width = total_width.saturating_sub(left_width + message_width);
    let padding = Span::raw(" ".repeat(padding_width));

    left_spans.push(padding);
    if message_width > 0 {
        left_spans.push(message_span);
    }
    left_spans
}

pub fn render_header(frame: &mut Frame, app: &App, area: Rect) {
    let theme = &app.theme;
    let in_pr_mode = matches!(app.diff_source, DiffSource::PullRequest(_));

    let brand = Span::styled(
        " tuicr ",
        Style::default()
            .fg(theme.fg_primary)
            .add_modifier(Modifier::BOLD),
    );

    // Right-cluster: source/context chunks, bullet-separated. PR mode leads
    // with a `PR Mode` tag; otherwise we show `<vcs>:<branch> · <source>`.
    let mut chunks: Vec<String> = Vec::new();
    if in_pr_mode {
        chunks.push("PR Mode".to_string());
    } else {
        let vcs_type = &app.vcs_info.vcs_type;
        let branch = app.vcs_info.branch_name.as_deref().unwrap_or("detached");
        chunks.push(format!("{vcs_type}:{branch}"));
    }
    if let Some(source) = header_source_chunk(app) {
        chunks.push(source);
    }
    if app.is_single_file_view {
        chunks.push("FOCUS".to_string());
    }
    if let Some(slug) = app.session_slug() {
        chunks.push(slug);
    }
    if app.is_pristine_mode {
        // The pristine session key has shape `pristine:<head_or_none>:<hash>`,
        // so the middle segment is the short SHA of the HEAD we're reviewing.
        // "none" renders as `uncommitted` so empty repos read sensibly. A
        // missing prefix falls back to `?` rather than crashing the chip.
        let head_label = app
            .vcs_info
            .head_commit
            .strip_prefix("pristine:")
            .and_then(|rest| rest.split(':').next())
            .map(|raw| if raw == "none" { "uncommitted" } else { raw })
            .unwrap_or("?");
        chunks.push(format!(
            "PRISTINE \u{00b7} {} \u{00b7} {} files",
            head_label,
            app.diff_files.len()
        ));
    }
    let source_text = if chunks.is_empty() {
        String::new()
    } else {
        format!(" {} ", chunks.join(" \u{00b7} "))
    };
    let source_width = source_text.width();
    let source_span = Span::styled(source_text, Style::default().fg(theme.fg_secondary));

    let (update_span, update_width) = match app.update_info.as_ref() {
        Some(info) if info.update_available => {
            let text = format!(" v{} available ", info.latest_version);
            let width = text.width();
            (
                Span::styled(
                    text,
                    Style::default()
                        .fg(theme.update_badge_fg)
                        .bg(theme.update_badge_bg)
                        .add_modifier(Modifier::BOLD),
                ),
                width,
            )
        }
        Some(info) if info.is_ahead => {
            let text = format!(" unreleased v{} ", info.current_version);
            let width = text.width();
            (
                Span::styled(
                    text,
                    Style::default()
                        .fg(theme.update_badge_fg)
                        .bg(theme.update_badge_bg)
                        .add_modifier(Modifier::BOLD),
                ),
                width,
            )
        }
        _ => (Span::raw(""), 0),
    };

    let total_width = area.width as usize;
    let brand_width = brand.content.width();

    // When the diff is the only pane it has no frame/title row, so fold the
    // current file name (left, after the brand) and its diff stats (right,
    // after the source cluster) into this single header line.
    let sole = app.is_diff_sole_pane();
    let (stat_spans, stat_width): (Vec<Span>, usize) = if sole {
        let line = crate::ui::diff_view::diff_stat_title(app);
        let w = line.spans.iter().map(|s| s.content.width()).sum::<usize>();
        (line.spans, w)
    } else {
        (Vec::new(), 0)
    };

    let right_width = source_width + stat_width + update_width;

    let (file_span, file_width) = if sole {
        let label = if app.is_cursor_in_overview() || app.current_file_path().is_none() {
            "Overview".to_string()
        } else {
            app.current_file_path()
                .map(|p| p.display().to_string())
                .unwrap_or_default()
        };
        // Leave a two-column minimum gap between the file name and the right
        // cluster; truncate the path (keeping the basename) to whatever fits.
        let avail = total_width.saturating_sub(brand_width + right_width + 2);
        let label = crate::ui::text_utils::truncate_path_smart(&label, avail);
        let text = format!(" {label} ");
        let width = text.width();
        (
            Some(Span::styled(
                text,
                Style::default()
                    .fg(theme.fg_secondary)
                    .add_modifier(Modifier::BOLD),
            )),
            width,
        )
    } else {
        (None, 0)
    };

    let pad_width = total_width.saturating_sub(brand_width + file_width + right_width);

    let mut spans = vec![brand];
    if let Some(file_span) = file_span {
        spans.push(file_span);
    }
    spans.push(Span::raw(" ".repeat(pad_width)));
    spans.push(source_span);
    spans.extend(stat_spans);
    if update_width > 0 {
        spans.push(update_span);
    }

    frame.render_widget(
        Paragraph::new(Line::from(spans)).style(styles::status_bar_style(theme)),
        area,
    );
}

/// Short form of the HEAD sha, or `None` when there is no real commit to name.
///
/// Snapshot backends and pristine sessions store synthetic keys rather than
/// SHAs (`WorkingCopyModel::has_head_commit`). An empty repository has no HEAD
/// at all.
fn head_commit_label(app: &App) -> Option<String> {
    if app.is_pristine_mode || !app.vcs.working_copy_model().has_head_commit() {
        return None;
    }
    let head = app.vcs_info.head_commit.as_str();
    (!head.is_empty()).then(|| crate::slug::short_sha(head))
}

/// Suffix a working-tree label with the commit being diffed against.
fn with_head_commit(label: &str, app: &App) -> String {
    match head_commit_label(app) {
        Some(head) => format!("{label} \u{00b7} commit {head}"),
        None => label.to_string(),
    }
}

/// Short, lowercase description of the active review source, including the
/// commit it is diffed against. Returns `None` only when there is nothing to
/// add beyond `vcs:branch`, which now means an empty repository.
fn header_source_chunk(app: &App) -> Option<String> {
    match &app.diff_source {
        // The working-tree family all diff against HEAD but never named it, so
        // the commit under review was only visible via `-r <sha>`. The
        // commit-range arms below already identify their own revision.
        DiffSource::WorkingTree => head_commit_label(app).map(|head| format!("commit {head}")),
        DiffSource::Staged => Some(with_head_commit("staged", app)),
        DiffSource::Unstaged => Some(with_head_commit("unstaged", app)),
        DiffSource::StagedAndUnstaged => Some(with_head_commit("staged + unstaged", app)),
        DiffSource::CommitRange(commits) => {
            if commits.len() == 1 {
                Some(format!("commit {}", crate::slug::short_sha(&commits[0])))
            } else {
                Some(
                    app.commit_selection_summary()
                        .unwrap_or_else(|| format!("{} commits", commits.len())),
                )
            }
        }
        DiffSource::StagedUnstagedAndCommits(commits) => {
            if commits.len() == 1 {
                Some(format!(
                    "staged + unstaged + commit {}",
                    crate::slug::short_sha(&commits[0])
                ))
            } else {
                Some(format!("staged + unstaged + {} commits", commits.len()))
            }
        }
        DiffSource::Piped => Some("piped diff".to_string()),
        DiffSource::PullRequest(pr) => {
            let slug = pr.key.repository.display_name();
            let trimmed_title = if pr.title.width() > 60 {
                let truncated = crate::ui::text_utils::prefix_within_width(&pr.title, 59);
                format!("{truncated}\u{2026}")
            } else {
                pr.title.clone()
            };
            let mut s = format!(
                "{slug}#{number} \u{00b7} {trimmed_title}",
                number = pr.key.number
            );
            if app.pr_commits.len() > 1
                && let Some(summary) = app.commit_selection_summary()
            {
                s.push_str(&format!(" \u{00b7} {summary}"));
            }
            Some(s)
        }
    }
}

/// The status-bar hint line for a keymap context.
pub(crate) fn key_hints(app: &App, context: KeyContext) -> String {
    use crate::input::Action as A;
    let down_up = [A::CursorDown(1), A::CursorUp(1)];
    let items: &[(&[A], &str)] = match context {
        KeyContext::FileTree => &[
            (&down_up, "move"),
            (&[A::Select], "open"),
            (
                &[A::FileTreeFilterInclude, A::FileTreeFilterExclude],
                "filter",
            ),
            (&[A::FileTreeClearInclude, A::FileTreeClearExclude], "clear"),
            (&[A::EnterSearchMode], "search"),
            (&[A::ToggleReviewed], "reviewed"),
        ],
        KeyContext::Normal | KeyContext::Diff | KeyContext::Comments | KeyContext::Commits => &[
            (&down_up, "scroll"),
            (&[A::PrevFile, A::NextFile], "file"),
            (&[A::NextComment, A::PrevComment], "comment"),
            (&[A::ToggleReviewed], "file"),
            (&[A::ToggleHunkReviewed], "hunk"),
            (&[A::AddLineComment], "comment"),
            (&[A::ToggleHelp], "help"),
        ],
        KeyContext::Help => &[
            (&[A::EnterSearchMode], "search"),
            (&[A::SearchNext, A::SearchPrev], "match"),
            (&[A::ToggleHelp], "close"),
        ],
        KeyContext::Messages => &[(&down_up, "scroll"), (&[A::ToggleHelp], "close")],
        KeyContext::Summary => &[
            (&down_up, "select"),
            (&[A::DeleteComment], "delete"),
            (&[A::Select], "jump"),
            (&[A::ExitMode], "close"),
        ],
        KeyContext::Confirm => &[(&[A::ConfirmYes], "yes"), (&[A::ConfirmNo], "no")],
        KeyContext::Targets => &[
            (&down_up, "navigate"),
            (&[A::ToggleSelect], "select"),
            (&[A::Select], "confirm"),
            (&[A::ExitMode], "back"),
        ],
        KeyContext::Visual => &[
            (&down_up, "extend"),
            (&[A::AddRangeComment], "comment"),
            (&[A::AddRangeSuggestion], "suggest"),
            (&[A::CopySelection], "yank"),
            (&[A::ExitMode], "cancel"),
        ],
        KeyContext::SubmitResolver => &[
            (&down_up, "move"),
            (&[A::Select], "toggle"),
            (&[A::SubmitResolverAdvance], "submit"),
            (&[A::ExitMode], "cancel"),
        ],
        KeyContext::SubmitConfirm => &[(&[A::ConfirmYes], "submit"), (&[A::ConfirmNo], "cancel")],
        KeyContext::SubmitPicker => &[
            (&down_up, "move"),
            (&[A::Select], "submit"),
            (&[A::ExitMode], "cancel"),
        ],
        KeyContext::ThemePicker => &[
            (&down_up, "move"),
            (&[A::Select], "apply"),
            (&[A::EnterSearchMode], "filter"),
            (&[A::ExitMode], "cancel"),
        ],
        KeyContext::FilePicker => &[
            (&down_up, "move"),
            (&[A::Select], "open"),
            (&[A::EnterSearchMode], "filter"),
            (&[A::ExitMode], "cancel"),
        ],
        KeyContext::ApplyReview => &[
            (&down_up, "move"),
            (&[A::Select], "apply marks"),
            (&[A::EnterSearchMode], "filter"),
            (&[A::ExitMode], "cancel"),
        ],
        KeyContext::Global => &[],
    };
    hint_line(app, context, items)
}

/// A hint line (`   j/k move · ↵ open`) with the keys bound to each item.
/// Unbound items are left out.
pub(crate) fn hint_line(
    app: &App,
    context: KeyContext,
    items: &[(&[crate::input::Action], &str)],
) -> String {
    let mut line = String::new();
    for (actions, label) in items {
        let Some(keys) = hint_keys(app, context, actions) else {
            continue;
        };
        line.push_str(if line.is_empty() { "   " } else { " \u{00b7} " });
        line.push_str(&keys);
        line.push(' ');
        line.push_str(label);
    }
    line
}

/// Hints for a title or a popup footer: the keys bound to each item,
/// `after_keys`, then its text (`j/k scroll, / search`).
/// Unbound items are left out.
pub(crate) fn hint_list(
    app: &App,
    context: KeyContext,
    items: &[(&[crate::input::Action], &str)],
    after_keys: &str,
    between: &str,
) -> String {
    let hints: Vec<String> = items
        .iter()
        .filter_map(|(actions, text)| {
            let keys = app.keymap.try_label(context, actions, app.leader_key)?;
            Some(format!("{keys}{after_keys}{text}"))
        })
        .collect();
    hints.join(between)
}

/// The keys bound to `actions`, as a hint spells them.
/// `None` when no key is bound.
fn hint_keys(app: &App, context: KeyContext, actions: &[crate::input::Action]) -> Option<String> {
    let keys = app.keymap.try_label(context, actions, app.leader_key)?;
    // Two cases of one action's key (`y/Y`) read as one key in a hint.
    let parts: Vec<&str> = keys.split('/').collect();
    let keys = parts
        .iter()
        .filter(|part| {
            let lower = part.to_lowercase();
            actions.len() > 1 || *part == &lower || !parts.contains(&lower.as_str())
        })
        .copied()
        .collect::<Vec<_>>()
        .join("/");
    Some(
        keys.replace("Enter", "\u{21b5}")
            .replace("Esc", "esc")
            .replace("Space", "space"),
    )
}

pub fn render_status_bar(frame: &mut Frame, app: &App, area: Rect) {
    let theme = &app.theme;

    // In command/search mode, show the input on the left (vim-style)
    let left_spans = if matches!(app.input_mode, InputMode::Command | InputMode::Search) {
        let prefix = if app.input_mode == InputMode::Command {
            ":"
        } else {
            "/"
        };
        let buffer = if app.input_mode == InputMode::Command {
            &app.command_buffer
        } else {
            &app.search_buffer
        };
        let command_text = format!("{prefix}{buffer}");
        vec![Span::styled(
            command_text,
            Style::default().fg(theme.fg_primary),
        )]
    } else {
        let mode_str = match app.input_mode {
            InputMode::Normal => {
                if let Some(count) = app.pending_count {
                    format!(" NORMAL {count} ")
                } else {
                    " NORMAL ".to_string()
                }
            }
            InputMode::Command => " COMMAND ".to_string(),
            InputMode::Search => " SEARCH ".to_string(),
            InputMode::Comment => " COMMENT ".to_string(),
            InputMode::Help => " HELP ".to_string(),
            InputMode::MessageDetails => " ERROR ".to_string(),
            InputMode::Summary => " SUMMARY ".to_string(),
            InputMode::Confirm => " CONFIRM ".to_string(),
            InputMode::CommitSelect => " SELECT ".to_string(),
            InputMode::VisualSelect => {
                if let Some((range, _)) = app.visual_selection_line_range() {
                    if range.is_single() {
                        format!(" VISUAL L{} ", range.start)
                    } else {
                        format!(" VISUAL L{}-L{} ", range.start, range.end)
                    }
                } else {
                    " VISUAL ".to_string()
                }
            }
            InputMode::SubmitResolver => " RESOLVE ".to_string(),
            InputMode::SubmitConfirm => " SUBMIT ".to_string(),
            InputMode::SubmitActionPicker => " SUBMIT ".to_string(),
            InputMode::ThemePicker => " THEME ".to_string(),
            InputMode::FilePicker => " FILES ".to_string(),
            InputMode::ApplyReview => " APPLY ".to_string(),
        };

        let mode_span = Span::styled(mode_str, styles::mode_style(theme));

        let hints: Cow<'static, str> = if app.message.is_some() {
            Cow::Borrowed("")
        } else if app.file_tree_prompt_editing() {
            // File-tree prompts are a sub-state of Normal, so the mode chip
            // still reads NORMAL; the hint is what tells the user Enter/Esc
            // are the way out.
            Cow::Borrowed("   \u{21b5} apply \u{00b7} esc cancel")
        } else if app.apply_review_filtering() {
            Cow::Borrowed("   ↑/↓ move · ↵ apply marks · esc cancel filter")
        } else if app.file_picker_filtering() {
            Cow::Borrowed(
                "   \u{2191}/\u{2193} move \u{00b7} \u{21b5} open \u{00b7} esc cancel filter",
            )
        } else if app.theme_picker_filtering() {
            Cow::Borrowed("   \u{21b5} apply filter \u{00b7} esc cancel filter")
        } else {
            match app.input_mode {
                InputMode::Command => {
                    Cow::Borrowed("   tab complete \u{00b7} \u{21b5} execute \u{00b7} esc cancel")
                }
                InputMode::Search => Cow::Borrowed("   \u{21b5} search \u{00b7} esc cancel"),
                InputMode::Comment if !app.comment_vim_enabled => {
                    Cow::Borrowed("   ↑/↓ row \u{00b7} ctrl-s save \u{00b7} esc cancel")
                }
                InputMode::Comment => Cow::Borrowed("   ctrl-s save \u{00b7} esc cancel"),
                // The selector's PR filter prompt has no context of its own.
                _ => Cow::Owned(key_hints(
                    app,
                    app.key_context().unwrap_or(KeyContext::Targets),
                )),
            }
        };
        let hints_span = Span::styled(hints, Style::default().fg(theme.fg_secondary));

        let mut spans = vec![mode_span, hints_span];
        if app.input_mode == InputMode::Normal
            && app.message.is_none()
            && let Some((current, total)) = app.search_match_position()
        {
            spans.push(Span::styled(
                format!("   [{current}/{total}]"),
                Style::default().fg(theme.fg_secondary),
            ));
        }
        spans
    };

    // Right-aligned slot priority: active message > pr-flow spinners
    // (submit/reload/range) > remote-comments loading hint > modified
    // indicator. Surfaces the most important transient state without
    // crowding the hints on the left.
    let (right_span, right_width) = if app.message.is_some() {
        build_message_span(app.message.as_ref(), theme)
    } else if let Some(submit) = app.pr_submit_state.as_ref() {
        use crate::forge::submit::SubmitEvent;
        let glyph = crate::ui::selector::pr_open_spinner_glyph(submit.started_at.elapsed());
        let label = match submit.event {
            SubmitEvent::Draft if submit.repository.kind.supports_pending_reviews() => {
                "Pushing pending review…"
            }
            SubmitEvent::Draft => "Publishing comments…",
            _ => "Submitting review…",
        };
        let content = format!(" {glyph} {label} ");
        let width = content.chars().count();
        (
            Span::styled(
                content,
                Style::default()
                    .fg(theme.message_info_fg)
                    .bg(theme.message_info_bg)
                    .add_modifier(Modifier::BOLD),
            ),
            width,
        )
    } else if let Some(reload) = app.pr_reload_state.as_ref() {
        let glyph = crate::ui::selector::pr_open_spinner_glyph(reload.started_at.elapsed());
        let content = format!(" {glyph} Reloading PR… ");
        let width = content.chars().count();
        (
            Span::styled(
                content,
                Style::default()
                    .fg(theme.message_info_fg)
                    .bg(theme.message_info_bg)
                    .add_modifier(Modifier::BOLD),
            ),
            width,
        )
    } else if let Some(range) = app.pr_range_reload_state.as_ref() {
        let glyph = crate::ui::selector::pr_open_spinner_glyph(range.started_at.elapsed());
        let content = format!(" {glyph} Loading range diff… ");
        let width = content.chars().count();
        (
            Span::styled(
                content,
                Style::default()
                    .fg(theme.message_info_fg)
                    .bg(theme.message_info_bg)
                    .add_modifier(Modifier::BOLD),
            ),
            width,
        )
    } else if app.forge_review_threads_loading {
        let content = " loading remote comments\u{2026} ".to_string();
        let width = content.chars().count();
        (
            Span::styled(content, Style::default().fg(theme.fg_dim)),
            width,
        )
    } else if app.dirty {
        let content = " \u{2022} modified ".to_string();
        let width = content.chars().count();
        (
            Span::styled(content, Style::default().fg(theme.pending)),
            width,
        )
    } else {
        (Span::raw(""), 0)
    };
    let total_width = area.width as usize;
    let spans = build_right_aligned_spans(left_spans, right_span, right_width, total_width);

    let line = Line::from(spans);

    let status = Paragraph::new(line)
        .style(styles::status_bar_style(theme))
        .block(Block::default());

    frame.render_widget(status, area);
}

pub fn render_command_completion_popup(frame: &mut Frame, app: &App, status_area: Rect) {
    if app.input_mode != InputMode::Command {
        return;
    }
    let Some(completion) = app.command_completion.as_ref() else {
        return;
    };
    if completion.matches.is_empty() || status_area.y < 3 || status_area.width < 4 {
        return;
    }

    let available_rows = status_area.y.saturating_sub(2) as usize;
    let visible_rows = completion
        .matches
        .len()
        .min(COMMAND_COMPLETION_MAX_ROWS)
        .min(available_rows);
    if visible_rows == 0 {
        return;
    }

    let selected = completion
        .selected
        .min(completion.matches.len().saturating_sub(1));
    let start = completion_window_start(selected, completion.matches.len(), visible_rows);
    let end = start + visible_rows;
    let visible_matches = &completion.matches[start..end];
    let content_width = visible_matches
        .iter()
        .map(|command| command.chars().count())
        .max()
        .unwrap_or(0)
        + 2;
    let popup_width = (content_width as u16 + 2).min(status_area.width);
    if popup_width == 0 {
        return;
    }

    let popup_height = visible_rows as u16 + 2;
    let popup_area = Rect {
        x: status_area.x,
        y: status_area.y.saturating_sub(popup_height),
        width: popup_width,
        height: popup_height,
    };

    let rows: Vec<Line<'_>> = visible_matches
        .iter()
        .enumerate()
        .map(|(offset, command)| {
            let idx = start + offset;
            let marker = if idx == selected { CURSOR_GLYPH } else { " " };
            let style = if idx == selected {
                styles::selected_style(&app.theme)
            } else {
                Style::default().fg(app.theme.fg_secondary)
            };
            Line::from(vec![
                Span::styled(marker, styles::selection_marker_style(&app.theme, style)),
                Span::styled(format!(" {command}"), style),
            ])
        })
        .collect();

    frame.render_widget(Clear, popup_area);
    frame.render_widget(
        Paragraph::new(rows)
            .style(styles::panel_style(&app.theme))
            .block(Block::default().borders(Borders::ALL)),
        popup_area,
    );
}

fn completion_window_start(selected: usize, match_count: usize, visible_rows: usize) -> usize {
    if visible_rows >= match_count {
        return 0;
    }
    let half = visible_rows / 2;
    selected
        .saturating_sub(half)
        .min(match_count.saturating_sub(visible_rows))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_message(message_type: MessageType) -> Message {
        Message {
            content: "hello".to_string(),
            message_type,
            expires_at: None,
        }
    }

    #[test]
    fn should_style_messages_using_theme_fields_per_type() {
        let theme = Theme::dark();
        let rows: [(MessageType, ratatui::style::Color, ratatui::style::Color); 3] = [
            (
                MessageType::Info,
                theme.message_info_fg,
                theme.message_info_bg,
            ),
            (
                MessageType::Warning,
                theme.message_warning_fg,
                theme.message_warning_bg,
            ),
            (
                MessageType::Error,
                theme.message_error_fg,
                theme.message_error_bg,
            ),
        ];
        for (mt, fg, bg) in rows {
            let is_info = matches!(mt, MessageType::Info);
            let (span, width) = build_message_span(Some(&test_message(mt)), &theme);
            assert_eq!(span.style.fg, Some(fg), "fg check");
            assert_eq!(span.style.bg, Some(bg), "bg check");
            if is_info {
                assert_eq!(width, " hello ".len(), "info width");
            }
        }
    }

    #[test]
    fn should_return_empty_span_when_message_is_none() {
        let theme = Theme::dark();
        let (span, width) = build_message_span(None, &theme);
        assert_eq!(span.content.as_ref(), "");
        assert_eq!(width, 0);
    }

    #[test]
    fn should_place_completion_window_per_cursor_and_capacity() {
        let rows: &[(usize, usize, usize, usize)] = &[
            // (cursor, total, window, expected_start)
            (5, 12, 7, 2),  // center
            (1, 12, 7, 0),  // pin top
            (10, 12, 7, 5), // pin bottom
            (3, 5, 7, 0),   // all rows fit
        ];
        for (cursor, total, window, expected) in rows {
            assert_eq!(
                completion_window_start(*cursor, *total, *window),
                *expected,
                "cursor={cursor} total={total} window={window}"
            );
        }
    }
}

#[cfg(test)]
mod header_snapshot_tests {
    //! Render-snapshot coverage for the status bar header in PR mode.
    //! Drives the full `render_header` against ratatui's `TestBackend`
    //! and asserts on the produced character grid.

    use crate::app::{App, DiffSource, InputMode, PullRequestDiffSource};
    use crate::error::Result as TuicrResult;
    use crate::error::TuicrError;
    use crate::forge::traits::{ForgeRepository, PrSessionKey};
    use crate::model::{DiffFile, DiffLine, FileStatus, ReviewSession, SessionDiffSource};
    use crate::syntax::SyntaxHighlighter;
    use crate::theme::Theme;
    use crate::vcs::traits::{VcsBackend, VcsInfo, VcsType, WorkingCopyModel};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::buffer::Buffer;
    use std::path::{Path, PathBuf};
    use unicode_width::UnicodeWidthStr;

    struct NoopVcs {
        info: VcsInfo,
        model: WorkingCopyModel,
    }
    impl VcsBackend for NoopVcs {
        fn info(&self) -> &VcsInfo {
            &self.info
        }
        fn working_copy_model(&self) -> WorkingCopyModel {
            self.model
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
        fn file_line_count(
            &self,
            _file_path: &Path,
            _file_status: FileStatus,
            _ref_commit: Option<&str>,
        ) -> TuicrResult<u32> {
            Ok(0)
        }
    }

    fn pr_source(closed: bool, merged: bool) -> PullRequestDiffSource {
        PullRequestDiffSource {
            key: PrSessionKey::new(
                ForgeRepository::github("github.com", "agavra", "tuicr"),
                125,
                "abcdef0123456789".to_string(),
            ),
            base_sha: "1234567890abcdef".to_string(),
            title: "Add forge-backed PR review".to_string(),
            url: "https://github.com/agavra/tuicr/pull/125".to_string(),
            head_ref_name: "reviews".to_string(),
            base_ref_name: "main".to_string(),
            state: if closed { "CLOSED" } else { "OPEN" }.to_string(),
            closed,
            merged,
        }
    }

    fn build_pr_app(pr: PullRequestDiffSource) -> App {
        let vcs_info = VcsInfo {
            root_path: PathBuf::from("forge:github.com/agavra/tuicr"),
            head_commit: pr.key.head_sha.clone(),
            branch_name: Some(pr.head_ref_name.clone()),
            vcs_type: VcsType::File,
        };
        let mut session = ReviewSession::new(
            vcs_info.root_path.clone(),
            pr.key.head_sha.clone(),
            Some(pr.head_ref_name.clone()),
            SessionDiffSource::PullRequest,
        );
        session.pr_session_key = Some(pr.key.clone());
        App::build(
            Box::new(NoopVcs {
                info: vcs_info.clone(),
                model: WorkingCopyModel::Snapshot,
            }),
            vcs_info,
            Theme::dark(),
            None,
            false,
            Vec::new(),
            session,
            DiffSource::PullRequest(Box::new(pr)),
            InputMode::Normal,
            Vec::new(),
            None,
            None,
        )
        .expect("build pr app")
    }

    fn draw_header(app: &App) -> Buffer {
        let backend = TestBackend::new(140, 3);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                let area = frame.area();
                super::render_header(frame, app, area);
            })
            .expect("draw frame");
        terminal.backend().buffer().clone()
    }

    fn draw_app(app: &mut App, width: u16, height: u16) -> Buffer {
        let backend = TestBackend::new(width, height);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| crate::ui::render(frame, app))
            .expect("draw frame");
        terminal.backend().buffer().clone()
    }

    fn row_text(buffer: &Buffer, y: u16) -> String {
        (0..buffer.area.width)
            .map(|x| buffer[(x, y)].symbol().to_string())
            .collect()
    }

    #[test]
    fn should_make_full_long_error_accessible_from_status_bar() {
        let mut app = build_pr_app(pr_source(false, false));
        app.set_error(
            "Submit failed: GitHub command failed: gh: Unprocessable Entity (HTTP 422)\n\
             {\"message\":\"Unprocessable Entity\",\"errors\":[\"Review Can not approve your own pull request\"]}",
        );

        let status = draw_app(&mut app, 60, 12);
        assert!(
            row_text(&status, 11).contains("[:messages]"),
            "status bar should advertise full error details"
        );

        app.open_message_details();
        let buffer = draw_app(&mut app, 60, 12);
        let rendered = (0..buffer.area.height)
            .map(|y| row_text(&buffer, y))
            .collect::<Vec<_>>()
            .join("\n");
        let compact = rendered
            .replace('│', " ")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");

        assert!(
            compact.contains("Submit failed: GitHub command failed: gh: Unprocessable Entity"),
            "error prefix should remain visible, got:\n{rendered}"
        );

        app.help_scroll_to_bottom();
        let buffer = draw_app(&mut app, 60, 12);
        let rendered = (0..buffer.area.height)
            .map(|y| row_text(&buffer, y))
            .collect::<Vec<_>>()
            .join("\n");
        let compact = rendered
            .replace('│', " ")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        assert!(
            compact.contains("Review Can not approve your own pull request"),
            "full error detail should remain reachable, got:\n{rendered}"
        );
    }

    #[test]
    fn should_scroll_to_end_of_oversized_error_details() {
        let mut app = build_pr_app(pr_source(false, false));
        app.set_error(format!(
            "Submit failed: {}UNIQUE_END",
            "long error ".repeat(200)
        ));
        app.open_message_details();

        let _ = draw_app(&mut app, 60, 12);
        app.help_scroll_to_bottom();
        let buffer = draw_app(&mut app, 60, 12);
        let rendered = (0..buffer.area.height)
            .map(|y| row_text(&buffer, y))
            .collect::<Vec<_>>()
            .join("\n");

        assert!(
            rendered.contains("UNIQUE_END"),
            "last error detail should be reachable, got:\n{rendered}"
        );
    }

    #[test]
    fn should_scroll_error_details_with_mouse_wheel() {
        let mut app = build_pr_app(pr_source(false, false));
        app.set_error(format!("failed: {}", "long error ".repeat(200)));
        app.open_message_details();
        let _ = draw_app(&mut app, 60, 12);

        crate::handler::handle_mouse_event(
            &mut app,
            crossterm::event::MouseEvent {
                kind: crossterm::event::MouseEventKind::ScrollDown,
                column: 0,
                row: 0,
                modifiers: crossterm::event::KeyModifiers::NONE,
            },
        );

        assert!(app.help_state.scroll_offset > 0);
    }

    #[test]
    fn should_open_error_details_with_messages_command_and_close_to_normal_mode() {
        let mut app = build_pr_app(pr_source(false, false));
        app.input_mode = InputMode::Command;
        app.command_buffer = "messages".to_string();
        app.set_error("failed to load target");

        crate::handler::handle_command_action(&mut app, crate::input::Action::SubmitInput);
        assert_eq!(app.input_mode, InputMode::MessageDetails);
        app.toggle_help();

        assert_eq!(app.input_mode, InputMode::Normal);
    }

    #[test]
    fn should_reset_scroll_when_another_error_replaces_the_open_message() {
        let mut app = build_pr_app(pr_source(false, false));
        app.set_error(format!("failed: {}", "long error ".repeat(200)));
        app.open_message_details();
        let _ = draw_app(&mut app, 60, 12);
        app.help_scroll_to_bottom();
        assert!(app.help_state.scroll_offset > 0);

        app.set_error("replacement error");

        assert_eq!(app.input_mode, InputMode::MessageDetails);
        assert_eq!(app.help_state.scroll_offset, 0);
    }

    #[test]
    fn should_report_when_messages_command_has_no_current_error() {
        let mut app = build_pr_app(pr_source(false, false));
        app.input_mode = InputMode::Command;
        app.command_buffer = "messages".to_string();

        crate::handler::handle_command_action(&mut app, crate::input::Action::SubmitInput);

        assert_eq!(app.input_mode, InputMode::Normal);
        assert_eq!(
            app.message.as_ref().map(|message| message.content.as_str()),
            Some("No current error")
        );
    }

    #[test]
    fn should_close_error_details_when_a_non_error_replaces_the_message() {
        let mut app = build_pr_app(pr_source(false, false));
        app.set_error("request failed");
        app.open_message_details();

        app.set_message("request recovered");

        assert_eq!(app.input_mode, InputMode::Normal);
    }

    #[test]
    fn should_render_pr_mode_header_with_slug_number_and_title() {
        // given a PR-mode app for agavra/tuicr#125
        let app = build_pr_app(pr_source(false, false));
        // when
        let buffer = draw_header(&app);
        // then — brand on the left, then bullet-separated PR Mode tag,
        // slug#number, and title in the right cluster.
        let line = row_text(&buffer, 0);
        assert!(line.contains("tuicr"), "got: {line:?}");
        assert!(line.contains("PR Mode"), "got: {line:?}");
        assert!(line.contains("agavra/tuicr#125"), "got: {line:?}");
        assert!(line.contains("Add forge-backed PR review"), "got: {line:?}");
    }

    // Read-only badges are no longer shown in the header: the `PR Mode`
    // tag itself signals the user is on a forge-managed review; whether
    // the PR is open/closed/merged is left to the submit flow to surface
    // (the submit action errors with a clear message). These tests now
    // assert the simpler invariant: closed/merged still show `PR Mode`
    // but don't add a `read only` chip.

    #[test]
    fn should_not_show_read_only_badge_for_any_pr_state() {
        // (closed, merged, expect_pr_mode)
        let rows: &[(bool, bool, bool)] = &[
            (true, false, true),   // closed PR
            (false, true, true),   // merged PR
            (false, false, false), // open PR (original only checked no badge)
        ];
        for (closed, merged, expect_pr_mode) in rows {
            let app = build_pr_app(pr_source(*closed, *merged));
            let buffer = draw_header(&app);
            let line = row_text(&buffer, 0);
            assert!(
                !line.contains("read only"),
                "closed={closed} merged={merged}, got: {line:?}"
            );
            if *expect_pr_mode {
                assert!(
                    line.contains("PR Mode"),
                    "closed={closed} merged={merged}, got: {line:?}"
                );
            }
        }
    }

    #[test]
    fn should_fold_file_and_stats_into_header_when_diff_is_sole_pane() {
        // given a PR app with no other panes (file list hidden, no commit pane)
        let mut app = build_pr_app(pr_source(false, false));
        app.show_file_list = false;
        assert!(app.is_diff_sole_pane());
        // when
        let buffer = draw_header(&app);
        // then: the diff title row is gone; its file label + stats fold into
        // this header line (no diff files -> "Overview" and +0/-0).
        let line = row_text(&buffer, 0);
        assert!(line.contains("PR Mode"), "got: {line:?}");
        assert!(line.contains("Overview"), "got: {line:?}");
        assert!(line.contains("+0") && line.contains("-0"), "got: {line:?}");
    }

    #[test]
    fn should_not_fold_file_into_header_when_other_panes_visible() {
        // given the file list is visible -> diff keeps its own framed title
        let mut app = build_pr_app(pr_source(false, false));
        app.show_file_list = true;
        assert!(!app.is_diff_sole_pane());
        // when
        let buffer = draw_header(&app);
        // then the header does not carry the file label
        let line = row_text(&buffer, 0);
        assert!(!line.contains("Overview"), "got: {line:?}");
    }

    fn fake_pr_commit(oid: &str, summary: &str) -> crate::forge::traits::PullRequestCommit {
        crate::forge::traits::PullRequestCommit {
            oid: oid.to_string(),
            short_oid: oid[..7.min(oid.len())].to_string(),
            summary: summary.to_string(),
            body: None,
            author: "Alice".to_string(),
            timestamp: None,
        }
    }

    #[test]
    fn should_render_n_of_m_commits_when_subset_selected() {
        // given a 3-commit PR with a two-commit subrange selected
        let mut app = build_pr_app(pr_source(false, false));
        app.pr_commits = vec![
            fake_pr_commit("aaaaaaa1", "third"),
            fake_pr_commit("bbbbbbb2", "second"),
            fake_pr_commit("ccccccc3", "first"),
        ];
        app.review_commits = app
            .pr_commits
            .iter()
            .map(crate::app::pr_commit_to_commit_info)
            .collect();
        app.commit_selection_range = Some((0, 1));
        // when
        let buffer = draw_header(&app);
        // then
        let line = row_text(&buffer, 0);
        assert!(line.contains("2 of 3 commits"), "got: {line:?}");
    }

    #[test]
    fn should_render_commit_position_when_single_commit_selected() {
        // given a 3-commit PR with a single commit selected, the header shows
        // its position (not "1 of 3") so it changes as ( / ) cycle.
        let mut app = build_pr_app(pr_source(false, false));
        app.pr_commits = vec![
            fake_pr_commit("aaaaaaa1", "third"),
            fake_pr_commit("bbbbbbb2", "second"),
            fake_pr_commit("ccccccc3", "first"),
        ];
        app.review_commits = app
            .pr_commits
            .iter()
            .map(crate::app::pr_commit_to_commit_info)
            .collect();
        app.commit_selection_range = Some((1, 1));
        // when
        let buffer = draw_header(&app);
        // then
        let line = row_text(&buffer, 0);
        assert!(line.contains("commit 2/3"), "got: {line:?}");
    }

    #[test]
    fn should_omit_commits_label_when_full_range_selected() {
        // given a 3-commit PR with all commits selected
        let mut app = build_pr_app(pr_source(false, false));
        app.pr_commits = vec![
            fake_pr_commit("a", "third"),
            fake_pr_commit("b", "second"),
            fake_pr_commit("c", "first"),
        ];
        app.review_commits = app
            .pr_commits
            .iter()
            .map(crate::app::pr_commit_to_commit_info)
            .collect();
        app.commit_selection_range = Some((0, 2));
        // when
        let buffer = draw_header(&app);
        // then — no subset or single-commit label since the full range is selected
        let line = row_text(&buffer, 0);
        assert!(!line.contains(" of 3 commits"), "got: {line:?}");
        assert!(!line.contains("commit "), "got: {line:?}");
    }

    #[test]
    fn should_omit_commits_label_for_single_commit_pr() {
        // given a single-commit PR — the selector is hidden, no label.
        let mut app = build_pr_app(pr_source(false, false));
        app.pr_commits = vec![fake_pr_commit("a", "only commit")];
        app.review_commits = app
            .pr_commits
            .iter()
            .map(crate::app::pr_commit_to_commit_info)
            .collect();
        app.commit_selection_range = Some((0, 0));
        // when
        let buffer = draw_header(&app);
        // then
        let line = row_text(&buffer, 0);
        assert!(!line.contains(" of "), "got: {line:?}");
        assert!(!line.contains("commit "), "got: {line:?}");
    }

    #[test]
    fn should_not_panic_on_long_multibyte_title() {
        // regression: a >60-char title whose truncation boundary falls inside a
        // multibyte character used to panic when the title was sliced by byte index.
        let mut pr = pr_source(false, false);
        pr.title =
            "プルリクエストのタイトルが非常に長くて六十文字を超える場合でも表示が壊れずに正しく切り詰められることを確認するためのテストです"
                .to_string();
        let app = build_pr_app(pr);
        // when — must render without panicking on a non-char-boundary byte slice
        let buffer = draw_header(&app);
        // then — the header still renders the PR identifier (reaching this
        // assertion at all proves the truncation no longer panics)
        let line = row_text(&buffer, 0);
        assert!(line.contains("agavra/tuicr#125"), "got: {line:?}");
    }
    #[test]
    fn should_not_clip_header_slug_when_title_is_wide() {
        // given - a 12-character CJK title occupies 24 cells
        let mut pr = pr_source(false, false);
        pr.title = "\u{754c}".repeat(12);
        let app = build_pr_app(pr);
        let slug = app.session_slug().expect("pr session slug");
        // when
        let line = row_text(&draw_header(&app), 0);
        // then - padding is computed in cells, so the right cluster survives
        assert!(line.contains(&slug), "got: {line:?}");
    }

    #[test]
    fn should_truncate_long_title_to_sixty_cells() {
        // given - 40 wide characters are 80 cells but under 60 chars
        let mut pr = pr_source(false, false);
        pr.title = "\u{754c}".repeat(40);
        let app = build_pr_app(pr);
        // when
        let chunk = super::header_source_chunk(&app).expect("pr chunk");
        // then
        assert!(chunk.contains('\u{2026}'));
        let title = chunk.rsplit(" \u{00b7} ").next().unwrap();
        assert!(title.width() <= 60, "{title:?}");
    }

    #[test]
    fn should_truncate_vs16_title_to_sixty_cells() {
        // given - each warning sign + VS16 is two cells; 40 of them are 80
        let mut pr = pr_source(false, false);
        pr.title = "\u{26a0}\u{fe0f}".repeat(40);
        let app = build_pr_app(pr);
        // when
        let chunk = super::header_source_chunk(&app).expect("pr chunk");
        // then
        let title = chunk.rsplit(" \u{00b7} ").next().unwrap();
        assert!(title.width() <= 60, "{title:?} is {} cells", title.width());
        assert!(title.ends_with('\u{2026}'));
    }

    #[test]
    fn should_hint_the_default_keys() {
        use crate::input::KeyContext as K;
        let app = build_local_app(DiffSource::WorkingTree, "abc");
        for (context, hints) in [
            (
                K::FileTree,
                "   j/k move · ↵ open · i/e filter · I/E clear · / search · r reviewed",
            ),
            (
                K::Diff,
                "   j/k scroll · {/} file · m/M comment · r file · R hunk · c comment · ? help",
            ),
            (K::Help, "   / search · n/N match · ?/q/esc close"),
            (K::Messages, "   j/k scroll · ?/q/esc close"),
            (
                K::Summary,
                "   j/k select · dd delete · ↵ jump · q/esc close",
            ),
            (K::Confirm, "   y/↵ yes · n/esc no"),
            (
                K::Targets,
                "   j/k navigate · space select · ↵ confirm · esc back",
            ),
            (
                K::Visual,
                "   j/k extend · c/↵ comment · s suggest · y yank · v/esc cancel",
            ),
            (
                K::SubmitResolver,
                "   j/k move · ↵ toggle · s submit · esc cancel",
            ),
            (K::SubmitConfirm, "   y/↵ submit · n/esc cancel"),
            (K::SubmitPicker, "   j/k move · ↵ submit · esc cancel"),
            (
                K::ThemePicker,
                "   j/k move · ↵ apply · / filter · esc cancel",
            ),
            (
                K::FilePicker,
                "   j/k move · ↵ open · / filter · esc cancel",
            ),
        ] {
            assert_eq!(super::key_hints(&app, context), hints);
        }
    }

    #[test]
    fn should_hint_rebound_keys_and_skip_unbound_ones() {
        use crate::input::KeyContext;
        use crate::input::{Action, Binding, Keymap};
        let mut app = build_local_app(DiffSource::WorkingTree, "abc");
        app.keymap = Keymap::build(
            ';',
            &[
                Binding::new(KeyContext::Normal, "r", Action::ToggleHunkReviewed),
                Binding::new(KeyContext::Normal, "R", Action::ToggleReviewed),
                Binding::new(KeyContext::Normal, "?", Action::None),
            ],
        )
        .0;
        assert_eq!(
            super::key_hints(&app, KeyContext::Diff),
            "   j/k scroll \u{00b7} {/} file \u{00b7} m/M comment \u{00b7} R file \u{00b7} r hunk \u{00b7} c comment"
        );
    }

    #[test]
    fn should_hint_a_lone_space_under_a_space_leader() {
        use crate::input::{KeyContext, Keymap};
        let mut app = build_local_app(DiffSource::WorkingTree, "abc");
        app.leader_key = ' ';
        app.keymap = Keymap::with_defaults(' ');
        assert_eq!(
            super::key_hints(&app, KeyContext::Targets),
            "   j/k navigate · space select · ↵ confirm · esc back"
        );
    }

    #[test]
    fn should_list_hints_for_a_title_and_skip_unbound_ones() {
        use crate::input::{Action, Binding, KeyContext, Keymap};
        let mut app = build_local_app(DiffSource::WorkingTree, "abc");
        app.keymap = Keymap::build(
            ';',
            &[
                Binding::new(KeyContext::Summary, "dd", Action::None),
                Binding::new(KeyContext::Summary, "x", Action::Select),
            ],
        )
        .0;
        let hints = super::hint_list(
            &app,
            KeyContext::Summary,
            &[
                (&[Action::CursorDown(1), Action::CursorUp(1)], "select"),
                (&[Action::DeleteComment], "delete"),
                (&[Action::Select], "to jump"),
            ],
            " ",
            ", ",
        );
        assert_eq!(hints, "j/k select, x/Enter to jump");
    }

    fn build_local_app(diff_source: DiffSource, head_commit: &str) -> App {
        let vcs_info = VcsInfo {
            root_path: PathBuf::from("/repo"),
            head_commit: head_commit.to_string(),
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
            Box::new(NoopVcs {
                info: vcs_info.clone(),
                model: WorkingCopyModel::StagingIndex,
            }),
            vcs_info,
            Theme::dark(),
            None,
            false,
            Vec::new(),
            session,
            diff_source,
            InputMode::Normal,
            Vec::new(),
            None,
            None,
        )
        .expect("build local app")
    }

    #[test]
    fn should_show_head_commit_when_reviewing_the_working_tree() {
        let app = build_local_app(DiffSource::WorkingTree, "abcdef0123456789");
        assert_eq!(
            super::header_source_chunk(&app),
            Some("commit abcdef0".to_string())
        );
    }

    #[test]
    fn should_omit_synthetic_file_commits_from_the_header() {
        for head_commit in ["abcdef0123456789", "file"] {
            let mut app = build_local_app(DiffSource::WorkingTree, head_commit);
            app.vcs_info.vcs_type = VcsType::File;
            app.vcs = Box::new(NoopVcs {
                info: app.vcs_info.clone(),
                model: WorkingCopyModel::Snapshot,
            });
            assert_eq!(app.vcs_info.head_commit, head_commit);

            let buffer = draw_header(&app);
            let line = row_text(&buffer, 0);

            assert!(line.contains("file:main"), "got: {line:?}");
            assert!(!line.contains("commit "), "got: {line:?}");
        }
    }

    #[test]
    fn should_show_head_commit_alongside_staged_labels() {
        let staged = build_local_app(DiffSource::Staged, "abcdef0123456789");
        assert_eq!(
            super::header_source_chunk(&staged),
            Some("staged \u{00b7} commit abcdef0".to_string())
        );

        let both = build_local_app(DiffSource::StagedAndUnstaged, "abcdef0123456789");
        assert_eq!(
            super::header_source_chunk(&both),
            Some("staged + unstaged \u{00b7} commit abcdef0".to_string())
        );
    }

    #[test]
    fn should_omit_head_commit_when_repository_has_no_head() {
        let app = build_local_app(DiffSource::WorkingTree, "");
        assert_eq!(super::header_source_chunk(&app), None);

        let staged = build_local_app(DiffSource::Staged, "");
        assert_eq!(
            super::header_source_chunk(&staged),
            Some("staged".to_string())
        );
    }

    #[test]
    fn should_not_duplicate_commit_for_a_revision_review() {
        // `-r <sha>` already names its own revision; HEAD must not be appended.
        let app = build_local_app(
            DiffSource::CommitRange(vec!["fedcba9876543210".to_string()]),
            "abcdef0123456789",
        );
        assert_eq!(
            super::header_source_chunk(&app),
            Some("commit fedcba9".to_string())
        );
    }

    #[test]
    fn should_render_head_commit_in_the_header() {
        let app = build_local_app(DiffSource::WorkingTree, "abcdef0123456789");
        let buffer = draw_header(&app);
        let line = row_text(&buffer, 0);
        assert!(line.contains("commit abcdef0"), "got: {line:?}");
    }
}
