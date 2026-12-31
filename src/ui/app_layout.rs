use ratatui::{
    Frame,
    layout::{Constraint, Direction, Flex, Layout, Rect},
    text::Line,
    widgets::Block,
};
use unicode_width::UnicodeWidthStr;

use crate::app::{
    App, CommentNavigatorItem, ConfirmAction, FileListPosition, FocusedPanel, InputMode,
};
use crate::ui::comment_navigator::{render_comment_navigator, widest_navigator_title};
use crate::ui::diff_view::render_diff_view;
use crate::ui::file_list::{file_list_desired_width, file_tree_lines, render_file_list};
use crate::ui::inline_commit_selector::render_inline_commit_selector;
use crate::ui::selector::render_commit_select;
use crate::ui::{
    comment_panel, file_picker, help_popup, status_bar, styles, submit_modals, summary_popup,
    theme_picker,
};

const FILE_LIST_MIN_HEIGHT: u16 = 4;
const SIDEBAR_MAX_PERCENT: u16 = 20;
const TOP_PANEL_MAX_PERCENT: u16 = 30;
const TOP_COMMENT_NAVIGATOR_MAX_PERCENT: u16 = 40;
const COMMENT_NAVIGATOR_MIN_HEIGHT: u16 = 4;
const COMMENT_NAVIGATOR_MAX_HEIGHT: u16 = 12;

pub fn render(frame: &mut Frame, app: &mut App) {
    // Color what this frame shows before any line is built; see
    // `App::color_visible_hunks`.
    app.color_visible_hunks(frame.area().height as usize);

    frame.render_widget(
        Block::default().style(styles::panel_style(&app.theme)),
        frame.area(),
    );

    if app.input_mode == InputMode::MessageDetails {
        help_popup::render_message_details(frame, app);
        return;
    }

    let selector_background = app.input_mode == InputMode::CommitSelect
        || (app.input_mode == InputMode::Confirm
            && app.pending_confirm.map(ConfirmAction::return_mode)
                == Some(InputMode::CommitSelect))
        || (app.input_mode == InputMode::Command
            && app.command_return_mode == InputMode::CommitSelect)
        || (app.input_mode == InputMode::Help
            && app.overlay_return_mode == InputMode::CommitSelect)
        || (app.searching_help() && app.overlay_return_mode == InputMode::CommitSelect);
    if selector_background {
        render_commit_select(frame, app);
        let area = frame.area();
        let footer = Rect::new(
            area.x,
            area.bottom().saturating_sub(1),
            area.width,
            area.height.min(1),
        );
        if matches!(app.input_mode, InputMode::Command | InputMode::Search) {
            status_bar::render_status_bar(frame, app, footer);
            status_bar::render_command_completion_popup(frame, app, footer);
        }
        if app.input_mode == InputMode::Help || app.searching_help() {
            help_popup::render_help(frame, app);
        }
        if let Some(confirm) = active_confirm(app) {
            comment_panel::render_confirm_dialog(frame, app, confirm.prompt());
        }
        return;
    }

    // Clear cursor position before rendering (will be set if in Comment mode)
    app.comment_cursor_screen_pos = None;

    // Minimal mode gives the diff the brand header's row. The footer row is
    // always reserved so the diff never shifts by a line when a message or
    // the dirty flag comes and goes; idle minimal mode just leaves it blank.
    let show_header = !app.minimal_ui;
    let mut constraints = Vec::with_capacity(3);
    if show_header {
        constraints.push(Constraint::Length(1));
    }
    constraints.push(Constraint::Min(0));
    constraints.push(Constraint::Length(1));
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints(constraints)
        .split(frame.area());

    let (main, footer) = if show_header {
        (chunks[1], chunks[2])
    } else {
        (chunks[0], chunks[1])
    };
    // Draw the header after the body: the diff pane measures the viewport width
    // and can land a deferred single-file start while rendering, and the header
    // names the cursor's file when the diff is the sole pane.
    render_main_content(frame, app, main);
    if show_header {
        status_bar::render_header(frame, app, chunks[0]);
    }
    if app.shows_status_bar() {
        status_bar::render_status_bar(frame, app, footer);
        status_bar::render_command_completion_popup(frame, app, footer);
    }

    // Keep help visible while its search prompt is active.
    if app.input_mode == InputMode::Help || app.searching_help() {
        help_popup::render_help(frame, app);
    }

    // Comment input is now rendered inline in the diff view

    if let Some(confirm) = active_confirm(app) {
        comment_panel::render_confirm_dialog(frame, app, confirm.prompt());
    }

    // Submit-flow modals.
    if app.input_mode == InputMode::SubmitResolver {
        submit_modals::render_submit_resolver(frame, app);
    }
    if app.input_mode == InputMode::SubmitConfirm {
        submit_modals::render_submit_confirm(frame, app);
    }
    if app.input_mode == InputMode::SubmitActionPicker {
        submit_modals::render_submit_action_picker(frame, app);
    }
    if app.input_mode == InputMode::ThemePicker {
        theme_picker::render_theme_picker(frame, app);
    }
    if app.input_mode == InputMode::FilePicker {
        file_picker::render_file_picker(frame, app);
    }
    if app.input_mode == InputMode::ApplyReview {
        super::apply_review::render_apply_review(frame, app);
    }

    // Position terminal cursor for IME when in Comment mode
    // Always set a cursor position to prevent IME from showing at (0,0)
    if app.input_mode == InputMode::Comment {
        let (col, row) = app.comment_cursor_screen_pos.unwrap_or_else(|| {
            // Fallback: position cursor in the diff area or at a reasonable default
            // Use the diff area if available, otherwise use the main content area
            if let Some(diff_area) = app.diff_area {
                // Position at the start of the diff inner area (after border)
                (diff_area.x + 1, diff_area.y + 1)
            } else {
                // Last resort: position at the main content area
                (main.x + 1, main.y + 1)
            }
        });
        frame.set_cursor_position(ratatui::layout::Position { x: col, y: row });
    }
}

fn render_main_content(frame: &mut Frame, app: &mut App, area: Rect) {
    let content_area = if app.input_mode != InputMode::Summary && app.has_inline_commit_selector() {
        let selector_height = (app.review_commits.len() as u16 + 2).min(8); // N items + 2 borders, capped
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(selector_height), Constraint::Min(0)])
            .split(area);
        render_inline_commit_selector(frame, app, chunks[0]);
        chunks[1]
    } else {
        app.commit_list_inner_area = None;
        area
    };

    if app.show_file_list {
        const DIFF: Constraint = Constraint::Fill(1);
        let visible_items = app.build_visible_items();
        let tree_lines = file_tree_lines(app, &visible_items);
        let comment_items = app.build_comment_navigator_items();
        if app.file_list_position == FileListPosition::Top {
            let top_height =
                top_panel_height(tree_lines.len(), comment_items.len(), content_area.height);
            let chunks = Layout::default()
                .direction(Direction::Vertical)
                .constraints([Constraint::Length(top_height), DIFF])
                .split(content_area);
            let (top_area, diff_area) = (chunks[0], chunks[1]);

            if !comment_items.is_empty() && App::top_comment_navigator_fits(top_area.width) {
                let desired_nav =
                    u16::try_from(widest_navigator_title(comment_items.len()).width() + 2)
                        .unwrap_or(u16::MAX);
                let max_nav = ((u32::from(top_area.width)
                    * u32::from(TOP_COMMENT_NAVIGATOR_MAX_PERCENT)
                    / 100) as u16)
                    .max(App::TOP_COMMENT_NAVIGATOR_MIN_WIDTH)
                    .min(top_area.width / 2);
                let nav_width = desired_nav
                    .max(App::TOP_COMMENT_NAVIGATOR_MIN_WIDTH)
                    .min(max_nav);
                let top_chunks = Layout::default()
                    .direction(Direction::Horizontal)
                    .constraints([Constraint::Fill(1), Constraint::Length(nav_width)])
                    .split(top_area);

                app.file_list_area = Some(top_chunks[0]);
                app.comment_navigator_area = Some(top_chunks[1]);
                render_file_list(frame, app, top_chunks[0], &visible_items, tree_lines);
                render_comment_navigator(frame, app, top_chunks[1], &comment_items);
            } else {
                app.file_list_area = Some(top_area);
                app.comment_navigator_area = None;
                app.comment_navigator_inner_area = None;
                if app.focused_panel == FocusedPanel::Comments {
                    app.focused_panel = FocusedPanel::FileList;
                }
                render_file_list(frame, app, top_area, &visible_items, tree_lines);
            }
            render_content_view(frame, app, diff_area);
            return;
        }

        let sidebar = Constraint::Length(sidebar_width(
            app,
            &tree_lines,
            &comment_items,
            content_area.width,
        ));
        let (sidebar_area, diff_area) = match app.file_list_position {
            FileListPosition::Left => {
                let chunks = Layout::default()
                    .direction(Direction::Horizontal)
                    .constraints([sidebar, DIFF])
                    .split(content_area);
                (chunks[0], chunks[1])
            }
            FileListPosition::Right => {
                let chunks = Layout::default()
                    .direction(Direction::Horizontal)
                    .constraints([DIFF, sidebar])
                    .split(content_area);
                (chunks[1], chunks[0])
            }
            FileListPosition::Top => unreachable!("handled above"),
        };

        if !comment_items.is_empty() && side_comment_navigator_fits(sidebar_area.height) {
            let available_comment_height = sidebar_area.height.saturating_sub(FILE_LIST_MIN_HEIGHT);
            let max_comment_height = COMMENT_NAVIGATOR_MAX_HEIGHT.min(available_comment_height);
            let desired_comment_height = comment_items.len() as u16 + 2;
            let comment_height = desired_comment_height
                .min(max_comment_height)
                .max(COMMENT_NAVIGATOR_MIN_HEIGHT);
            let sidebar_chunks = Layout::default()
                .direction(Direction::Vertical)
                .constraints([
                    Constraint::Min(FILE_LIST_MIN_HEIGHT),
                    Constraint::Length(comment_height),
                ])
                .split(sidebar_area);

            app.file_list_area = Some(sidebar_chunks[0]);
            app.comment_navigator_area = Some(sidebar_chunks[1]);
            render_file_list(frame, app, sidebar_chunks[0], &visible_items, tree_lines);
            render_comment_navigator(frame, app, sidebar_chunks[1], &comment_items);
        } else {
            app.file_list_area = Some(sidebar_area);
            app.comment_navigator_area = None;
            app.comment_navigator_inner_area = None;
            if app.focused_panel == FocusedPanel::Comments {
                app.focused_panel = FocusedPanel::FileList;
            }
            render_file_list(frame, app, sidebar_area, &visible_items, tree_lines);
        }
        render_content_view(frame, app, diff_area);
    } else {
        app.file_list_area = None;
        app.file_list_inner_area = None;
        app.comment_navigator_area = None;
        app.comment_navigator_inner_area = None;
        render_content_view(frame, app, content_area);
    }
}

pub(crate) fn side_comment_navigator_fits(content_height: u16) -> bool {
    content_height >= FILE_LIST_MIN_HEIGHT + COMMENT_NAVIGATOR_MIN_HEIGHT
}

/// Height of the top file-list strip: what its rows (and the comment navigator
/// when shown beside it) need plus borders, capped at `TOP_PANEL_MAX_PERCENT`
/// of the content height.
fn top_panel_height(tree_line_count: usize, comment_item_count: usize, content_height: u16) -> u16 {
    let rows = tree_line_count.max(comment_item_count).max(1);
    let desired = u16::try_from(rows).unwrap_or(u16::MAX).saturating_add(2);
    let cap = ((u32::from(content_height) * u32::from(TOP_PANEL_MAX_PERCENT) / 100) as u16)
        .max(3)
        .min(content_height / 2);
    desired.min(cap)
}

/// Width of the sidebar: what the file list and the comment navigator's title
/// need, capped at `SIDEBAR_MAX_PERCENT` of the content width. A fixed share
/// left most of the column empty on wide terminals.
fn sidebar_width(
    app: &App,
    tree_lines: &[Line],
    comment_items: &[CommentNavigatorItem],
    content_width: u16,
) -> u16 {
    let mut desired = file_list_desired_width(app, tree_lines);
    if !comment_items.is_empty() {
        let title = widest_navigator_title(comment_items.len()).width() + 2;
        desired = desired.max(u16::try_from(title).unwrap_or(u16::MAX));
    }
    let cap = u32::from(content_width) * u32::from(SIDEBAR_MAX_PERCENT) / 100;
    desired.min(cap as u16)
}

fn render_content_view(frame: &mut Frame, app: &mut App, area: Rect) {
    app.diff_area = Some(area);
    if app.input_mode == InputMode::Summary {
        summary_popup::render_summary(frame, app, area);
    } else {
        render_diff_view(frame, app, area);
    }
}

/// The prompt to draw, if keys are currently routed to it. Gating on the mode
/// as well as `pending_confirm` keeps a prompt that outlived its mode (e.g. a
/// PR open landing mid-prompt) from being drawn where Y/N cannot reach it.
fn active_confirm(app: &App) -> Option<ConfirmAction> {
    (app.input_mode == InputMode::Confirm)
        .then_some(app.pending_confirm)
        .flatten()
}

/// Rect of `percent_x` x `percent_y` of `area`, centered in it.
pub(crate) fn centered_rect(percent_x: u16, percent_y: u16, area: Rect) -> Rect {
    let vertical = Layout::vertical([Constraint::Percentage(percent_y)]).flex(Flex::Center);
    let horizontal = Layout::horizontal([Constraint::Percentage(percent_x)]).flex(Flex::Center);
    let [area] = vertical.areas(area);
    let [area] = horizontal.areas(area);
    area
}

#[cfg(test)]
mod tests {
    //! Layout checks for `file_list_position`: the sidebar renders on the
    //! configured side, and mouse hit-testing follows it.
    use crate::app::{App, DiffSource, DiffViewMode, FileListPosition, FocusedPanel, InputMode};
    use crate::handler::handle_mouse_event;
    use crate::model::{DiffFile, DiffLine, FileStatus, ReviewSession, SessionDiffSource};
    use crate::vcs::traits::{VcsBackend, VcsInfo, VcsType};
    use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::buffer::Buffer;
    use ratatui::layout::Rect;
    use std::path::PathBuf;

    struct StubVcs(VcsInfo);
    impl VcsBackend for StubVcs {
        fn info(&self) -> &VcsInfo {
            &self.0
        }
        fn get_working_tree_diff(
            &self,
            _hl: &crate::syntax::SyntaxHighlighter,
        ) -> crate::error::Result<Vec<DiffFile>> {
            Ok(Vec::new())
        }
        fn fetch_context_lines(
            &self,
            _path: &std::path::Path,
            _status: FileStatus,
            _ref_commit: Option<&str>,
            _start: u32,
            _end: u32,
        ) -> crate::error::Result<Vec<DiffLine>> {
            Ok(Vec::new())
        }
        fn file_line_count(
            &self,
            _path: &std::path::Path,
            _status: FileStatus,
            _ref_commit: Option<&str>,
        ) -> crate::error::Result<u32> {
            Ok(0)
        }
    }

    fn file(path: &str) -> DiffFile {
        DiffFile {
            old_path: None,
            new_path: Some(PathBuf::from(path)),
            status: FileStatus::Modified,
            hunks: vec![],
            is_binary: false,
            is_too_large: false,
            is_unavailable: false,
            is_commit_message: false,
            content_hash: 0,
        }
    }

    fn app_with(position: FileListPosition) -> App {
        let vcs_info = VcsInfo {
            root_path: PathBuf::from("/tmp"),
            head_commit: "head".into(),
            branch_name: Some("main".into()),
            vcs_type: VcsType::Git,
        };
        let session = ReviewSession::new(
            vcs_info.root_path.clone(),
            vcs_info.head_commit.clone(),
            vcs_info.branch_name.clone(),
            SessionDiffSource::WorkingTree,
        );
        let mut app = App::build(
            Box::new(StubVcs(vcs_info.clone())),
            vcs_info,
            crate::theme::Theme::dark(),
            None,
            false,
            ["a.rs", "b.rs", "c.rs"].iter().map(|p| file(p)).collect(),
            session,
            DiffSource::WorkingTree,
            InputMode::Normal,
            Vec::new(),
            None,
            None,
        )
        .expect("build app");
        app.show_file_list = true;
        app.file_list_position = position;
        app.focused_panel = FocusedPanel::Diff;
        app
    }

    fn draw(app: &mut App) -> Buffer {
        let backend = TestBackend::new(100, 24);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| crate::ui::render(frame, app))
            .expect("draw frame");
        terminal.backend().buffer().clone()
    }

    fn column_of(buffer: &Buffer, needle: &str) -> u16 {
        for y in 0..buffer.area.height {
            let row: String = (0..buffer.area.width)
                .map(|x| buffer[(x, y)].symbol().to_string())
                .collect();
            if let Some(byte) = row.find(needle) {
                return row[..byte].chars().count() as u16;
            }
        }
        panic!("{needle:?} not rendered");
    }

    fn mouse(app: &mut App, kind: MouseEventKind, x: u16, y: u16) {
        handle_mouse_event(
            app,
            MouseEvent {
                kind,
                column: x,
                row: y,
                modifiers: KeyModifiers::NONE,
            },
        );
    }

    #[test]
    fn file_list_renders_left_of_the_diff_by_default() {
        let mut app = app_with(FileListPosition::default());
        let buffer = draw(&mut app);

        let files = app.file_list_area.expect("file list drawn");
        let diff = app.diff_area.expect("diff drawn");
        assert_eq!(files.x, 0);
        assert_eq!(files.right(), diff.x);
        assert_eq!(diff.right(), 100);
        assert!(column_of(&buffer, "Files") < diff.x);
    }

    #[test]
    fn file_list_renders_right_of_the_diff_when_configured() {
        for mode in [DiffViewMode::Unified, DiffViewMode::SideBySide] {
            let mut app = app_with(FileListPosition::Right);
            app.diff_view_mode = mode;
            let buffer = draw(&mut app);

            let files = app.file_list_area.expect("file list drawn");
            let diff = app.diff_area.expect("diff drawn");
            assert_eq!(diff.x, 0, "{mode:?}");
            assert_eq!(diff.right(), files.x, "{mode:?}");
            assert_eq!(files.right(), 100, "{mode:?}");
            // Same width as the left layout, just mirrored.
            let mut left = app_with(FileListPosition::Left);
            left.diff_view_mode = mode;
            draw(&mut left);
            let left_files = left.file_list_area.expect("left file list drawn");
            assert_eq!(files.width, left_files.width, "{mode:?}");
            assert!(files.width < 20, "{mode:?}: sized to its rows, not a fifth");
            assert!(column_of(&buffer, "Files") >= files.x, "{mode:?}");
            let inner = app.diff_inner_area.expect("diff inner drawn");
            assert!(inner.right() <= files.x, "{mode:?}");
        }
    }

    #[test]
    fn file_list_renders_above_the_diff_when_configured() {
        for mode in [DiffViewMode::Unified, DiffViewMode::SideBySide] {
            let mut app = app_with(FileListPosition::Top);
            app.diff_view_mode = mode;
            let buffer = draw(&mut app);

            let files = app.file_list_area.expect("file list drawn");
            let diff = app.diff_area.expect("diff drawn");
            assert_eq!(files.x, 0, "{mode:?}");
            assert_eq!(files.width, 100, "{mode:?}: file list uses full width");
            assert_eq!(diff.x, 0, "{mode:?}");
            assert_eq!(diff.width, 100, "{mode:?}: diff uses full width");
            assert_eq!(files.bottom(), diff.y, "{mode:?}: stacked vertically");
            // 3 files + 2 border rows = 5 rows (< 30% cap of 6 on 22-row content area)
            assert_eq!(files.height, 5, "{mode:?}: sized to content");
            assert!(
                find(&buffer, "Files").is_some_and(|(_, y)| y == files.y),
                "{mode:?}: Files header on top panel"
            );
            let inner = app.diff_inner_area.expect("diff inner drawn");
            assert!(inner.y >= files.bottom(), "{mode:?}");
        }
    }

    #[test]
    fn top_file_list_height_is_capped_when_many_files_exist() {
        let mut app = app_with(FileListPosition::Top);
        app.diff_files = (0..30).map(|i| file(&format!("file_{i:02}.rs"))).collect();
        app.rebuild_annotations();
        draw(&mut app);

        let files = app.file_list_area.expect("file list drawn");
        let diff = app.diff_area.expect("diff drawn");
        // Content area height is 22 (24 - header - footer); 30% cap is 6 rows.
        assert_eq!(files.height, 6);
        assert_eq!(files.bottom(), diff.y);
        assert_eq!(diff.height, 16);
    }

    #[test]
    fn top_layout_places_comment_navigator_beside_file_list() {
        let mut app = app_with(FileListPosition::Top);
        app.session
            .files
            .get_mut(&PathBuf::from("a.rs"))
            .expect("file registered in session")
            .file_comments
            .push(crate::model::Comment::new(
                "check this".into(),
                crate::model::CommentType::from_id("note"),
                None,
            ));
        app.rebuild_annotations();
        draw(&mut app);

        let files = app.file_list_area.expect("file list drawn");
        let nav = app.comment_navigator_area.expect("comment navigator drawn");
        let diff = app.diff_area.expect("diff drawn");
        assert_eq!(files.y, nav.y);
        assert_eq!(files.height, nav.height);
        assert_eq!(files.right(), nav.x);
        assert_eq!(nav.right(), 100);
        assert_eq!(files.bottom(), diff.y);
        assert_eq!(diff.width, 100);
    }

    #[test]
    fn hidden_file_list_gives_the_diff_full_width_on_either_side() {
        for position in [
            FileListPosition::Left,
            FileListPosition::Right,
            FileListPosition::Top,
        ] {
            let mut app = app_with(position);
            draw(&mut app);
            assert!(app.file_list_inner_area.is_some(), "{position:?}");
            app.show_file_list = false;
            draw(&mut app);

            assert_eq!(app.file_list_area, None, "{position:?}");
            assert_eq!(app.file_list_inner_area, None, "{position:?}");
            assert_eq!(
                app.diff_area,
                Some(Rect::new(0, 1, 100, 22)),
                "{position:?}"
            );
        }
    }

    #[test]
    fn mouse_targets_follow_the_file_list_on_the_right() {
        let mut app = app_with(FileListPosition::Right);
        draw(&mut app);
        let files = app.file_list_area.expect("file list drawn");
        let diff = app.diff_area.expect("diff drawn");

        // A press on the right-hand sidebar's border focuses the file list ...
        let mid = files.y + files.height / 2;
        mouse(
            &mut app,
            MouseEventKind::Down(MouseButton::Left),
            files.x,
            mid,
        );
        assert_eq!(app.focused_panel, FocusedPanel::FileList);

        // ... and one on the left-hand diff's border focuses the diff.
        mouse(
            &mut app,
            MouseEventKind::Down(MouseButton::Left),
            diff.x,
            mid,
        );
        assert_eq!(app.focused_panel, FocusedPanel::Diff);

        // Clicking a file row in the right-hand tree selects that row.
        let inner = app.file_list_inner_area.expect("file list inner drawn");
        assert!(inner.x >= files.x);
        mouse(
            &mut app,
            MouseEventKind::Down(MouseButton::Left),
            inner.x + 1,
            inner.y + 1,
        );
        assert_eq!(app.file_list_state.selected(), 1);
    }

    #[test]
    fn mouse_targets_follow_the_file_list_on_top() {
        let mut app = app_with(FileListPosition::Top);
        draw(&mut app);
        let files = app.file_list_area.expect("file list drawn");
        let diff = app.diff_area.expect("diff drawn");

        // Pressing inside the top file list focuses it.
        mouse(
            &mut app,
            MouseEventKind::Down(MouseButton::Left),
            files.x + 1,
            files.y,
        );
        assert_eq!(app.focused_panel, FocusedPanel::FileList);

        // Pressing inside the diff below focuses the diff.
        mouse(
            &mut app,
            MouseEventKind::Down(MouseButton::Left),
            diff.x + 1,
            diff.y,
        );
        assert_eq!(app.focused_panel, FocusedPanel::Diff);

        // Clicking a file row in the top tree selects that row.
        let inner = app.file_list_inner_area.expect("file list inner drawn");
        mouse(
            &mut app,
            MouseEventKind::Down(MouseButton::Left),
            inner.x + 1,
            inner.y + 1,
        );
        assert_eq!(app.file_list_state.selected(), 1);
    }

    // ---- Empty staged/unstaged reviews and rows ----

    fn row_text(buffer: &Buffer, y: u16) -> String {
        (0..buffer.area.width)
            .map(|x| buffer[(x, y)].symbol().to_string())
            .collect()
    }

    /// The row holding `needle`, and the column it starts at.
    fn find(buffer: &Buffer, needle: &str) -> Option<(u16, u16)> {
        (0..buffer.area.height).find_map(|y| {
            let row = row_text(buffer, y);
            row.find(needle)
                .map(|byte| (row[..byte].chars().count() as u16, y))
        })
    }

    fn empty_review(source: DiffSource, mode: DiffViewMode) -> App {
        let mut app = app_with(FileListPosition::Left);
        app.diff_files.clear();
        app.diff_source = source;
        app.diff_view_mode = mode;
        app.rebuild_annotations();
        app
    }

    #[test]
    fn empty_staged_review_shows_a_dimmed_placeholder_in_both_layouts() {
        for mode in [DiffViewMode::Unified, DiffViewMode::SideBySide] {
            for (source, text) in [
                (DiffSource::Staged, "No staged changes"),
                (DiffSource::Unstaged, "No unstaged changes"),
                (
                    DiffSource::StagedAndUnstaged,
                    "No staged or unstaged changes",
                ),
            ] {
                let mut app = empty_review(source.clone(), mode);
                let buffer = draw(&mut app);

                let (x, y) = find(&buffer, text)
                    .unwrap_or_else(|| panic!("{mode:?} {source:?}: {text:?} not drawn"));
                let diff = app.diff_area.expect("diff drawn");
                assert!(
                    diff.x < x && x < diff.right(),
                    "{mode:?}: inside the diff pane"
                );
                assert_eq!(y, diff.y + diff.height / 2, "{mode:?}: on the middle row");
                assert_eq!(
                    buffer[(x, y)].fg,
                    app.theme.fg_dim,
                    "{mode:?}: the placeholder is dimmed"
                );
            }
        }
    }

    #[test]
    fn placeholder_is_not_drawn_when_the_review_has_files_or_another_source() {
        let mut app = app_with(FileListPosition::Left);
        app.diff_source = DiffSource::Staged;
        let buffer = draw(&mut app);
        assert!(find(&buffer, "No staged changes").is_none());

        // An empty working-tree review has no placeholder; only the staged
        // and unstaged rows can open empty.
        let mut app = empty_review(DiffSource::WorkingTree, DiffViewMode::Unified);
        let buffer = draw(&mut app);
        assert!(find(&buffer, "changes").is_none());
    }

    fn worktree_row(id: &str, summary: &str) -> crate::vcs::CommitInfo {
        crate::vcs::CommitInfo {
            id: id.to_string(),
            short_id: id.to_string(),
            branch_name: None,
            summary: summary.to_string(),
            body: None,
            author: String::new(),
            time: chrono::Utc::now(),
        }
    }

    fn pane_rows() -> Vec<crate::vcs::CommitInfo> {
        vec![
            worktree_row(crate::app::UNSTAGED_SELECTION_ID, "Unstaged changes"),
            worktree_row(crate::app::STAGED_SELECTION_ID, "Staged changes"),
            crate::vcs::CommitInfo {
                author: "alice".into(),
                ..worktree_row("abc1234", "add notes")
            },
        ]
    }

    /// Unstaged is empty, staged is not: only the unstaged row is dimmed and
    /// hinted.
    fn assert_only_unstaged_dimmed(app: &App, buffer: &Buffer) {
        let (x, y) = find(buffer, "Unstaged changes").expect("unstaged row drawn");
        assert!(
            row_text(buffer, y).contains(crate::ui::commit_row::EMPTY_ROW_HINT.trim()),
            "the empty row carries the hint"
        );
        assert_eq!(
            buffer[(x, y)].fg,
            app.theme.fg_dim,
            "the empty row is dimmed"
        );

        let (x, y) = find(buffer, "Staged changes").expect("staged row drawn");
        assert!(
            !row_text(buffer, y).contains("no changes"),
            "a row with changes has no hint"
        );
        assert_ne!(buffer[(x, y)].fg, app.theme.fg_dim);
    }

    fn status(staged: bool, unstaged: bool) -> Option<crate::vcs::traits::VcsChangeStatus> {
        Some(crate::vcs::traits::VcsChangeStatus { staged, unstaged })
    }

    #[test]
    fn target_selector_dims_and_hints_an_empty_worktree_row() {
        let mut app = app_with(FileListPosition::Left);
        app.commit_list = pane_rows();
        app.commit_list_cursor = 2;
        app.input_mode = InputMode::CommitSelect;
        app.worktree_status = status(true, false);

        let buffer = draw(&mut app);

        assert_only_unstaged_dimmed(&app, &buffer);
    }

    #[test]
    fn inline_commit_pane_dims_and_hints_an_empty_worktree_row() {
        let mut app = app_with(FileListPosition::Left);
        app.diff_source = DiffSource::StagedUnstagedAndCommits(vec!["abc1234".into()]);
        app.review_commits = pane_rows();
        app.commit_list = pane_rows();
        app.commit_list_cursor = 2;
        app.show_commit_selector = true;
        app.worktree_status = status(true, false);

        let buffer = draw(&mut app);

        assert!(app.has_inline_commit_selector());
        assert_only_unstaged_dimmed(&app, &buffer);
    }

    #[test]
    fn worktree_rows_are_not_dimmed_without_a_status_read() {
        let mut app = app_with(FileListPosition::Left);
        app.commit_list = pane_rows();
        app.input_mode = InputMode::CommitSelect;
        app.worktree_status = None;

        let buffer = draw(&mut app);

        assert!(find(&buffer, "no changes").is_none());
    }

    #[test]
    fn top_comment_navigator_focus_and_resize_respect_min_width() {
        let mut app = app_with(FileListPosition::Top);
        app.session.review_comments.push(crate::model::Comment::new(
            "top comment".to_string(),
            crate::model::CommentType::None,
            None,
        ));
        app.rebuild_annotations();
        assert!(app.has_comment_navigator_items());

        let draw_at = |app: &mut App, width: u16| {
            let mut terminal = Terminal::new(TestBackend::new(width, 24)).unwrap();
            terminal
                .draw(|frame| crate::ui::render(frame, app))
                .unwrap();
        };

        // At 60 columns (>= 40), the navigator is shown and focusable via `<leader>l`.
        draw_at(&mut app, 60);
        assert!(app.comment_navigator_area.is_some());
        assert!(app.can_focus_comment_navigator());
        app.focused_panel = FocusedPanel::FileList;
        app.focus_pane_right();
        assert_eq!(app.focused_panel, FocusedPanel::Comments);

        // Resizing below 40 columns hides the navigator and moves focus to the visible file list.
        draw_at(&mut app, 36);
        assert!(app.comment_navigator_area.is_none());
        assert_eq!(app.focused_panel, FocusedPanel::FileList);
        assert!(!app.can_focus_comment_navigator());

        // `<leader>l` and Tab / BackTab must not focus the hidden Comments pane below 40 columns.
        app.focus_pane_right();
        assert_ne!(app.focused_panel, FocusedPanel::Comments);

        app.focused_panel = FocusedPanel::Diff;
        crate::handler::handle_key(
            &mut app,
            crossterm::event::KeyEvent::from(crossterm::event::KeyCode::Tab),
        );
        assert_eq!(app.focused_panel, FocusedPanel::FileList);

        crate::handler::handle_key(
            &mut app,
            crossterm::event::KeyEvent::from(crossterm::event::KeyCode::BackTab),
        );
        assert_eq!(app.focused_panel, FocusedPanel::Diff);
    }

    #[test]
    fn side_comment_navigator_focus_and_resize_respect_min_height() {
        for position in [FileListPosition::Left, FileListPosition::Right] {
            let mut app = app_with(position);
            app.session.review_comments.push(crate::model::Comment::new(
                "sidebar comment".to_string(),
                crate::model::CommentType::None,
                None,
            ));
            app.rebuild_annotations();
            app.focused_panel = FocusedPanel::Comments;
            draw(&mut app);
            assert!(app.comment_navigator_area.is_some());
            assert_eq!(app.focused_panel, FocusedPanel::Comments);

            let mut terminal = Terminal::new(TestBackend::new(100, 9)).unwrap();
            terminal
                .draw(|frame| crate::ui::render(frame, &mut app))
                .unwrap();
            assert!(app.comment_navigator_area.is_none());
            assert_eq!(app.focused_panel, FocusedPanel::FileList);
            assert!(!app.can_focus_comment_navigator());
        }
    }
}
