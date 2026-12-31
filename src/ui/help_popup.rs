use std::borrow::Cow;

use crate::ui::app_layout::centered_rect;
use ratatui::{
    Frame,
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph, Wrap},
};
use unicode_width::UnicodeWidthStr;

use crate::app::{App, InputMode};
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

fn help_row(
    key: impl Into<Cow<'static, str>>,
    description: impl Into<Cow<'static, str>>,
) -> Line<'static> {
    Line::from(vec![
        Span::styled(key, Style::default().add_modifier(Modifier::BOLD)),
        Span::raw(description),
    ])
}

fn help_heading(text: impl Into<Cow<'static, str>>) -> Line<'static> {
    Line::from(Span::styled(
        text,
        Style::default().add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
    ))
}

fn comment_mode_row(key: &str, description: &'static str) -> Line<'static> {
    let padding = COMMENT_MODE_KEY_WIDTH.saturating_sub(key.width());
    help_row(format!("  {key}{}", " ".repeat(padding + 1)), description)
}

pub fn render_help(frame: &mut Frame, app: &mut App) {
    let theme = &app.theme;
    let leader = leader_display(app.leader_key);
    // The fullscreen selector can retain the review's last diff rectangle.
    let anchor = if app.overlay_return_mode == InputMode::CommitSelect {
        frame.area()
    } else {
        app.diff_area.unwrap_or(frame.area())
    };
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
        help_heading("Navigation"),
        Line::from(""),
        help_row(
            keys(K::Diff, &[A::CursorDown(1), A::CursorUp(1)]),
            "Scroll down/up",
        ),
        help_row(
            keys(K::Diff, &[A::ScrollViewDown(1), A::ScrollViewUp(1)]),
            "Scroll view down/up",
        ),
        help_row(
            keys(K::Diff, &[A::HalfPageDown, A::HalfPageUp]),
            "Half page down/up",
        ),
        help_row(
            keys(K::Diff, &[A::PageDown, A::PageUp]),
            "Full page down/up (also PageDown/PageUp)",
        ),
        help_row(
            keys(
                K::Diff,
                &[A::CenterCursor, A::CursorToTop, A::CursorToBottom],
            ),
            "Center cursor / scroll it to top / bottom of screen",
        ),
        help_row(
            keys(
                K::Diff,
                &[
                    A::GoToViewportTop,
                    A::GoToViewportMiddle,
                    A::GoToViewportBottom,
                ],
            ),
            "Move cursor to top/middle/bottom of viewport",
        ),
        help_row(
            "  {N}motion ",
            "Count prefix: repeat a move, scroll or jump N times",
        ),
        help_row(
            keys(K::Global, &[A::Redraw]),
            "Redraw the whole screen (works in every mode)",
        ),
        help_row(
            "  Ctrl-c x2 ",
            "Quit from any mode (second press within 2 seconds)",
        ),
        help_row(
            keys(K::Diff, &[A::GoToTop, A::GoToBottom]),
            "Go to first/last file",
        ),
        help_row(
            key_column(&go_to_line),
            "Go to source line N in current file",
        ),
        help_row(
            keys(K::Diff, &[A::PrevFile, A::NextFile]),
            "Jump to prev/next file",
        ),
        help_row(
            keys(K::Diff, &[A::PrevHunk, A::NextHunk]),
            "Jump to prev/next hunk",
        ),
        help_row(
            keys(K::Diff, &[A::NextComment, A::PrevComment]),
            "Jump to next/previous comment",
        ),
        help_row(
            keys(K::Diff, &[A::EnterSearchMode]),
            "Search within diff (case-insensitive regex)",
        ),
        help_row(
            keys(K::Diff, &[A::SearchNext, A::SearchPrev]),
            "Next/prev search match (wraps)",
        ),
        help_row(
            keys(K::Diff, &[A::ClearSearchHighlight]),
            "Clear search highlighting",
        ),
        help_row(
            keys(K::Diff, &[A::Select]),
            "Expand/collapse context (20 lines)",
        ),
        help_row(
            keys(K::Diff, &[A::SelectFull]),
            "Expand/collapse all hidden context",
        ),
        help_row(
            keys(K::Diff, &[A::ToggleFocus, A::ToggleFocusReverse]),
            "Toggle focus next/previous panel",
        ),
        help_row(
            keys(K::Diff, &[A::FocusPaneLeft, A::FocusPaneRight]),
            "Move focus left/right (side-by-side: between the two sides)",
        ),
        help_row(
            keys(K::Diff, &[A::FocusPaneUp, A::FocusPaneDown]),
            "Move focus up/down between panes",
        ),
        help_row(
            keys(K::Diff, &[A::ToggleFileList]),
            "Toggle file list visibility",
        ),
        help_row(
            keys(K::Diff, &[A::ToggleCommits]),
            "Toggle commit selector visibility (also `:set commits!`)",
        ),
        help_row(
            keys(K::Diff, &[A::ToggleSingleFileView]),
            "Toggle single-file view (also `:focus` / `:f`)",
        ),
        help_row(
            keys(K::Diff, &[A::FilePicker]),
            "Pick a file from a popup and jump to it (`/` filters)",
        ),
        help_row(
            keys(K::Diff, &[A::ToggleRelativeNumber]),
            "Toggle relative line numbers (also `:set relativenumber!`)",
        ),
        help_row(
            keys(K::Diff, &[A::ScrollLeft(4), A::ScrollRight(4)]),
            "Scroll diff left/right (or ←/→)",
        ),
        Line::from(""),
        help_heading(format!("Single-file view (`:focus`, `:f`, {leader}f)")),
        Line::from(""),
        Line::from(Span::raw(
            "  One file at a time. }/{ switch files, ]/[ walk across hunks. Default in `--all-files`.",
        )),
        Line::from(Span::raw(single_file_edge_help(
            app.supports_keyboard_enhancement,
        ))),
        Line::from(""),
        help_heading("Commit Selector (multi-commit reviews)"),
        Line::from(""),
        Line::from(Span::raw(
            "  ✓ marks commits covered by your latest submitted review.",
        )),
        help_row(
            keys(K::Commits, &[A::CursorDown(1), A::CursorUp(1)]),
            "Navigate commits",
        ),
        help_row(
            keys(K::Commits, &[A::ToggleExpand]),
            "Toggle commit selection (updates diff)",
        ),
        help_row(
            keys(K::Commits, &[A::Select]),
            "Select only this commit (updates diff)",
        ),
        help_row(
            keys(K::Commits, &[A::CycleCommitPrev, A::CycleCommitNext]),
            "Cycle through individual commits",
        ),
        help_row(
            keys(K::Commits, &[A::ClearSearchHighlight]),
            "Return focus to diff",
        ),
        Line::from(""),
        help_heading("Review Target Selector"),
        Line::from(""),
        help_row(
            keys(
                K::Targets,
                &[A::TargetSelectorTabNext, A::TargetSelectorTabPrev],
            ),
            "Switch tabs",
        ),
        help_row(
            keys(K::Targets, &[A::CursorDown(1), A::CursorUp(1)]),
            "Move row",
        ),
        help_row(
            keys(K::Targets, &[A::ToggleSelect]),
            "Toggle commit selection (Local tab only)",
        ),
        help_row(
            keys(K::Targets, &[A::Select]),
            "Open selected target or load more",
        ),
        help_row(
            keys(K::Targets, &[A::EnterSearchMode]),
            "Filter loaded PR rows (Pull Requests tab)",
        ),
        help_row(
            keys(K::Targets, &[A::TogglePrReviewRequestedFilter]),
            "Cycle PR scope: all / requested (search with pr_search) / requested (me)",
        ),
        help_row(
            keys(K::Targets, &[A::SessionsTabToggleShowEmpty]),
            "Show/hide empty saved reviews (Sessions tab)",
        ),
        help_row(
            keys(K::Targets, &[A::SessionsTabDelete]),
            "Delete saved review, with confirm (Sessions tab)",
        ),
        help_row(
            keys(K::Targets, &[A::CopyUrl, A::OpenUrl]),
            "Copy / open the highlighted PR's URL (Pull Requests tab)",
        ),
        help_row(keys(K::Targets, &[A::ExitMode]), "Return to the diff"),
        Line::from(""),
        help_heading("Apply Reviewed State"),
        Line::from(""),
        help_row(
            keys(K::ApplyReview, &[A::CursorDown(1), A::CursorUp(1)]),
            "Navigate saved source reviews in this checkout",
        ),
        help_row(
            keys(K::ApplyReview, &[A::EnterSearchMode]),
            "Filter source review slugs",
        ),
        help_row(
            keys(K::ApplyReview, &[A::Select]),
            "Apply matching reviewed marks (not comments)",
        ),
        help_row(
            keys(K::ApplyReview, &[A::ExitMode]),
            "Cancel filter / picker",
        ),
        Line::from(""),
        help_heading("Submit Action Picker (PR mode)"),
        Line::from(""),
        help_row(
            keys(K::SubmitPicker, &[A::CursorDown(1), A::CursorUp(1)]),
            "Navigate review events",
        ),
        help_row(
            keys(K::SubmitPicker, &[A::Select]),
            "Submit the selected event",
        ),
        help_row(keys(K::SubmitPicker, &[A::ExitMode]), "Cancel"),
        Line::from(""),
        help_heading("Submit Resolver and Confirm (PR mode)"),
        Line::from(""),
        help_row(
            keys(K::SubmitResolver, &[A::CursorDown(1), A::CursorUp(1)]),
            "Resolver: move between comments that cannot post inline",
        ),
        help_row(
            keys(K::SubmitResolver, &[A::Select, A::ToggleSelect]),
            "Resolver: toggle Move to summary / Omit",
        ),
        help_row(
            keys(K::SubmitResolver, &[A::SubmitResolverAdvance]),
            "Resolver: continue to the submit",
        ),
        help_row(keys(K::SubmitConfirm, &[A::ConfirmYes]), "Confirm: submit"),
        help_row(
            keys(K::SubmitConfirm, &[A::SubmitReloadPr]),
            "Confirm: reload the PR when its head moved",
        ),
        help_row(keys(K::SubmitConfirm, &[A::ConfirmNo]), "Cancel the submit"),
        Line::from(""),
        help_heading("File Tree"),
        Line::from(""),
        help_row(
            keys(K::FileTree, &[A::ToggleExpand]),
            "Toggle expand directory",
        ),
        help_row(keys(K::FileTree, &[A::Select]), "Expand dir / Jump to file"),
        help_row(keys(K::FileTree, &[A::ExpandAll]), "Expand all directories"),
        help_row(
            keys(K::FileTree, &[A::CollapseAll]),
            "Collapse all directories",
        ),
        help_row(
            keys(K::FileTree, &[A::FileTreeFilterInclude]),
            "Filter to files matching a regex (hides others from tree + diff)",
        ),
        help_row(
            keys(K::FileTree, &[A::FileTreeFilterExclude]),
            "Filter out files matching a regex",
        ),
        help_row(
            keys(
                K::FileTree,
                &[A::FileTreeClearInclude, A::FileTreeClearExclude],
            ),
            "Clear the include/exclude filter",
        ),
        help_row(
            keys(K::FileTree, &[A::EnterSearchMode]),
            "Search file paths; n/N step matches (selection only)",
        ),
        Line::from(Span::raw(
            "  Patterns are case-insensitive and match the whole relative path.",
        )),
        Line::from(Span::raw(
            "  :set noreviewed hides files already marked reviewed.",
        )),
        Line::from(""),
        help_heading("Comment Navigator"),
        Line::from(""),
        help_row(
            keys(K::Comments, &[A::CursorDown(1), A::CursorUp(1)]),
            "Navigate comments",
        ),
        help_row(
            keys(K::Comments, &[A::ScrollLeft(4), A::ScrollRight(4)]),
            "Scroll comment rows left/right",
        ),
        help_row(keys(K::Comments, &[A::Select]), "Jump to selected comment"),
        Line::from(""),
        help_heading("Review Actions"),
        Line::from(""),
        help_row(
            keys(K::Diff, &[A::ToggleReviewed]),
            "Toggle file reviewed (PR description: collapse)",
        ),
        help_row(
            keys(K::Diff, &[A::ToggleHunkReviewed]),
            "Toggle hunk reviewed",
        ),
        help_row(
            keys(K::Diff, &[A::ToggleExpand]),
            "Expand / collapse the current file",
        ),
        help_row(keys(K::Diff, &[A::AddLineComment]), "Add line comment"),
        help_row(keys(K::Diff, &[A::AddFileComment]), "Add file comment"),
        help_row(keys(K::Diff, &[A::AddReviewComment]), "Add review comment"),
        help_row(keys(K::Diff, &[A::EditComment]), "Edit comment at cursor"),
        help_row(
            keys(K::Diff, &[A::EditCommentAtEnd]),
            "Edit comment at cursor, text cursor at end (vim mode only)",
        ),
        help_row(
            keys(K::Diff, &[A::DeleteComment]),
            "Delete comment at cursor",
        ),
        help_row(
            keys(K::Diff, &[A::ExportToClipboard]),
            "Yank: mouse selection if any, else review to clipboard",
        ),
        help_row(
            keys(K::Diff, &[A::CopyCommentAtCursor]),
            "Copy comment at cursor to clipboard",
        ),
        help_row(
            keys(K::Diff, &[A::CopyUrl]),
            "Copy the open PR URL to clipboard (PR mode)",
        ),
        help_row(
            keys(K::Diff, &[A::OpenUrl]),
            "Open the open PR in the default browser (PR mode)",
        ),
        help_row(
            keys(K::Diff, &[A::EditFile]),
            "Open focused file in editor config / $EDITOR",
        ),
        help_row(
            keys(K::Diff, &[A::EnterVisualMode]),
            "Enter visual mode for range comments",
        ),
        help_row(
            "  paste     ",
            "Comment on cursor line/selection with the pasted text",
        ),
        Line::from(""),
        help_heading("Visual Mode"),
        Line::from(""),
        help_row(
            keys(K::Visual, &[A::CursorDown(1), A::CursorUp(1)]),
            "Extend selection down/up",
        ),
        help_row(
            keys(K::Visual, &[A::HalfPageDown, A::HalfPageUp]),
            "Extend selection half page down/up",
        ),
        help_row(
            keys(K::Visual, &[A::PageDown, A::PageUp]),
            "Extend selection a page down/up (PgDn/PgUp)",
        ),
        help_row(
            keys(K::Visual, &[A::AddRangeComment]),
            "Create comment for selected range",
        ),
        help_row(
            keys(K::Visual, &[A::AddRangeSuggestion]),
            "Suggest changes to selected code",
        ),
        help_row(
            keys(K::Visual, &[A::CopySelection]),
            "Copy selected source lines to clipboard",
        ),
        help_row(keys(K::Visual, &[A::ExitMode]), "Cancel visual selection"),
        Line::from(""),
        help_heading("Comment Mode"),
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
        help_heading("Commands"),
        Line::from(""),
        help_row("  :{N}      ", "Jump to new-side line N in current file"),
        help_row(
            "  :o{N}     ",
            "Jump to old-side line N in current file (matches deletions)",
        ),
        help_row(
            "  Tab       ",
            "Complete or cycle command names in the : prompt",
        ),
        help_row("  :w        ", "Save review session"),
        help_row(
            "  :e        ",
            "Reload diff files and comments (in PR mode: refetch PR; may switch session)",
        ),
        help_row(
            "  :edit     ",
            "Open focused file in editor config / $EDITOR",
        ),
        help_row("  :clip     ", "Copy review to clipboard"),
        help_row(
            "  :clipq    ",
            "Copy review to clipboard and quit without saving",
        ),
        help_row("  :file <p> ", "Write review to file <p>"),
        help_row(
            "  :copy-url ",
            "Copy the open PR URL to clipboard (PR mode)",
        ),
        help_row(
            "  :open-url ",
            "Open the open PR in the default browser (PR mode)",
        ),
        help_row(
            "  :wrap     ",
            "Toggle line wrap in diff view (also `:set wrap!`)",
        ),
        help_row("  :set wrap ", "Enable line wrap in diff view"),
        help_row(
            "  :vim      ",
            "Toggle vim comment editing (:novim disables, :set vim enables)",
        ),
        help_row("  :help     ", "Open this help screen"),
        help_row("  :messages ", "Open full details for the current error"),
        help_row(
            "  :summary  ",
            "Pending comments; j/k select, dd delete, Enter jumps",
        ),
        help_row("  :stage    ", "Stage reviewed files"),
        help_row("  :diff     ", "Toggle unified/side-by-side diff view"),
        help_row(
            "  :theme    ",
            "Open the theme picker; :theme <name> applies directly",
        ),
        help_row(
            "  :focus    ",
            format!("Toggle single-file view (alias `:f`, {leader}f)"),
        ),
        help_row("  :targets  ", "Open the review target selector"),
        help_row(
            "  :commits  ",
            "Open the selector on Local (commits, staged/unstaged)",
        ),
        help_row("  :prs      ", "Open the selector on Pull Requests"),
        help_row(
            "  :sessions ",
            "Open the selector on Sessions (alias `:reviews`)",
        ),
        help_row(
            "  :apply-review ",
            "Apply matching marks from a saved review to this local commit range",
        ),
        help_row(
            "  :comments unresolved",
            "  Show unresolved remote comments (PR mode, default)",
        ),
        help_row(
            "  :comments all",
            "  Show all remote comments incl. resolved/outdated",
        ),
        help_row("  :comments hide", "  Hide remote comments in PR mode"),
        help_row(
            "  :submit       ",
            "Pick a review event from a menu (Comment / Approve / Request changes / Draft)",
        ),
        help_row(
            "  :submit comment",
            "  Submit a COMMENT review (skips the picker, shows confirm modal)",
        ),
        help_row(
            "  :submit approve",
            "  Submit an APPROVE review to the forge",
        ),
        help_row(
            "  :submit request-changes",
            "  Submit a REQUEST_CHANGES review to the forge",
        ),
        help_row(
            "  :submit draft",
            "  Push a pending (draft) review to the forge",
        ),
        help_row("  :ready", "  Mark the draft PR ready for review"),
        help_row("  :draft", "  Convert the PR back to a draft"),
        help_row(
            "  :set relativenumber[!]",
            "  Enable/toggle relative rendered-row numbers",
        ),
        help_row(
            "  :set norelativenumber",
            "  Disable relative rendered-row numbers",
        ),
        help_row(
            "  :set worddiff[!]",
            "  Enable/toggle word-level emphasis of changed words",
        ),
        help_row(
            "  :set noworddiff",
            "  Disable word-level emphasis of changed words",
        ),
        help_row("  :set commits", "  Show inline commit selector"),
        help_row("  :set nocommits", "  Hide inline commit selector"),
        help_row("  :set commits!", "  Toggle inline commit selector"),
        help_row(
            "  :set reviewed",
            "  Show files marked reviewed (noreviewed hides, reviewed! or :reviewed toggles)",
        ),
        help_row(
            "  :set minimal",
            "  Minimal UI (nominimal turns it off, minimal! toggles)",
        ),
        help_row(
            "  :set generated",
            "  Collapse files marked generated in .gitattributes",
        ),
        help_row("  :set nogenerated", "  Show generated files"),
        help_row(
            "  :set generated!",
            "  Toggle generated file collapse (alias :generated)",
        ),
        help_row("  :clear    ", "Clear all comments and reviewed marks"),
        help_row("  :clearc   ", "Clear comments only"),
        help_row("  :q        ", "Quit"),
        help_row("  :q!       ", "Force quit"),
        help_row(
            "  :wq/:x    ",
            "Save and quit (asks to copy the review if comments exist)",
        ),
        help_row(
            keys(K::Diff, &[A::ExportQuit]),
            "Save, copy the review if comments exist, and quit",
        ),
        help_row(keys(K::Diff, &[A::ForceQuit]), "Quit without saving"),
        help_row("  :version  ", "Show tuicr version"),
        help_row("  :update   ", "Check for updates"),
        Line::from(""),
        help_row(
            keys(K::Help, &[A::EnterSearchMode]),
            "Search within this help (case-insensitive)",
        ),
        help_row(
            keys(K::Help, &[A::SearchNext, A::SearchPrev]),
            "Next/previous help search match",
        ),
        help_row(keys(K::Help, &[A::ToggleHelp]), "Toggle this help"),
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
    fn should_display_leaders_with_width_preserving_substitution() {
        // (leader, expected_char, expected_display_width_when_set)
        // Space is substituted for a visible open-box glyph, comma is unchanged,
        // tab substitutes to a single-column glyph (width check for tab only).
        let rows: &[(char, char, Option<usize>)] = &[
            (' ', '\u{2423}', None),
            (',', ',', None),
            ('\t', leader_display('\t'), Some(1)),
        ];
        for (leader, expected_char, expected_width) in rows {
            let displayed = leader_display(*leader);
            assert_eq!(displayed, *expected_char, "leader={leader:?}");
            if let Some(w) = expected_width {
                assert_eq!(displayed.width(), Some(*w), "leader={leader:?}");
            }
        }
    }

    #[test]
    fn should_render_single_file_edge_help_per_keyboard_enhancement() {
        let rows: &[(bool, &str)] = &[
            (
                true,
                "  j/k stop at the file's edges. Release and press again to walk on.",
            ),
            (false, "  j/k stop at the file's edges."),
        ];
        for (supports, expected) in rows {
            assert_eq!(
                single_file_edge_help(*supports),
                *expected,
                "supports={supports}"
            );
        }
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
