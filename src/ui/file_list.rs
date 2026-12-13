use ratatui::{
    Frame,
    layout::{Position, Rect},
    style::Style,
    text::{Line, Span},
    widgets::{Block, Borders, List, ListItem},
};
use unicode_width::UnicodeWidthStr;

use crate::app::{App, FileTreeItem, FocusedPanel};
use crate::ui::diff_view::scroll_spans_by_width;
use crate::ui::styles;

const EXPANDED_GLYPH: &str = "\u{25bc}"; // ▼
const COLLAPSED_GLYPH: &str = "\u{25b6}"; // ▶
const REVIEWED_BOX: &str = "\u{25a3}"; // ▣
const UNREVIEWED_BOX: &str = "\u{25a2}"; // ▢

pub(super) fn render_file_list(
    frame: &mut Frame,
    app: &mut App,
    area: Rect,
    visible_items: &[FileTreeItem],
    lines: Vec<Line<'static>>,
) {
    let focused = app.focused_panel == FocusedPanel::FileList;

    let mut block = Block::default()
        .title(file_list_title(app))
        .borders(Borders::ALL)
        .style(styles::panel_style(&app.theme))
        .border_style(styles::border_style(&app.theme, focused));

    // Bottom border doubles as the filter status / prompt line. Using a
    // block title instead of reserving an inner row keeps the list geometry
    // (and therefore viewport_height and every scroll calculation) untouched.
    if let Some(bottom) = filter_footer(app) {
        block = block.title_bottom(bottom);
    }

    let inner = block.inner(area);
    app.file_list_inner_area = Some(inner);

    // When diff panel is focused, sync file list selection to current view
    // But preserve the current offset to not interfere with manual scrolling
    if app.focused_panel == FocusedPanel::Diff {
        let current_file_idx = app.diff_state.current_file_idx;
        let overview_shown = app.is_guide_overview_shown();
        for (tree_idx, item) in visible_items.iter().enumerate() {
            let is_current = match item {
                FileTreeItem::GuideOverview => overview_shown,
                FileTreeItem::File { file_idx, .. } => {
                    !overview_shown && *file_idx == current_file_idx
                }
                _ => false,
            };
            if is_current {
                if app.file_list_state.selected() != tree_idx {
                    // Save current offset before changing selection
                    let current_offset = app.file_list_state.list_state.offset();
                    app.file_list_state.select(tree_idx);
                    // Restore offset to prevent auto-scrolling
                    *app.file_list_state.list_state.offset_mut() = current_offset;
                }
                break;
            }
        }
    }

    app.file_list_state.viewport_width = inner.width as usize;
    app.file_list_state.viewport_height = inner.height as usize;
    let max_content_width = lines.iter().map(Line::width).max().unwrap_or(0);
    app.file_list_state.max_content_width = max_content_width;

    let max_scroll_x = max_content_width.saturating_sub(inner.width as usize);
    if app.file_list_state.scroll_x > max_scroll_x {
        app.file_list_state.scroll_x = max_scroll_x;
    }
    let scroll_x = app.file_list_state.scroll_x;

    let items: Vec<ListItem> = lines
        .into_iter()
        .map(|line| ListItem::new(scroll_spans_by_width(line, scroll_x)))
        .collect();

    // Full-row bg highlight on the selected row (no leading cursor glyph or
    // underline modifier) — mirrors how the diff view highlights its cursor
    // line.
    let list = List::new(items)
        .style(styles::panel_style(&app.theme))
        .highlight_style(styles::selected_style(&app.theme))
        .block(block);

    frame.render_stateful_widget(list, area, &mut app.file_list_state.list_state);

    // Park the terminal cursor at the end of the prompt buffer so typing has
    // a visible insertion point.
    if let Some(draft) = app.file_tree_draft() {
        let prefix = PROMPT_PAD + 2 + draft.buffer.width() as u16;
        frame.set_cursor_position(Position {
            x: (area.x + prefix).min(area.x + area.width.saturating_sub(1)),
            y: area.y + area.height.saturating_sub(1),
        });
    }
}

/// The visible tree rows as drawn, before horizontal scrolling. The layout
/// builds them once per frame: it sizes the panel to them, then renders them.
pub(super) fn file_tree_lines(app: &App, visible_items: &[FileTreeItem]) -> Vec<Line<'static>> {
    visible_items
        .iter()
        .map(|item| {
            match item {
                FileTreeItem::Directory {
                    label,
                    depth,
                    expanded,
                    ..
                } => {
                    let indent = "  ".repeat(*depth);
                    let icon = if *expanded {
                        EXPANDED_GLYPH
                    } else {
                        COLLAPSED_GLYPH
                    };
                    Line::from(vec![
                        Span::raw(indent),
                        Span::styled(format!("{icon} "), styles::dir_icon_style(&app.theme)),
                        Span::raw(format!("{label}/")),
                    ])
                }
                FileTreeItem::GuideOverview => {
                    let sections = app.guide_visible_groups().len();
                    Line::from(vec![
                        Span::styled("\u{25c6} ", styles::dir_icon_style(&app.theme)),
                        Span::styled(
                            "Overview",
                            Style::default()
                                .fg(app.theme.fg_primary)
                                .add_modifier(ratatui::style::Modifier::BOLD),
                        ),
                        Span::styled(
                            format!("  {sections} sections"),
                            styles::dim_style(&app.theme),
                        ),
                    ])
                }
                FileTreeItem::KindHeading { group, kind } => {
                    let count = app.guide_kind_files(*group, *kind).len();
                    let icon = kind
                        .mark(true)
                        .filter(|_| app.nerd_font_icons)
                        .map(|i| format!("{i} "))
                        .unwrap_or_default();
                    Line::from(vec![
                        Span::raw("  "),
                        Span::styled(
                            format!("{icon}{}", kind.label()),
                            styles::dim_style(&app.theme),
                        ),
                        Span::styled(format!(" {count}"), styles::dim_style(&app.theme)),
                    ])
                }
                FileTreeItem::Section { group } => {
                    let (reviewed, total) = app.guide_group_progress(*group);
                    let number = app
                        .guide_group_number(*group)
                        .map(|n| format!("{n}. "))
                        .unwrap_or_default();
                    let done = total > 0 && reviewed == total;
                    let progress_style = if done {
                        styles::reviewed_style(&app.theme)
                    } else {
                        styles::dim_style(&app.theme)
                    };
                    Line::from(vec![
                        Span::styled(number, styles::dir_icon_style(&app.theme)),
                        Span::styled(
                            app.guide_group_title(*group),
                            Style::default()
                                .fg(app.theme.fg_primary)
                                .add_modifier(ratatui::style::Modifier::BOLD),
                        ),
                        Span::styled(format!("  {reviewed}/{total}"), progress_style),
                    ])
                }
                FileTreeItem::File { file_idx, depth } => {
                    let file = &app.diff_files[*file_idx];
                    let path = file.display_path();
                    let is_reviewed = app.session.is_file_reviewed(path);
                    let checkbox = if is_reviewed {
                        REVIEWED_BOX
                    } else {
                        UNREVIEWED_BOX
                    };
                    let checkbox_style = if is_reviewed {
                        styles::reviewed_style(&app.theme)
                    } else {
                        styles::pending_style(&app.theme)
                    };
                    if app.active_guide().is_some() && !file.is_commit_message {
                        let mut spans = vec![
                            Span::raw("  ".repeat(*depth)),
                            Span::styled(format!("{checkbox} "), checkbox_style),
                        ];
                        if !app.is_pristine_mode {
                            let status = file.status.as_char();
                            spans.push(Span::styled(
                                format!("{status} "),
                                styles::file_status_style(&app.theme, status),
                            ));
                        }
                        let filename = path.file_name().and_then(|n| n.to_str()).unwrap_or("?");
                        let parent = path
                            .parent()
                            .map(|p| p.to_string_lossy().into_owned())
                            .filter(|p| !p.is_empty());
                        spans.push(Span::raw(filename.to_string()));
                        if let Some(parent) = parent {
                            spans.push(Span::styled(
                                format!("  {parent}/"),
                                styles::dim_style(&app.theme),
                            ));
                        }
                        Line::from(spans)
                    } else if file.is_commit_message {
                        Line::from(vec![
                            Span::styled(format!("{checkbox} "), checkbox_style),
                            Span::raw(format!("  {}", path.display())),
                        ])
                    } else {
                        let filename = path.file_name().and_then(|n| n.to_str()).unwrap_or("?");
                        let indent = "  ".repeat(*depth);
                        let mut spans = vec![
                            Span::raw(indent),
                            Span::styled(format!("{checkbox} "), checkbox_style),
                        ];
                        // Pristine mode reviews unchanged code; the M/A/D
                        // badge would lie. Suppress it and leave the row as
                        // checkbox + filename.
                        if !app.is_pristine_mode {
                            let status = file.status.as_char();
                            spans.push(Span::styled(
                                format!("{status} "),
                                styles::file_status_style(&app.theme, status),
                            ));
                        }
                        // Generated files read as dimmed so the tree shows
                        // what is skippable at a glance. Deliberately not a
                        // glyph: `▶` already means "collapsed directory" in
                        // this panel, and the ▣/▢ checkbox stays about
                        // reviewed state alone.
                        if app.is_generated_file(path) {
                            spans.push(Span::styled(
                                filename.to_string(),
                                styles::dim_style(&app.theme),
                            ));
                        } else {
                            spans.push(Span::raw(filename.to_string()));
                        }
                        Line::from(spans)
                    }
                }
            }
        })
        .collect()
}

/// Columns the file list needs to show its widest row (plus a column of
/// breathing room), its title and its filter line unclipped, borders
/// included. The layout caps this, so an open prompt asks for all it allows.
pub(super) fn file_list_desired_width(app: &App, lines: &[Line]) -> u16 {
    // The prompt is typed into the bottom border; give it all the room the
    // layout allows rather than resizing the panel on every keystroke.
    if app.file_tree_draft().is_some() {
        return u16::MAX;
    }
    let rows = lines.iter().map(|line| line.width() + 1).max().unwrap_or(0);
    let title = file_list_title(app).width();
    let footer = filter_footer(app).map_or(0, |line| line.width());
    u16::try_from(rows.max(title).max(footer) + 2).unwrap_or(u16::MAX)
}

fn file_list_title(app: &App) -> String {
    let (reviewed, total) = app.review_progress();
    let mut title = format!(" Files \u{00b7} {reviewed}/{total} ");
    // A filter changes what the counts above mean, so say how much is hidden.
    if app.file_filter_active() {
        title.push_str(&format!(
            "\u{00b7} {} of {} ",
            app.file_count(),
            app.unfiltered_file_count()
        ));
    }
    let generated = app.generated_file_count();
    if generated > 0 {
        title.push_str(&format!("\u{00b7} {generated} generated "));
    }
    title
}

/// Leading `│` border plus one space before the prompt sigil.
const PROMPT_PAD: u16 = 2;

/// Bottom-border content for the file tree: the active prompt while one is
/// open, otherwise a summary of the applied filters and search.
fn filter_footer(app: &App) -> Option<Line<'static>> {
    let theme = &app.theme;

    if let Some(draft) = app.file_tree_draft() {
        return Some(Line::from(vec![
            Span::styled(
                format!(" {} ", draft.prompt.sigil()),
                styles::mode_style(theme),
            ),
            Span::styled(
                format!("{} ", draft.buffer),
                Style::default().fg(theme.fg_primary),
            ),
        ]));
    }

    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut push = |label: char, value: String| {
        if !spans.is_empty() {
            spans.push(Span::styled(
                " \u{00b7} ",
                Style::default().fg(theme.fg_dim),
            ));
        }
        spans.push(Span::styled(
            format!("{label}:"),
            Style::default().fg(theme.fg_dim),
        ));
        spans.push(Span::styled(value, Style::default().fg(theme.fg_secondary)));
    };

    // Only the filters earn a slot here: they change what the panes contain
    // and there is no other persistent cue for them. The `/` query is left
    // out on purpose — the panel is narrow (a third pattern truncates to
    // noise), and every `n`/`N` step reports the query and match position in
    // the status bar anyway.
    if let Some(include) = app.file_filter.include.as_ref() {
        push('i', include.source.clone());
    }
    if let Some(exclude) = app.file_filter.exclude.as_ref() {
        push('e', exclude.source.clone());
    }
    // Hiding reviewed files has no pattern to show, and the title fraction
    // deliberately keeps counting them, so this line is the only persistent
    // cue that rows are missing.
    if !app.show_reviewed() {
        if !spans.is_empty() {
            spans.push(Span::styled(
                " \u{00b7} ",
                Style::default().fg(theme.fg_dim),
            ));
        }
        spans.push(Span::styled(
            "reviewed hidden",
            Style::default().fg(theme.fg_secondary),
        ));
    }

    if spans.is_empty() {
        return None;
    }
    spans.insert(0, Span::raw(" "));
    spans.push(Span::raw(" "));
    Some(Line::from(spans))
}

#[cfg(test)]
mod tests {
    //! Render checks for the filter status/prompt line in the file tree's
    //! bottom border, driven through the real `ui::render`.
    use crate::app::{App, DiffSource, FileTreePrompt, FocusedPanel, InputMode};
    use crate::model::{DiffFile, DiffLine, FileStatus, ReviewSession, SessionDiffSource};
    use crate::vcs::traits::{VcsBackend, VcsInfo, VcsType};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::buffer::Buffer;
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
            is_commit_message: false,
            content_hash: 0,
        }
    }

    fn app_with(paths: &[&str]) -> App {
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
            paths.iter().map(|p| file(p)).collect(),
            session,
            DiffSource::WorkingTree,
            InputMode::Normal,
            Vec::new(),
            None,
            None,
        )
        .expect("build app");
        app.show_file_list = true;
        app.focused_panel = FocusedPanel::FileList;
        app
    }

    fn draw(app: &mut App) -> Buffer {
        draw_sized(app, 120, 24)
    }

    fn draw_sized(app: &mut App, width: u16, height: u16) -> Buffer {
        let backend = TestBackend::new(width, height);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| crate::ui::render(frame, app))
            .expect("draw frame");
        terminal.backend().buffer().clone()
    }

    /// The file list alone, filling the frame.
    fn render_alone(frame: &mut ratatui::Frame, app: &mut App) {
        let items = app.build_visible_items();
        let lines = super::file_tree_lines(app, &items);
        super::render_file_list(frame, app, frame.area(), &items, lines);
    }

    fn buffer_text(buffer: &Buffer) -> String {
        (0..buffer.area.height)
            .map(|y| {
                (0..buffer.area.width)
                    .map(|x| buffer[(x, y)].symbol().to_string())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn compact_folders_scroll_preserves_partial_wide_and_combining_graphemes() {
        use ratatui::text::Line;
        let line = Line::from("界e\u{301}/next");
        assert_eq!(
            super::scroll_spans_by_width(line.clone(), 1).to_string(),
            " e\u{301}/next"
        );
        assert_eq!(super::scroll_spans_by_width(line, 3).to_string(), "/next");
    }

    #[test]
    fn compact_folders_render_joined_labels_and_shallow_filenames() {
        let mut app = app_with(&["app/src/main/kotlin/Editor.kt"]);
        app.compact_folders = true;
        let mut terminal = Terminal::new(TestBackend::new(60, 8)).unwrap();
        terminal
            .draw(|frame| render_alone(frame, &mut app))
            .unwrap();
        let text = buffer_text(terminal.backend().buffer());
        assert!(text.contains("▼ app/src/main/kotlin/"), "{text}");
        assert!(text.contains("│  ▢ M Editor.kt"), "{text}");
        app.collapse_all_dirs();
        terminal
            .draw(|frame| render_alone(frame, &mut app))
            .unwrap();
        let text = buffer_text(terminal.backend().buffer());
        assert!(text.contains("▶ app/src/main/kotlin/"), "{text}");
        assert!(!text.contains("Editor.kt"), "{text}");
    }

    #[test]
    fn non_compact_horizontal_scroll_moves_every_row() {
        let mut app = app_with(&["a/b/c/long_filename.rs"]);
        app.compact_folders = false;
        let mut terminal = Terminal::new(TestBackend::new(18, 8)).unwrap();
        terminal
            .draw(|frame| render_alone(frame, &mut app))
            .unwrap();
        app.file_list_state.scroll_x = 4;
        terminal
            .draw(|frame| render_alone(frame, &mut app))
            .unwrap();
        let text = buffer_text(terminal.backend().buffer());
        assert!(text.contains("▼ c/"), "{text}");
        assert!(text.contains("▢ M long"), "{text}");
    }

    #[test]
    fn pristine_mode_width_excludes_the_status_badge() {
        let mut app = app_with(&["file.rs"]);
        app.is_pristine_mode = true;
        let mut terminal = Terminal::new(TestBackend::new(30, 8)).unwrap();
        terminal
            .draw(|frame| render_alone(frame, &mut app))
            .unwrap();
        assert_eq!(app.file_list_state.max_content_width, 9);
    }

    #[test]
    fn compact_folders_measure_and_scroll_unicode_labels() {
        use unicode_width::UnicodeWidthStr;
        let mut app = app_with(&["模块/éditeur/long_directory/file.kt"]);
        app.compact_folders = true;
        let mut terminal = Terminal::new(TestBackend::new(18, 8)).unwrap();
        terminal
            .draw(|frame| render_alone(frame, &mut app))
            .unwrap();
        assert_eq!(
            app.file_list_state.max_content_width,
            "模块/éditeur/long_directory".width() + 3
        );
        app.file_list_state.scroll_x = usize::MAX;
        terminal
            .draw(|frame| render_alone(frame, &mut app))
            .unwrap();
        assert_eq!(
            app.file_list_state.scroll_x,
            app.file_list_state.max_content_width - 16
        );
        let text = buffer_text(terminal.backend().buffer());
        assert!(text.contains("long_directory/"), "{text}");
    }

    #[test]
    fn should_render_the_prompt_sigil_and_buffer_while_a_prompt_is_open() {
        let mut app = app_with(&["src/main.rs", "README.md"]);
        app.begin_file_tree_prompt(FileTreePrompt::Include);
        for ch in r"\.rs$".chars() {
            app.file_tree_prompt_insert_char(ch);
        }

        let text = buffer_text(&draw(&mut app));

        assert!(
            text.contains(r"i \.rs$"),
            "expected the include prompt in the tree border, got:\n{text}"
        );
    }

    #[test]
    fn should_render_applied_filters_in_the_border_after_the_prompt_closes() {
        let mut app = app_with(&["src/main.rs", "tests/smoke.rs", "README.md"]);
        app.begin_file_tree_prompt(FileTreePrompt::Include);
        for ch in r"\.rs$".chars() {
            app.file_tree_prompt_insert_char(ch);
        }
        app.commit_file_tree_prompt();
        app.begin_file_tree_prompt(FileTreePrompt::Exclude);
        for ch in "^tests/".chars() {
            app.file_tree_prompt_insert_char(ch);
        }
        app.commit_file_tree_prompt();

        let text = buffer_text(&draw(&mut app));

        assert!(
            text.contains(r"i:\.rs$") && text.contains("e:^tests/"),
            "expected both applied patterns in the tree border, got:\n{text}"
        );
        // Title reports the filtered count against the unfiltered total.
        assert!(
            text.contains("1 of 3"),
            "expected a filtered/total count in the tree title, got:\n{text}"
        );
    }

    #[test]
    fn should_leave_the_border_clean_when_no_filter_is_set() {
        let mut app = app_with(&["src/main.rs"]);

        let text = buffer_text(&draw(&mut app));

        assert!(
            !text.contains("i:") && !text.contains("e:"),
            "unfiltered tree should not advertise filters, got:\n{text}"
        );
    }

    #[test]
    fn should_announce_hidden_reviewed_files_in_the_border() {
        let mut app = app_with(&["src/main.rs", "README.md"]);
        app.set_show_reviewed(false);

        let text = buffer_text(&draw(&mut app));

        assert!(
            text.contains("reviewed hidden"),
            "expected the reviewed-hidden cue in the tree border, got:\n{text}"
        );
    }

    #[test]
    fn should_keep_the_progress_fraction_in_the_title_while_hiding_reviewed_files() {
        let mut app = app_with(&["src/main.rs", "README.md"]);
        let reviewed = app
            .diff_files
            .iter()
            .position(|file| file.display_path().display().to_string() == "README.md")
            .expect("README.md in the diff");
        app.toggle_reviewed_for_file_idx(reviewed, false);

        app.set_show_reviewed(false);

        let text = buffer_text(&draw(&mut app));
        // Counting the hidden row as not-shown would render `0/1` here.
        assert!(
            text.contains("1/2"),
            "expected progress over the whole population, got:\n{text}"
        );
    }

    #[test]
    fn should_not_advertise_hiding_when_reviewed_files_are_shown() {
        let mut app = app_with(&["src/main.rs"]);

        let text = buffer_text(&draw(&mut app));

        assert!(
            !text.contains("reviewed hidden"),
            "default state should not advertise hiding, got:\n{text}"
        );
    }

    #[test]
    fn should_size_the_file_list_to_its_widest_row_on_a_wide_terminal() {
        let mut app = app_with(&["src/main.rs", "README.md"]);

        let text = buffer_text(&draw_sized(&mut app, 200, 24));

        let list = app.file_list_area.expect("file list rendered");
        // Widest rows are `  ▢ M main.rs` and `▢ M README.md` (13 columns),
        // plus one column of breathing room and both borders.
        assert_eq!(list.width, 13 + 1 + 2, "{text}");
        let diff = app.diff_area.expect("diff rendered");
        assert_eq!(diff.x, list.x + list.width);
        assert_eq!(list.width + diff.width, 200);
        assert!(text.contains("Files · 0/2"), "{text}");
    }

    #[test]
    fn should_not_reserve_badge_columns_in_pristine_mode() {
        let mut app = app_with(&["a_long_file_name.rs"]);
        app.is_pristine_mode = true;

        let text = buffer_text(&draw_sized(&mut app, 200, 24));

        // `▢ a_long_file_name.rs` (21 columns, no M/A/D badge), plus one
        // column of breathing room and both borders.
        let list = app.file_list_area.expect("file list rendered");
        assert_eq!(list.width, 21 + 1 + 2, "{text}");
    }

    #[test]
    fn should_widen_the_file_list_to_fit_its_title() {
        let mut app = app_with(&["a.rs", "b.lock"]);
        app.generated_files.insert(PathBuf::from("b.lock"));

        let text = buffer_text(&draw_sized(&mut app, 200, 24));

        // The generated count makes the title the widest thing in the panel;
        // it ends one space before the corner.
        assert!(text.contains(" generated ┐"), "{text}");
    }

    #[test]
    fn should_cap_the_file_list_at_a_fifth_of_the_width() {
        let mut app =
            app_with(&["src/a_file_name_far_too_long_to_fit_in_a_fifth_of_the_screen.rs"]);

        draw_sized(&mut app, 120, 24);

        assert_eq!(app.file_list_area.expect("file list rendered").width, 24);
    }

    #[test]
    fn should_give_an_open_tree_prompt_the_whole_cap() {
        let mut app = app_with(&["src/main.rs"]);
        app.begin_file_tree_prompt(FileTreePrompt::Include);

        draw_sized(&mut app, 120, 24);

        assert_eq!(app.file_list_area.expect("file list rendered").width, 24);
    }

    #[test]
    fn should_widen_the_file_list_to_show_an_applied_filter() {
        let mut app = app_with(&["src/main.rs", "src/lib.rs"]);
        let pattern = r"^src/(main|lib|util)\.rs$";
        app.begin_file_tree_prompt(FileTreePrompt::Include);
        for ch in pattern.chars() {
            app.file_tree_prompt_insert_char(ch);
        }
        app.commit_file_tree_prompt();

        let text = buffer_text(&draw_sized(&mut app, 200, 24));

        assert!(text.contains(&format!("i:{pattern}")), "{text}");
        assert!(app.file_list_area.expect("file list rendered").width < 40);
    }
}
