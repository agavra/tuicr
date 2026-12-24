use crate::ui::app_layout::centered_rect;
use ratatui::{
    Frame,
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph, Wrap},
};
use unicode_width::UnicodeWidthStr;

use crate::app::App;
use crate::input::{Action as A, KeyContext as K};
use crate::ui::styles;

pub fn render_message_details(frame: &mut Frame, app: &mut App) {
    let Some(message) = app.message.as_ref() else {
        return;
    };
    let content = message.content.clone();
    let theme = &app.theme;
    let area = frame.area();

    frame.render_widget(Clear, area);
    let block = Block::default()
        .borders(Borders::ALL)
        .style(styles::panel_style(theme))
        .border_style(styles::border_style(theme, true));
    let inner = block.inner(area);

    let paragraph = Paragraph::new(content.as_str())
        .style(
            Style::default()
                .fg(theme.message_error_fg)
                .bg(theme.panel_bg),
        )
        .wrap(Wrap { trim: false });
    app.help_state.total_lines = paragraph.line_count(inner.width);
    app.help_state.viewport_height = inner.height as usize;
    let max_offset = app
        .help_state
        .total_lines
        .saturating_sub(app.help_state.viewport_height);
    app.help_state.scroll_offset = app.help_state.scroll_offset.min(max_offset);
    let scroll_indicator = match (
        app.help_state.scroll_offset > 0,
        app.help_state.scroll_offset < max_offset,
    ) {
        (true, true) => " ↑↓",
        (true, false) => " ↑",
        (false, true) => " ↓",
        (false, false) => "",
    };
    let hints = crate::ui::status_bar::hint_list(
        app,
        K::Messages,
        &[
            (&[A::CursorDown(1), A::CursorUp(1)], "scroll"),
            (&[A::ToggleHelp], "close"),
        ],
        " ",
        ", ",
    );
    frame.render_widget(
        block.title(format!(" Messages ({hints}){scroll_indicator} ")),
        area,
    );
    frame.render_widget(
        paragraph.scroll((
            app.help_state.scroll_offset.min(u16::MAX as usize) as u16,
            0,
        )),
        inner,
    );
}

/// Printable stand-in for the configured leader key.
///
/// A whitespace leader (`leader = " "`) is a valid config value but renders as a
/// blank in the help text, so substitute a visible glyph. The substitute must be
/// exactly one display column wide: the help lines pad each chord to a fixed width.
fn leader_display(leader: char) -> char {
    if leader.is_whitespace() {
        '\u{2423}'
    } else {
        leader
    }
}

/// Single-file view help for `j`/`k` at a file's edge. The release-gated walk
/// to the next file only runs where the terminal reports key releases, so the
/// help mentions it only there.
fn single_file_edge_help(supports_keyboard_enhancement: bool) -> &'static str {
    if supports_keyboard_enhancement {
        "  j/k stop at the file's edges. Release and press again to walk on."
    } else {
        "  j/k stop at the file's edges."
    }
}

/// Width of the key column of a help row, after its indent.
const KEY_WIDTH: usize = 10;

/// The key column of a help row.
/// Keys wider than the column keep one space before the description.
fn key_column(keys: &str) -> String {
    let padding = KEY_WIDTH.saturating_sub(keys.width()).max(1);
    format!("  {keys}{}", " ".repeat(padding))
}

const COMMENT_MODE_KEY_WIDTH: usize = "Shift-Enter/Alt-Enter/Ctrl-J".len();

fn comment_mode_row(key: &str, description: &str) -> Line<'static> {
    let padding = COMMENT_MODE_KEY_WIDTH.saturating_sub(key.width());
    Line::from(vec![
        Span::styled(
            format!("  {key}{}", " ".repeat(padding + 1)),
            Style::default().add_modifier(Modifier::BOLD),
        ),
        Span::raw(description.to_string()),
    ])
}

pub fn render_help(frame: &mut Frame, app: &mut App) {
    let theme = &app.theme;
    let leader = leader_display(app.leader_key);
    // Center over the diff pane (matches the submit-modal anchoring) so the
    // file list doesn't tug the popup's visual centre off to one side. Fall
    // back to the full frame when no diff area is laid out yet.
    let anchor = app.diff_area.unwrap_or(frame.area());
    let area = centered_rect(80, 90, anchor);

    // Clear the area behind the popup
    frame.render_widget(Clear, area);

    let hints = crate::ui::status_bar::hint_list(
        app,
        K::Help,
        &[
            (&[A::CursorDown(1), A::CursorUp(1)], "scroll"),
            (&[A::ScrollLeft(4), A::ScrollRight(4)], "pan"),
            (&[A::EnterSearchMode], "search"),
        ],
        " ",
        ", ",
    );
    let close = app
        .keymap
        .try_label(K::Help, &[A::ToggleHelp], app.leader_key)
        .map(|keys| format!(" - Press {keys} to close"))
        .unwrap_or_default();
    let block = Block::default()
        .title(format!(" Help ({hints}){close} "))
        .borders(Borders::ALL)
        .style(styles::popup_style(theme))
        .border_style(styles::border_style(theme, true));

    let inner = block.inner(area);
    frame.render_widget(block, area);

    let label = |context: K, actions: &[A]| app.keymap.label(context, actions, app.leader_key);
    let go_to_bottom = label(K::Diff, &[A::GoToBottom]);
    let go_to_line = if app.keymap.is_bound(K::Diff, &A::GoToBottom) {
        format!("{{N}}{go_to_bottom}")
    } else {
        go_to_bottom
    };
    let keys = |context: K, actions: &[A]| key_column(&label(context, actions));
    let help_text = vec![
        Line::from(Span::styled(
            "Navigation",
            Style::default().add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
        )),
        Line::from(""),
        Line::from(vec![
            Span::styled(
                keys(K::Diff, &[A::CursorDown(1), A::CursorUp(1)]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Scroll down/up"),
        ]),
        Line::from(vec![
            Span::styled(
                keys(K::Diff, &[A::ScrollViewDown(1), A::ScrollViewUp(1)]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Scroll view down/up"),
        ]),
        Line::from(vec![
            Span::styled(
                keys(K::Diff, &[A::HalfPageDown, A::HalfPageUp]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Half page down/up"),
        ]),
        Line::from(vec![
            Span::styled(
                keys(K::Diff, &[A::PageDown, A::PageUp]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Full page down/up (also PageDown/PageUp)"),
        ]),
        Line::from(vec![
            Span::styled(
                keys(
                    K::Diff,
                    &[A::CenterCursor, A::CursorToTop, A::CursorToBottom],
                ),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Center cursor / scroll it to top / bottom of screen"),
        ]),
        Line::from(vec![
            Span::styled(
                keys(
                    K::Diff,
                    &[
                        A::GoToViewportTop,
                        A::GoToViewportMiddle,
                        A::GoToViewportBottom,
                    ],
                ),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Move cursor to top/middle/bottom of viewport"),
        ]),
        Line::from(vec![
            Span::styled(
                "  {N}motion ",
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Count prefix: repeat a move, scroll or jump N times"),
        ]),
        Line::from(vec![
            Span::styled(
                keys(K::Global, &[A::Redraw]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Redraw the whole screen (works in every mode)"),
        ]),
        Line::from(vec![
            Span::styled(
                "  Ctrl-c x2 ",
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Quit from any mode (second press within 2 seconds)"),
        ]),
        Line::from(vec![
            Span::styled(
                keys(K::Diff, &[A::GoToTop, A::GoToBottom]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Go to first/last file"),
        ]),
        Line::from(vec![
            Span::styled(
                key_column(&go_to_line),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Go to source line N in current file"),
        ]),
        Line::from(vec![
            Span::styled(
                keys(K::Diff, &[A::PrevFile, A::NextFile]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Jump to prev/next file"),
        ]),
        Line::from(vec![
            Span::styled(
                keys(K::Diff, &[A::PrevHunk, A::NextHunk]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Jump to prev/next hunk"),
        ]),
        Line::from(vec![
            Span::styled(
                keys(K::Diff, &[A::NextComment, A::PrevComment]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Jump to next/previous comment"),
        ]),
        Line::from(vec![
            Span::styled(
                keys(K::Diff, &[A::EnterSearchMode]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Search within diff (case-insensitive regex)"),
        ]),
        Line::from(vec![
            Span::styled(
                keys(K::Diff, &[A::SearchNext, A::SearchPrev]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Next/prev search match (wraps)"),
        ]),
        Line::from(vec![
            Span::styled(
                keys(K::Diff, &[A::ClearSearchHighlight]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Clear search highlighting"),
        ]),
        Line::from(vec![
            Span::styled(
                keys(K::Diff, &[A::Select]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Expand/collapse context (20 lines)"),
        ]),
        Line::from(vec![
            Span::styled(
                keys(K::Diff, &[A::SelectFull]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Expand/collapse all hidden context"),
        ]),
        Line::from(vec![
            Span::styled(
                keys(K::Diff, &[A::ToggleFocus, A::ToggleFocusReverse]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Toggle focus next/previous panel"),
        ]),
        Line::from(vec![
            Span::styled(
                keys(K::Diff, &[A::FocusPaneLeft, A::FocusPaneRight]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Move focus left/right (side-by-side: between the two sides)"),
        ]),
        Line::from(vec![
            Span::styled(
                keys(K::Diff, &[A::FocusPaneUp, A::FocusPaneDown]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Move focus up/down between panes"),
        ]),
        Line::from(vec![
            Span::styled(
                keys(K::Diff, &[A::ToggleFileList]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Toggle file list visibility"),
        ]),
        Line::from(vec![
            Span::styled(
                keys(K::Diff, &[A::ToggleCommits]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Toggle commit selector visibility (also `:set commits!`)"),
        ]),
        Line::from(vec![
            Span::styled(
                keys(K::Diff, &[A::ToggleSingleFileView]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Toggle single-file view (also `:focus` / `:f`)"),
        ]),
        Line::from(vec![
            Span::styled(
                keys(K::Diff, &[A::FilePicker]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Pick a file from a popup and jump to it (`/` filters)"),
        ]),
        Line::from(vec![
            Span::styled(
                keys(K::Diff, &[A::ToggleRelativeNumber]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Toggle relative line numbers (also `:set relativenumber!`)"),
        ]),
        Line::from(vec![
            Span::styled(
                keys(K::Diff, &[A::ScrollLeft(4), A::ScrollRight(4)]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Scroll diff left/right (or ←/→)"),
        ]),
        Line::from(""),
        Line::from(Span::styled(
            format!("Single-file view (`:focus`, `:f`, {leader}f)"),
            Style::default().add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
        )),
        Line::from(""),
        Line::from(Span::raw(
            "  One file at a time. }/{ switch files, ]/[ walk across hunks. Default in `--all-files`.",
        )),
        Line::from(Span::raw(single_file_edge_help(
            app.supports_keyboard_enhancement,
        ))),
        Line::from(""),
        Line::from(Span::styled(
            "Commit Selector (multi-commit reviews)",
            Style::default().add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
        )),
        Line::from(""),
        Line::from(Span::raw(
            "  ✓ marks commits covered by your latest submitted review.",
        )),
        Line::from(vec![
            Span::styled(
                keys(K::Commits, &[A::CursorDown(1), A::CursorUp(1)]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Navigate commits"),
        ]),
        Line::from(vec![
            Span::styled(
                keys(K::Commits, &[A::ToggleExpand]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Toggle commit selection (updates diff)"),
        ]),
        Line::from(vec![
            Span::styled(
                keys(K::Commits, &[A::Select]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Select only this commit (updates diff)"),
        ]),
        Line::from(vec![
            Span::styled(
                keys(K::Commits, &[A::CycleCommitPrev, A::CycleCommitNext]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Cycle through individual commits"),
        ]),
        Line::from(vec![
            Span::styled(
                keys(K::Commits, &[A::ClearSearchHighlight]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Return focus to diff"),
        ]),
        Line::from(""),
        Line::from(Span::styled(
            "Review Target Selector",
            Style::default().add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
        )),
        Line::from(""),
        Line::from(vec![
            Span::styled(
                keys(
                    K::Targets,
                    &[A::TargetSelectorTabNext, A::TargetSelectorTabPrev],
                ),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Switch tabs"),
        ]),
        Line::from(vec![
            Span::styled(
                keys(K::Targets, &[A::CursorDown(1), A::CursorUp(1)]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Move row"),
        ]),
        Line::from(vec![
            Span::styled(
                keys(K::Targets, &[A::ToggleSelect]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Toggle commit selection (Local tab only)"),
        ]),
        Line::from(vec![
            Span::styled(
                keys(K::Targets, &[A::Select]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Open selected target or load more"),
        ]),
        Line::from(vec![
            Span::styled(
                keys(K::Targets, &[A::EnterSearchMode]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Filter loaded PR rows (Pull Requests tab)"),
        ]),
        Line::from(vec![
            Span::styled(
                keys(K::Targets, &[A::TogglePrReviewRequestedFilter]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Cycle PR scope: all / requested (search with pr_search) / requested (me)"),
        ]),
        Line::from(vec![
            Span::styled(
                keys(K::Targets, &[A::SessionsTabToggleShowEmpty]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Show/hide empty saved reviews (Sessions tab)"),
        ]),
        Line::from(vec![
            Span::styled(
                keys(K::Targets, &[A::SessionsTabDelete]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Delete saved review, with confirm (Sessions tab)"),
        ]),
        Line::from(vec![
            Span::styled(
                keys(K::Targets, &[A::CopyUrl, A::OpenUrl]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Copy / open the highlighted PR's URL (Pull Requests tab)"),
        ]),
        Line::from(vec![
            Span::styled(
                keys(K::Targets, &[A::ExitMode]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Return to the diff"),
        ]),
        Line::from(""),
        Line::from(Span::styled(
            "Submit Action Picker (PR mode)",
            Style::default().add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
        )),
        Line::from(""),
        Line::from(vec![
            Span::styled(
                keys(K::SubmitPicker, &[A::CursorDown(1), A::CursorUp(1)]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Navigate review events"),
        ]),
        Line::from(vec![
            Span::styled(
                keys(K::SubmitPicker, &[A::Select]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Submit the selected event"),
        ]),
        Line::from(vec![
            Span::styled(
                keys(K::SubmitPicker, &[A::ExitMode]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Cancel"),
        ]),
        Line::from(""),
        Line::from(Span::styled(
            "Submit Resolver and Confirm (PR mode)",
            Style::default().add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
        )),
        Line::from(""),
        Line::from(vec![
            Span::styled(
                keys(K::SubmitResolver, &[A::CursorDown(1), A::CursorUp(1)]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Resolver: move between comments that cannot post inline"),
        ]),
        Line::from(vec![
            Span::styled(
                keys(K::SubmitResolver, &[A::Select, A::ToggleSelect]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Resolver: toggle Move to summary / Omit"),
        ]),
        Line::from(vec![
            Span::styled(
                keys(K::SubmitResolver, &[A::SubmitResolverAdvance]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Resolver: continue to the submit"),
        ]),
        Line::from(vec![
            Span::styled(
                keys(K::SubmitConfirm, &[A::ConfirmYes]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Confirm: submit"),
        ]),
        Line::from(vec![
            Span::styled(
                keys(K::SubmitConfirm, &[A::SubmitReloadPr]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Confirm: reload the PR when its head moved"),
        ]),
        Line::from(vec![
            Span::styled(
                keys(K::SubmitConfirm, &[A::ConfirmNo]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Cancel the submit"),
        ]),
        Line::from(""),
        Line::from(Span::styled(
            "File Tree",
            Style::default().add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
        )),
        Line::from(""),
        Line::from(vec![
            Span::styled(
                keys(K::FileTree, &[A::ToggleExpand]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Toggle expand directory"),
        ]),
        Line::from(vec![
            Span::styled(
                keys(K::FileTree, &[A::Select]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Expand dir / Jump to file"),
        ]),
        Line::from(vec![
            Span::styled(
                keys(K::FileTree, &[A::ExpandAll]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Expand all directories"),
        ]),
        Line::from(vec![
            Span::styled(
                keys(K::FileTree, &[A::CollapseAll]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Collapse all directories"),
        ]),
        Line::from(vec![
            Span::styled(
                keys(K::FileTree, &[A::FileTreeFilterInclude]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Filter to files matching a regex (hides others from tree + diff)"),
        ]),
        Line::from(vec![
            Span::styled(
                keys(K::FileTree, &[A::FileTreeFilterExclude]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Filter out files matching a regex"),
        ]),
        Line::from(vec![
            Span::styled(
                keys(
                    K::FileTree,
                    &[A::FileTreeClearInclude, A::FileTreeClearExclude],
                ),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Clear the include/exclude filter"),
        ]),
        Line::from(vec![
            Span::styled(
                keys(K::FileTree, &[A::EnterSearchMode]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Search file paths; n/N step matches (selection only)"),
        ]),
        Line::from(Span::raw(
            "  Patterns are case-insensitive and match the whole relative path.",
        )),
        Line::from(Span::raw(
            "  :set noreviewed hides files already marked reviewed.",
        )),
        Line::from(""),
        Line::from(Span::styled(
            "Comment Navigator",
            Style::default().add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
        )),
        Line::from(""),
        Line::from(vec![
            Span::styled(
                keys(K::Comments, &[A::CursorDown(1), A::CursorUp(1)]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Navigate comments"),
        ]),
        Line::from(vec![
            Span::styled(
                keys(K::Comments, &[A::ScrollLeft(4), A::ScrollRight(4)]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Scroll comment rows left/right"),
        ]),
        Line::from(vec![
            Span::styled(
                keys(K::Comments, &[A::Select]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Jump to selected comment"),
        ]),
        Line::from(""),
        Line::from(Span::styled(
            "Review Actions",
            Style::default().add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
        )),
        Line::from(""),
        Line::from(vec![
            Span::styled(
                keys(K::Diff, &[A::ToggleReviewed]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Toggle file reviewed (PR description: collapse)"),
        ]),
        Line::from(vec![
            Span::styled(
                keys(K::Diff, &[A::ToggleHunkReviewed]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Toggle hunk reviewed"),
        ]),
        Line::from(vec![
            Span::styled(
                keys(K::Diff, &[A::ToggleExpand]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Expand / collapse the current file"),
        ]),
        Line::from(vec![
            Span::styled(
                keys(K::Diff, &[A::AddLineComment]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Add line comment"),
        ]),
        Line::from(vec![
            Span::styled(
                keys(K::Diff, &[A::AddFileComment]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Add file comment"),
        ]),
        Line::from(vec![
            Span::styled(
                keys(K::Diff, &[A::AddReviewComment]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Add review comment"),
        ]),
        Line::from(vec![
            Span::styled(
                keys(K::Diff, &[A::EditComment]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Edit comment at cursor"),
        ]),
        Line::from(vec![
            Span::styled(
                keys(K::Diff, &[A::EditCommentAtEnd]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Edit comment at cursor, text cursor at end (vim mode only)"),
        ]),
        Line::from(vec![
            Span::styled(
                keys(K::Diff, &[A::DeleteComment]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Delete comment at cursor"),
        ]),
        Line::from(vec![
            Span::styled(
                keys(K::Diff, &[A::Handoff]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Save and hand off the review"),
        ]),
        Line::from(vec![
            Span::styled(
                keys(K::Diff, &[A::ExportToClipboard]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Yank: mouse selection if any, else review to clipboard"),
        ]),
        Line::from(vec![
            Span::styled(
                keys(K::Diff, &[A::CopyCommentAtCursor]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Copy comment at cursor to clipboard"),
        ]),
        Line::from(vec![
            Span::styled(
                keys(K::Diff, &[A::CopyUrl]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Copy the open PR URL to clipboard (PR mode)"),
        ]),
        Line::from(vec![
            Span::styled(
                keys(K::Diff, &[A::OpenUrl]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Open the open PR in the default browser (PR mode)"),
        ]),
        Line::from(vec![
            Span::styled(
                keys(K::Diff, &[A::EditFile]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Open focused file in editor config / $EDITOR"),
        ]),
        Line::from(vec![
            Span::styled(
                keys(K::Diff, &[A::EnterVisualMode]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Enter visual mode for range comments"),
        ]),
        Line::from(vec![
            Span::styled(
                "  paste     ",
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Comment on cursor line/selection with the pasted text"),
        ]),
        Line::from(""),
        Line::from(Span::styled(
            "Visual Mode",
            Style::default().add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
        )),
        Line::from(""),
        Line::from(vec![
            Span::styled(
                keys(K::Visual, &[A::CursorDown(1), A::CursorUp(1)]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Extend selection down/up"),
        ]),
        Line::from(vec![
            Span::styled(
                keys(K::Visual, &[A::HalfPageDown, A::HalfPageUp]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Extend selection half page down/up"),
        ]),
        Line::from(vec![
            Span::styled(
                keys(K::Visual, &[A::PageDown, A::PageUp]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Extend selection a page down/up (PgDn/PgUp)"),
        ]),
        Line::from(vec![
            Span::styled(
                keys(K::Visual, &[A::AddRangeComment]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Create comment for selected range"),
        ]),
        Line::from(vec![
            Span::styled(
                keys(K::Visual, &[A::AddRangeSuggestion]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Suggest changes to selected code"),
        ]),
        Line::from(vec![
            Span::styled(
                keys(K::Visual, &[A::CopySelection]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Copy selected source lines to clipboard"),
        ]),
        Line::from(vec![
            Span::styled(
                keys(K::Visual, &[A::ExitMode]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Cancel visual selection"),
        ]),
        Line::from(""),
        Line::from(Span::styled(
            "Comment Mode",
            Style::default().add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
        )),
        Line::from(""),
        comment_mode_row("Tab/S-Tab", "Cycle comment type next/previous"),
        comment_mode_row("Enter/Ctrl-Enter", "Save comment"),
        comment_mode_row("Ctrl-S", "Save comment"),
        comment_mode_row("Shift-Enter/Alt-Enter/Ctrl-J", "Insert newline"),
        comment_mode_row(
            "Up/Down, Ctrl-P/N",
            "Previous/next displayed row (default editor)",
        ),
        comment_mode_row("Left/Right, Ctrl-B/F", "Character left/right"),
        comment_mode_row("Ctrl-A/E, Home/End", "Line start/end"),
        comment_mode_row("Ctrl/Alt-Left/Right, Alt-B/F", "Word left/right"),
        comment_mode_row("Cmd-Left/Right", "Line start/end (macOS)"),
        comment_mode_row("Bksp/Ctrl-H", "Delete character before cursor"),
        comment_mode_row("Del/Ctrl-D", "Delete character under cursor"),
        comment_mode_row("Ctrl-W/Alt-Bksp/Cmd-Bksp", "Delete word"),
        comment_mode_row("Alt-D", "Delete word forward"),
        comment_mode_row("Ctrl-K", "Delete to end of line (joins lines at the end)"),
        comment_mode_row(
            "Ctrl-U",
            "Delete to start of line (joins lines at the start)",
        ),
        comment_mode_row("Esc/Ctrl-C", "Cancel"),
        comment_mode_row(
            "comment_vim",
            if app.comment_vim_enabled {
                "Vim ON (i/a:insert Esc:normal hjkl dd/ciw/x u; A-Enter:save A-Esc:discard :w/:q)"
            } else {
                "Set comment_vim=true (or :vim) for vim modal editing"
            },
        ),
        Line::from(""),
        Line::from(Span::styled(
            "Commands",
            Style::default().add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
        )),
        Line::from(""),
        Line::from(vec![
            Span::styled(
                "  :{N}      ",
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Jump to new-side line N in current file"),
        ]),
        Line::from(vec![
            Span::styled(
                "  :o{N}     ",
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Jump to old-side line N in current file (matches deletions)"),
        ]),
        Line::from(vec![
            Span::styled(
                "  Tab       ",
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Complete or cycle command names in the : prompt"),
        ]),
        Line::from(vec![
            Span::styled(
                "  :w        ",
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Save review session"),
        ]),
        Line::from(vec![
            Span::styled(
                "  :e        ",
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw(
                "Reload diff files and comments (in PR mode: refetch PR; may switch session)",
            ),
        ]),
        Line::from(vec![
            Span::styled(
                "  :edit     ",
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Open focused file in editor config / $EDITOR"),
        ]),
        Line::from(vec![
            Span::styled(
                "  :handoff  ",
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Save and hand off the review"),
        ]),
        Line::from(vec![
            Span::styled(
                "  :clip     ",
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Copy review to clipboard"),
        ]),
        Line::from(vec![
            Span::styled(
                "  :clipq    ",
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Copy review to clipboard and quit without saving"),
        ]),
        Line::from(vec![
            Span::styled(
                "  :file <p> ",
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Write review to file <p>"),
        ]),
        Line::from(vec![
            Span::styled(
                "  :copy-url ",
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Copy the open PR URL to clipboard (PR mode)"),
        ]),
        Line::from(vec![
            Span::styled(
                "  :open-url ",
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Open the open PR in the default browser (PR mode)"),
        ]),
        Line::from(vec![
            Span::styled(
                "  :wrap     ",
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Toggle line wrap in diff view (also `:set wrap!`)"),
        ]),
        Line::from(vec![
            Span::styled(
                "  :set wrap ",
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Enable line wrap in diff view"),
        ]),
        Line::from(vec![
            Span::styled(
                "  :vim      ",
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Toggle vim comment editing (:novim disables, :set vim enables)"),
        ]),
        Line::from(vec![
            Span::styled(
                "  :help     ",
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Open this help screen"),
        ]),
        Line::from(vec![
            Span::styled(
                "  :messages ",
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Open full details for the current error"),
        ]),
        Line::from(vec![
            Span::styled(
                "  :summary  ",
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Pending comments; j/k select, dd delete, Enter jumps"),
        ]),
        Line::from(vec![
            Span::styled(
                "  :stage    ",
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Stage reviewed files"),
        ]),
        Line::from(vec![
            Span::styled(
                "  :diff     ",
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Toggle unified/side-by-side diff view"),
        ]),
        Line::from(vec![
            Span::styled(
                "  :theme    ",
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Open the theme picker; :theme <name> applies directly"),
        ]),
        Line::from(vec![
            Span::styled(
                "  :focus    ",
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw(format!("Toggle single-file view (alias `:f`, {leader}f)")),
        ]),
        Line::from(vec![
            Span::styled(
                "  :targets  ",
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Open the review target selector"),
        ]),
        Line::from(vec![
            Span::styled(
                "  :commits  ",
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Open the selector on Local (commits, staged/unstaged)"),
        ]),
        Line::from(vec![
            Span::styled(
                "  :prs      ",
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Open the selector on Pull Requests"),
        ]),
        Line::from(vec![
            Span::styled(
                "  :sessions ",
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Open the selector on Sessions (alias `:reviews`)"),
        ]),
        Line::from(vec![
            Span::styled(
                "  :comments unresolved",
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("  Show unresolved remote comments (PR mode, default)"),
        ]),
        Line::from(vec![
            Span::styled(
                "  :comments all",
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("  Show all remote comments incl. resolved/outdated"),
        ]),
        Line::from(vec![
            Span::styled(
                "  :comments hide",
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("  Hide remote comments in PR mode"),
        ]),
        Line::from(vec![
            Span::styled(
                "  :submit       ",
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw(
                "Pick a review event from a menu (Comment / Approve / Request changes / Draft)",
            ),
        ]),
        Line::from(vec![
            Span::styled(
                "  :submit comment",
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("  Submit a COMMENT review (skips the picker, shows confirm modal)"),
        ]),
        Line::from(vec![
            Span::styled(
                "  :submit approve",
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("  Submit an APPROVE review to the forge"),
        ]),
        Line::from(vec![
            Span::styled(
                "  :submit request-changes",
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("  Submit a REQUEST_CHANGES review to the forge"),
        ]),
        Line::from(vec![
            Span::styled(
                "  :submit draft",
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("  Push a pending (draft) review to the forge"),
        ]),
        Line::from(vec![
            Span::styled("  :ready", Style::default().add_modifier(Modifier::BOLD)),
            Span::raw("  Mark the draft PR ready for review"),
        ]),
        Line::from(vec![
            Span::styled("  :draft", Style::default().add_modifier(Modifier::BOLD)),
            Span::raw("  Convert the PR back to a draft"),
        ]),
        Line::from(vec![
            Span::styled(
                "  :set relativenumber[!]",
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("  Enable/toggle relative rendered-row numbers"),
        ]),
        Line::from(vec![
            Span::styled(
                "  :set norelativenumber",
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("  Disable relative rendered-row numbers"),
        ]),
        Line::from(vec![
            Span::styled(
                "  :set worddiff[!]",
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("  Enable/toggle word-level emphasis of changed words"),
        ]),
        Line::from(vec![
            Span::styled(
                "  :set noworddiff",
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("  Disable word-level emphasis of changed words"),
        ]),
        Line::from(vec![
            Span::styled(
                "  :set commits",
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("  Show inline commit selector"),
        ]),
        Line::from(vec![
            Span::styled(
                "  :set nocommits",
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("  Hide inline commit selector"),
        ]),
        Line::from(vec![
            Span::styled(
                "  :set commits!",
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("  Toggle inline commit selector"),
        ]),
        Line::from(vec![
            Span::styled(
                "  :set reviewed",
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw(
                "  Show files marked reviewed (noreviewed hides, reviewed! or :reviewed toggles)",
            ),
        ]),
        Line::from(vec![
            Span::styled(
                "  :set minimal",
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("  Minimal UI (nominimal turns it off, minimal! toggles)"),
        ]),
        Line::from(vec![
            Span::styled(
                "  :set generated",
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("  Collapse files marked generated in .gitattributes"),
        ]),
        Line::from(vec![
            Span::styled(
                "  :set nogenerated",
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("  Show generated files"),
        ]),
        Line::from(vec![
            Span::styled(
                "  :set generated!",
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("  Toggle generated file collapse (alias :generated)"),
        ]),
        Line::from(vec![
            Span::styled(
                "  :clear    ",
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Clear all comments and reviewed marks"),
        ]),
        Line::from(vec![
            Span::styled(
                "  :clearc   ",
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Clear comments only"),
        ]),
        Line::from(vec![
            Span::styled(
                "  :q        ",
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Quit"),
        ]),
        Line::from(vec![
            Span::styled(
                "  :q!       ",
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Force quit"),
        ]),
        Line::from(vec![
            Span::styled(
                "  :wq/:x    ",
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Save and quit (asks to copy the review if comments exist)"),
        ]),
        Line::from(vec![
            Span::styled(
                keys(K::Diff, &[A::ExportQuit]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Save, copy the review if comments exist, and quit"),
        ]),
        Line::from(vec![
            Span::styled(
                keys(K::Diff, &[A::ForceQuit]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Quit without saving"),
        ]),
        Line::from(vec![
            Span::styled(
                "  :version  ",
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Show tuicr version"),
        ]),
        Line::from(vec![
            Span::styled(
                "  :update   ",
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Check for updates"),
        ]),
        Line::from(""),
        Line::from(vec![
            Span::styled(
                keys(K::Help, &[A::EnterSearchMode]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Search within this help (case-insensitive)"),
        ]),
        Line::from(vec![
            Span::styled(
                keys(K::Help, &[A::SearchNext, A::SearchPrev]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Next/previous help search match"),
        ]),
        Line::from(vec![
            Span::styled(
                keys(K::Help, &[A::ToggleHelp]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("Toggle this help"),
        ]),
    ];

    // Update help state with total lines and viewport height
    let total_lines = help_text.len();
    let viewport_height = inner.height as usize;
    app.help_state.total_lines = total_lines;
    app.help_state.viewport_height = viewport_height;
    app.help_state.viewport_width = inner.width as usize;
    app.help_state.max_line_width = help_text.iter().map(Line::width).max().unwrap_or(0);
    let max_horizontal_offset = app.help_state.max_horizontal_offset();
    app.help_state.horizontal_offset = app.help_state.horizontal_offset.min(max_horizontal_offset);
    app.help_state.searchable_lines = help_text
        .iter()
        .map(|line| {
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect()
        })
        .collect();

    // A resize can grow the viewport past the old offset; clamp so the
    // popup doesn't end in a blank tail.
    let max_offset = total_lines.saturating_sub(viewport_height);
    app.help_state.scroll_offset = app.help_state.scroll_offset.min(max_offset);

    // Calculate if we can scroll
    let can_scroll_up = app.help_state.scroll_offset > 0;
    let can_scroll_down = app.help_state.scroll_offset + viewport_height < total_lines;

    // Apply scroll offset
    let visible_lines: Vec<Line> = help_text
        .into_iter()
        .enumerate()
        .skip(app.help_state.scroll_offset)
        .take(viewport_height)
        .map(|(line_idx, line)| {
            if app.help_state.current_match_line == Some(line_idx) {
                line.style(styles::selected_style(theme))
            } else {
                line
            }
        })
        .collect();

    let paragraph = Paragraph::new(visible_lines)
        .style(styles::popup_style(theme))
        .scroll((
            0,
            app.help_state.horizontal_offset.min(u16::MAX as usize) as u16,
        ));
    frame.render_widget(paragraph, inner);

    // Render scroll indicators
    let indicator_style = styles::help_indicator_style(theme);

    if can_scroll_up {
        let up_indicator = Paragraph::new(Line::from(Span::styled("▲ more", indicator_style)));
        let up_area = Rect {
            x: inner.x + inner.width.saturating_sub(8),
            y: inner.y,
            width: 7,
            height: 1,
        };
        frame.render_widget(up_indicator, up_area);
    }

    if can_scroll_down {
        let down_indicator = Paragraph::new(Line::from(Span::styled("▼ more", indicator_style)));
        let down_area = Rect {
            x: inner.x + inner.width.saturating_sub(8),
            y: inner.y + inner.height.saturating_sub(1),
            width: 7,
            height: 1,
        };
        frame.render_widget(down_indicator, down_area);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use unicode_width::UnicodeWidthChar;

    #[test]
    fn should_substitute_a_visible_glyph_for_a_whitespace_leader() {
        // given
        let leader = ' ';
        // when
        let displayed = leader_display(leader);
        // then
        assert_eq!(displayed, '\u{2423}');
    }

    #[test]
    fn should_leave_an_ordinary_leader_unchanged() {
        // given
        let leader = ',';
        // when
        let displayed = leader_display(leader);
        // then
        assert_eq!(displayed, ',');
    }

    #[test]
    fn should_keep_the_substitute_one_display_column_wide() {
        // given
        let leader = '\t';
        // when
        let displayed = leader_display(leader);
        // then
        assert_eq!(displayed.width(), Some(1));
    }

    #[test]
    fn should_mention_the_walk_to_the_next_file_when_key_releases_are_reported() {
        // given
        let supports_keyboard_enhancement = true;
        // when
        let help = single_file_edge_help(supports_keyboard_enhancement);
        // then
        assert_eq!(
            help,
            "  j/k stop at the file's edges. Release and press again to walk on."
        );
    }

    #[test]
    fn should_not_mention_the_walk_when_key_releases_are_not_reported() {
        // given
        let supports_keyboard_enhancement = false;
        // when
        let help = single_file_edge_help(supports_keyboard_enhancement);
        // then
        assert_eq!(help, "  j/k stop at the file's edges.");
    }

    #[test]
    fn should_align_comment_mode_descriptions_after_the_key_column() {
        let keys = [
            "Tab/S-Tab",
            "Enter/Ctrl-Enter",
            "Ctrl-S",
            "Shift-Enter/Alt-Enter/Ctrl-J",
            "Up/Down, Ctrl-P/N",
            "Left/Right, Ctrl-B/F",
            "Ctrl-A/E, Home/End",
            "Ctrl/Alt-Left/Right, Alt-B/F",
            "Cmd-Left/Right",
            "Bksp/Ctrl-H",
            "Del/Ctrl-D",
            "Ctrl-W/Alt-Bksp/Cmd-Bksp",
            "Alt-D",
            "Ctrl-K",
            "Ctrl-U",
            "Esc/Ctrl-C",
            "comment_vim",
        ];

        let description_columns: Vec<usize> = keys
            .iter()
            .map(|key| {
                comment_mode_row(key, "description").spans[0]
                    .content
                    .width()
            })
            .collect();

        assert!(description_columns.iter().all(|&column| column == 31));
    }

    #[test]
    fn should_clamp_scroll_offset_when_a_resize_grows_the_viewport() {
        use crate::app::{DiffSource, InputMode};
        use crate::error::{Result, TuicrError};
        use crate::model::{DiffFile, DiffLine, FileStatus, ReviewSession, SessionDiffSource};
        use crate::syntax::SyntaxHighlighter;
        use crate::vcs::traits::{VcsBackend, VcsChangeStatus, VcsInfo, VcsType};
        use ratatui::{Terminal, backend::TestBackend};
        use std::path::{Path, PathBuf};

        struct Stub(VcsInfo);
        impl VcsBackend for Stub {
            fn info(&self) -> &VcsInfo {
                &self.0
            }
            fn get_working_tree_diff(&self, _h: &SyntaxHighlighter) -> Result<Vec<DiffFile>> {
                Err(TuicrError::NoChanges)
            }
            fn fetch_context_lines(
                &self,
                _p: &Path,
                _s: FileStatus,
                _r: Option<&str>,
                _a: u32,
                _b: u32,
            ) -> Result<Vec<DiffLine>> {
                Ok(Vec::new())
            }
            fn get_change_status(&self) -> Result<VcsChangeStatus> {
                Ok(VcsChangeStatus {
                    staged: false,
                    unstaged: false,
                })
            }
            fn file_line_count(&self, _p: &Path, _s: FileStatus, _r: Option<&str>) -> Result<u32> {
                Ok(0)
            }
        }

        // given a help popup scrolled to the bottom of a short terminal
        let info = VcsInfo {
            root_path: PathBuf::from("/tmp"),
            head_commit: "abcdef0123".to_string(),
            branch_name: Some("main".to_string()),
            vcs_type: VcsType::File,
        };
        let session = ReviewSession::new(
            info.root_path.clone(),
            info.head_commit.clone(),
            info.branch_name.clone(),
            SessionDiffSource::WorkingTree,
        );
        let mut app = App::build(
            Box::new(Stub(info.clone())),
            info,
            crate::theme::Theme::dark(),
            None,
            false,
            Vec::new(),
            session,
            DiffSource::WorkingTree,
            InputMode::Help,
            Vec::new(),
            None,
            None,
        )
        .expect("build app");
        let mut small = Terminal::new(TestBackend::new(120, 24)).unwrap();
        small.draw(|f| render_help(f, &mut app)).unwrap();
        app.help_state.scroll_offset = usize::MAX / 2;
        small.draw(|f| render_help(f, &mut app)).unwrap();

        // when the terminal grows
        let mut tall = Terminal::new(TestBackend::new(120, 60)).unwrap();
        tall.draw(|f| render_help(f, &mut app)).unwrap();

        // then the offset is at most the new maximum
        let max = app.help_state.total_lines - app.help_state.viewport_height;
        assert_eq!(app.help_state.scroll_offset, max);
    }

    /// The help text rendered with `bindings` over the default keys.
    fn help_lines(bindings: &[crate::input::Binding]) -> Vec<String> {
        use crate::app::{DiffSource, InputMode};
        use crate::model::{ReviewSession, SessionDiffSource};
        use crate::vcs::PrNoopVcs;
        use crate::vcs::traits::{VcsInfo, VcsType};
        use ratatui::{Terminal, backend::TestBackend};
        use std::path::PathBuf;

        let info = VcsInfo {
            root_path: PathBuf::from("/tmp"),
            head_commit: "abcdef0123".to_string(),
            branch_name: Some("main".to_string()),
            vcs_type: VcsType::File,
        };
        let session = ReviewSession::new(
            info.root_path.clone(),
            info.head_commit.clone(),
            info.branch_name.clone(),
            SessionDiffSource::WorkingTree,
        );
        let mut app = App::build(
            Box::new(PrNoopVcs::new(info.clone())),
            info,
            crate::theme::Theme::dark(),
            None,
            false,
            Vec::new(),
            session,
            DiffSource::WorkingTree,
            InputMode::Help,
            Vec::new(),
            None,
            None,
        )
        .expect("build app");
        app.keymap = crate::input::Keymap::build(app.leader_key, bindings).0;
        let mut terminal = Terminal::new(TestBackend::new(120, 24)).unwrap();
        terminal.draw(|f| render_help(f, &mut app)).unwrap();
        app.help_state.searchable_lines
    }

    #[test]
    fn should_show_the_default_keys_from_the_keymap() {
        // given
        let bindings = [];
        // when
        let lines = help_lines(&bindings);
        // then
        for row in [
            "  j/k       Scroll down/up",
            "  H/L       Move cursor to top/middle/bottom of viewport",
            "  Shift-Enter Expand/collapse all hidden context",
            "  Ctrl-d/u  Extend selection half page down/up",
            "  y/Y/Enter Confirm: submit",
            "  v/V/Esc   Cancel visual selection",
            "  ;e        Toggle file list visibility",
            "  {N}G      Go to source line N in current file",
            "  ?/q/Esc   Toggle this help",
        ] {
            assert!(lines.iter().any(|line| line == row), "{row:?}");
        }
    }

    #[test]
    fn should_show_a_configured_middle_viewport_jump_in_help() {
        // given
        let bindings = [crate::input::Binding::new(
            K::Diff,
            "M",
            A::GoToViewportMiddle,
        )];
        // when
        let lines = help_lines(&bindings);
        // then
        let row = "  H/M/L     Move cursor to top/middle/bottom of viewport";
        assert!(lines.iter().any(|line| line == row), "{row:?}");
    }

    #[test]
    fn should_show_a_rebound_key_on_the_row_of_its_action() {
        // given
        let bindings = [
            crate::input::Binding::new(K::Normal, "<leader>x", A::ToggleFileList),
            crate::input::Binding::new(K::Normal, "<leader>e", A::None),
            crate::input::Binding::new(K::Normal, "<leader>n", A::None),
        ];
        // when
        let lines = help_lines(&bindings);
        // then
        for row in [
            "  ;x        Toggle file list visibility",
            "  ;s        Toggle commit selector visibility (also `:set commits!`)",
            "  \u{2014}         Toggle relative line numbers (also `:set relativenumber!`)",
        ] {
            assert!(lines.iter().any(|line| line == row), "{row:?}");
        }
    }

    #[test]
    fn should_keep_the_count_prefix_on_a_rebound_row() {
        // given
        let bindings = [crate::input::Binding::new(K::Normal, "B", A::GoToBottom)];
        // when
        let lines = help_lines(&bindings);
        // then
        let row = "  {N}G/B    Go to source line N in current file";
        assert!(lines.iter().any(|line| line == row), "{row:?}");
    }

    #[test]
    fn should_drop_the_count_prefix_from_a_row_with_no_key() {
        // given
        let bindings = [crate::input::Binding::new(K::Normal, "G", A::None)];
        // when
        let lines = help_lines(&bindings);
        // then
        let row = "  \u{2014}         Go to source line N in current file";
        assert!(lines.iter().any(|line| line == row), "{row:?}");
    }

    #[test]
    fn should_keep_a_space_after_keys_wider_than_the_column() {
        assert_eq!(key_column("j/k"), "  j/k       ");
        assert_eq!(key_column("Shift-Enter"), "  Shift-Enter ");
    }

    #[test]
    fn should_list_a_command_for_every_action_that_has_one() {
        // Named only inside another row: `:set worddiff[!]`, `nominimal turns it off, minimal! toggles`.
        const UNLISTED: &[&str] = &["toggle-worddiff", "set-nominimal", "toggle-minimal"];
        // given
        let help = help_lines(&[]).join("\n");
        let names = |command: &str| {
            let command = format!(":{command}");
            help.match_indices(&command).any(|(at, _)| {
                // A longer command that starts with this one does not count.
                !help[at + command.len()..]
                    .starts_with(|c: char| c.is_alphanumeric() || c == '!' || c == '-')
            })
        };
        // when
        let unlisted: Vec<&str> = crate::input::ACTIONS
            .iter()
            .filter(|spec| !spec.commands.is_empty())
            .filter(|spec| !spec.commands.iter().any(|command| names(command)))
            .map(|spec| spec.name)
            .collect();
        // then
        assert_eq!(unlisted, UNLISTED);
    }
}
