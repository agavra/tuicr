use super::super::*;

pub(super) fn assert_navigation_matches_linear_scan(app: &mut App) {
    let overview = app.review_comments_render_height();
    let mut total = overview;
    let mut file_ends = Vec::new();
    for (i, file) in app.diff_files.iter().enumerate() {
        assert_eq!(
            app.calculate_file_scroll_offset(i),
            total,
            "start of file {i}"
        );
        total += app.effective_file_height(i, file);
        file_ends.push(total);
    }
    assert_eq!(app.total_lines(), total);
    assert_eq!(
        app.calculate_file_scroll_offset(app.diff_files.len()),
        total
    );

    let headers: Vec<_> = app
        .line_annotations
        .iter()
        .enumerate()
        .filter_map(|(row, line)| matches!(line, AnnotatedLine::HunkHeader { .. }).then_some(row))
        .collect();
    assert_eq!(app.hunk_positions(), headers);

    let original = (app.diff_state.cursor_line, app.diff_state.scroll_offset);
    let original_file = app.diff_state.current_file_idx;
    for row in 0..=total {
        let expected_file = if file_ends.is_empty() {
            None
        } else if row < overview {
            Some(0)
        } else {
            file_ends
                .iter()
                .position(|&end| row < end)
                .or(Some(file_ends.len() - 1))
        };
        assert_eq!(
            app.find_file_at_line(row),
            expected_file,
            "file at row {row}"
        );

        if let Some(&next) = headers.iter().find(|&&hunk| hunk > row) {
            app.diff_state.cursor_line = row;
            app.next_hunk();
            assert_eq!(app.diff_state.cursor_line, next, "next hunk from {row}");
        } else if !app.is_single_file_view {
            app.diff_state.cursor_line = row;
            app.next_hunk();
            assert_eq!(app.diff_state.cursor_line, row, "next hunk at or after EOF");
        }

        let prev = headers.iter().rev().find(|&&hunk| hunk < row).copied();
        if prev.is_some() || !app.is_single_file_view {
            app.diff_state.cursor_line = row;
            app.prev_hunk();
            assert_eq!(
                app.diff_state.cursor_line,
                prev.unwrap_or(0),
                "previous hunk from {row}"
            );
        }
    }
    (app.diff_state.cursor_line, app.diff_state.scroll_offset) = original;
    app.diff_state.current_file_idx = original_file;
}

#[test]
fn navigation_indexes_follow_layout_changes() {
    use super::render_perf_tests::{app_with, file};

    let mut app = app_with(vec![file("a.rs", 4), file("b.rs", 6), file("c.rs", 8)]);
    App::register_diff_files(&mut app.session, &app.diff_files, false);
    assert_navigation_matches_linear_scan(&mut app);

    app.advance_on_reviewed = false;
    app.jump_to_file(0);
    assert!(app.toggle_file_collapse());
    assert_navigation_matches_linear_scan(&mut app);
    app.toggle_reviewed_for_file_idx(0, true);
    app.toggle_reviewed_for_file_idx(2, false);
    app.set_show_reviewed(false);
    assert!(!app.file_idx_passes_filter(0));
    assert!(!app.file_idx_passes_filter(2));
    assert_navigation_matches_linear_scan(&mut app);

    let path = app.diff_files[1].display_path().clone();
    app.session.get_file_mut(&path).unwrap().add_line_comment(
        2,
        Comment::new(
            "A long inline comment. ".repeat(10),
            CommentType::default(),
            Some(LineSide::New),
        ),
    );
    app.rebuild_annotations();
    app.sync_viewport_width(24);
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    for ch in ":set wrap".chars() {
        crate::handler::handle_key(
            &mut app,
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
        );
    }
    crate::handler::handle_key(&mut app, KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(app.diff_state.wrap_lines);
    assert_navigation_matches_linear_scan(&mut app);
    app.toggle_diff_view_mode();
    assert_navigation_matches_linear_scan(&mut app);

    app.jump_to_file(1);
    app.toggle_single_file_view();
    assert_navigation_matches_linear_scan(&mut app);
    app.set_show_reviewed(true);
    app.jump_to_file(2);
    assert_navigation_matches_linear_scan(&mut app);
    app.toggle_single_file_view();
    assert_navigation_matches_linear_scan(&mut app);
}

#[test]
fn navigation_follows_current_file_after_expanding_its_directory() {
    use super::render_perf_tests::{app_with, file};

    let mut app = app_with(vec![file("src/a.rs", 4), file("src/b.rs", 5)]);
    app.jump_to_file(1);
    app.toggle_directory("src");
    app.update_current_file_from_cursor();
    assert!(matches!(
        app.get_selected_tree_item(),
        Some(FileTreeItem::Directory { .. })
    ));

    app.toggle_directory("src");
    app.update_current_file_from_cursor();

    assert!(
        matches!(
            app.get_selected_tree_item(),
            Some(FileTreeItem::File { file_idx: 1, .. })
        ),
        "the tree should select the current file once its directory expands"
    );
}
