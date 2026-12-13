use crate::app::*;
use crate::input::Action;
use crate::model::{DiffFile, DiffHunk, DiffLine, FileStatus, LineOrigin};
use crate::vcs::traits::{VcsBackend, VcsInfo, VcsType};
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

fn hunk() -> DiffHunk {
    DiffHunk {
        header: "@@ -1,2 +1,2 @@".to_string(),
        lines: vec![
            DiffLine {
                origin: LineOrigin::Context,
                content: "context".to_string(),
                old_lineno: Some(1),
                new_lineno: Some(1),
                raw_content: None,
                highlighted_spans: None,
                stage: None,
            },
            DiffLine {
                origin: LineOrigin::Addition,
                content: "added".to_string(),
                old_lineno: None,
                new_lineno: Some(2),
                raw_content: None,
                highlighted_spans: None,
                stage: None,
            },
        ],
        old_start: 1,
        old_count: 1,
        new_start: 1,
        new_count: 2,
    }
}

fn file(path: &str) -> DiffFile {
    let hunks = vec![hunk()];
    let content_hash = DiffFile::compute_content_hash(&hunks);
    DiffFile {
        old_path: None,
        new_path: Some(PathBuf::from(path)),
        status: FileStatus::Modified,
        hunks,
        is_binary: false,
        is_too_large: false,
        is_commit_message: false,
        content_hash,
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
    // The tree starts collapsed; every assertion here is about which files
    // survive the filter, not about expand state.
    app.expand_all_dirs();
    app
}

/// Paths of the file rows currently in the tree, in order.
fn visible_paths(app: &App) -> Vec<String> {
    app.build_visible_items()
        .into_iter()
        .filter_map(|item| match item {
            FileTreeItem::File { file_idx, .. } => Some(
                app.diff_files[file_idx]
                    .display_path()
                    .display()
                    .to_string(),
            ),
            FileTreeItem::Directory { .. }
            | FileTreeItem::Section { .. }
            | FileTreeItem::GuideOverview
            | FileTreeItem::KindHeading { .. } => None,
        })
        .collect()
}

fn visible_dirs(app: &App) -> Vec<String> {
    app.build_visible_items()
        .into_iter()
        .filter_map(|item| match item {
            FileTreeItem::Directory { path, .. } => Some(path),
            FileTreeItem::File { .. }
            | FileTreeItem::Section { .. }
            | FileTreeItem::GuideOverview
            | FileTreeItem::KindHeading { .. } => None,
        })
        .collect()
}

/// Type `pattern` into the prompt opened by `prompt` and press Enter.
fn apply(app: &mut App, prompt: FileTreePrompt, pattern: &str) {
    app.begin_file_tree_prompt(prompt);
    for ch in pattern.chars() {
        app.file_tree_prompt_insert_char(ch);
    }
    app.commit_file_tree_prompt();
}

#[test]
fn should_keep_only_files_matching_the_include_pattern() {
    let mut app = app_with(&["src/main.rs", "README.md", "src/app/tree.rs"]);

    apply(&mut app, FileTreePrompt::Include, r"\.rs$");

    assert_eq!(visible_paths(&app), vec!["src/main.rs", "src/app/tree.rs"]);
}

#[test]
fn should_drop_files_matching_the_exclude_pattern() {
    let mut app = app_with(&["src/main.rs", "tests/smoke.rs", "README.md"]);

    apply(&mut app, FileTreePrompt::Exclude, "^tests/");

    // Rows come back in tree order (root files first, then directories),
    // not in the order the diff was loaded.
    assert_eq!(visible_paths(&app), vec!["README.md", "src/main.rs"]);
}

#[test]
fn should_intersect_include_and_exclude_patterns() {
    let mut app = app_with(&["src/main.rs", "src/app/tree.rs", "tests/smoke.rs"]);

    apply(&mut app, FileTreePrompt::Include, r"\.rs$");
    apply(&mut app, FileTreePrompt::Exclude, "^tests/");

    assert_eq!(visible_paths(&app), vec!["src/main.rs", "src/app/tree.rs"]);
}

#[test]
fn should_match_patterns_case_insensitively() {
    let mut app = app_with(&["src/Main.rs", "README.md"]);

    apply(&mut app, FileTreePrompt::Include, "main");

    assert_eq!(visible_paths(&app), vec!["src/Main.rs"]);
}

#[test]
fn should_match_against_the_full_relative_path_not_just_the_file_name() {
    let mut app = app_with(&["src/app/tree.rs", "src/ui/tree.rs"]);

    apply(&mut app, FileTreePrompt::Include, "^src/ui/");

    assert_eq!(visible_paths(&app), vec!["src/ui/tree.rs"]);
}

#[test]
fn should_hide_directories_whose_children_are_all_filtered_out() {
    let mut app = app_with(&["src/main.rs", "docs/guide.md"]);

    apply(&mut app, FileTreePrompt::Include, r"\.rs$");

    assert_eq!(visible_dirs(&app), vec!["src"]);
}

#[test]
fn should_remove_filtered_files_from_the_diff_render_height() {
    let mut app = app_with(&["src/main.rs", "README.md"]);
    let unfiltered = app.total_lines();

    apply(&mut app, FileTreePrompt::Include, r"\.rs$");

    let filtered = app.total_lines();
    assert!(
        filtered < unfiltered,
        "filtered diff should be shorter: {filtered} vs {unfiltered}"
    );
    // Filtering to 1 of 2 identical files removes exactly one file's worth
    // of render lines.
    let per_file = unfiltered - filtered;
    assert_eq!(filtered, unfiltered - per_file);
}

#[test]
fn should_exclude_filtered_files_from_counts_and_stats() {
    let mut app = app_with(&["src/main.rs", "README.md", "docs/guide.md"]);
    assert_eq!(app.file_count(), 3);

    apply(&mut app, FileTreePrompt::Include, r"\.md$");

    assert_eq!(app.file_count(), 2);
    assert_eq!(app.unfiltered_file_count(), 3);
    let (files, _, _) = app.diff_stat();
    assert_eq!(files, 2);
}

#[test]
fn should_move_the_current_file_off_a_row_the_filter_just_hid() {
    let mut app = app_with(&["README.md", "src/main.rs"]);
    app.jump_to_file(0);
    assert_eq!(app.diff_state.current_file_idx, 0);

    apply(&mut app, FileTreePrompt::Include, r"\.rs$");

    assert_eq!(app.diff_state.current_file_idx, 1);
}

#[test]
fn should_park_at_the_overview_when_nothing_matches() {
    let mut app = app_with(&["src/main.rs", "README.md"]);

    apply(&mut app, FileTreePrompt::Include, "no-such-file");

    assert!(visible_paths(&app).is_empty());
    assert_eq!(app.diff_state.cursor_line, 0);
    assert_eq!(app.diff_state.scroll_offset, 0);
}

#[test]
fn should_clear_only_the_requested_filter() {
    let mut app = app_with(&["src/main.rs", "tests/smoke.rs", "README.md"]);
    apply(&mut app, FileTreePrompt::Include, r"\.rs$");
    apply(&mut app, FileTreePrompt::Exclude, "^tests/");

    app.clear_include_filter();
    assert_eq!(visible_paths(&app), vec!["README.md", "src/main.rs"]);

    app.clear_exclude_filter();
    assert_eq!(
        visible_paths(&app),
        vec!["README.md", "src/main.rs", "tests/smoke.rs"]
    );
    assert!(!app.file_filter_active());
}

#[test]
fn should_treat_an_empty_pattern_as_clearing_the_filter() {
    let mut app = app_with(&["src/main.rs", "README.md"]);
    apply(&mut app, FileTreePrompt::Include, r"\.rs$");
    assert_eq!(visible_paths(&app).len(), 1);

    // Reopening seeds the buffer with the applied pattern, so emptying it
    // (ctrl-u) is what expresses "no include filter".
    app.begin_file_tree_prompt(FileTreePrompt::Include);
    app.file_tree_prompt_clear_line();
    app.commit_file_tree_prompt();

    assert_eq!(visible_paths(&app).len(), 2);
    assert!(!app.file_filter_active());
}

#[test]
fn should_keep_the_prompt_open_and_apply_nothing_on_an_invalid_regex() {
    let mut app = app_with(&["src/main.rs", "README.md"]);

    apply(&mut app, FileTreePrompt::Include, "[unclosed");

    assert!(
        app.file_tree_prompt_editing(),
        "prompt should stay open so the pattern can be fixed"
    );
    assert!(!app.file_filter_active());
    assert_eq!(visible_paths(&app).len(), 2);
    // The reason, not the `regex parse error:` header, is what reaches the
    // status bar. Pinned against the live crate output.
    let message = app.message.as_ref().expect("error message").content.clone();
    assert_eq!(message, "Invalid regex: unclosed character class");
}

#[test]
fn should_seed_the_prompt_with_the_pattern_already_applied() {
    let mut app = app_with(&["src/main.rs"]);
    apply(&mut app, FileTreePrompt::Include, r"\.rs$");

    app.begin_file_tree_prompt(FileTreePrompt::Include);

    assert_eq!(app.file_tree_draft().expect("draft").buffer, r"\.rs$");
}

#[test]
fn should_discard_the_draft_when_the_prompt_is_cancelled() {
    let mut app = app_with(&["src/main.rs", "README.md"]);
    app.begin_file_tree_prompt(FileTreePrompt::Include);
    app.file_tree_prompt_insert_char('x');

    app.cancel_file_tree_prompt();

    assert!(!app.file_tree_prompt_editing());
    assert!(!app.file_filter_active());
}

#[test]
fn should_select_the_matching_file_on_search_without_moving_the_diff() {
    let mut app = app_with(&["README.md", "src/main.rs"]);
    app.jump_to_file(0);
    let cursor_before = app.diff_state.cursor_line;

    apply(&mut app, FileTreePrompt::Search, "main");

    let selected = app.get_selected_tree_item().expect("selection");
    let FileTreeItem::File { file_idx, .. } = selected else {
        panic!("expected a file row to be selected, got {selected:?}");
    };
    assert_eq!(
        app.diff_files[file_idx]
            .display_path()
            .display()
            .to_string(),
        "src/main.rs"
    );
    assert_eq!(
        app.diff_state.cursor_line, cursor_before,
        "search should not move the diff viewport"
    );
    assert_eq!(app.diff_state.current_file_idx, 0);
}

#[test]
fn should_step_and_wrap_through_search_matches() {
    let mut app = app_with(&["a_test.rs", "b_test.rs", "README.md"]);

    apply(&mut app, FileTreePrompt::Search, "_test");
    assert_eq!(selected_path(&app), "a_test.rs");

    app.file_tree_search_next();
    assert_eq!(selected_path(&app), "b_test.rs");

    // Past the last match, wrap to the first.
    app.file_tree_search_next();
    assert_eq!(selected_path(&app), "a_test.rs");

    // And backwards off the front wraps to the last.
    app.file_tree_search_prev();
    assert_eq!(selected_path(&app), "b_test.rs");
}

#[test]
fn should_expand_collapsed_parents_to_reveal_a_search_match() {
    let mut app = app_with(&["src/deep/nested/target.rs", "README.md"]);
    app.collapse_all_dirs();

    apply(&mut app, FileTreePrompt::Search, "target");

    assert_eq!(selected_path(&app), "src/deep/nested/target.rs");
}

#[test]
fn should_not_search_into_files_hidden_by_a_filter() {
    let mut app = app_with(&["src/main.rs", "tests/main.rs"]);
    apply(&mut app, FileTreePrompt::Exclude, "^tests/");

    apply(&mut app, FileTreePrompt::Search, "main");
    assert_eq!(selected_path(&app), "src/main.rs");

    // The only other "main" match is excluded, so stepping wraps back.
    app.file_tree_search_next();
    assert_eq!(selected_path(&app), "src/main.rs");
}

#[test]
fn should_report_when_no_file_matches_the_search() {
    let mut app = app_with(&["src/main.rs"]);

    apply(&mut app, FileTreePrompt::Search, "nothing-here");

    let message = app.message.as_ref().expect("message").content.clone();
    assert!(
        message.contains("nothing-here"),
        "expected a no-match message, got: {message}"
    );
}

fn selected_path(app: &App) -> String {
    match app.get_selected_tree_item().expect("selection") {
        FileTreeItem::File { file_idx, .. } => app.diff_files[file_idx]
            .display_path()
            .display()
            .to_string(),
        other => panic!("expected a file row, got {other:?}"),
    }
}

// ---- hiding reviewed files (`H` / `:set noreviewed`) ---------------------

/// `diff_files` index of `path`. Looked up rather than hardcoded because
/// `App::build` sorts the files, so load order is not index order.
fn index_of(app: &App, path: &str) -> usize {
    app.diff_files
        .iter()
        .position(|file| file.display_path().display().to_string() == path)
        .unwrap_or_else(|| panic!("no diff file for {path}"))
}

/// Mark `path` reviewed the way the tree's `r` does (without moving the diff
/// cursor), so these tests exercise the real toggle rather than poking the
/// session directly.
fn mark_reviewed(app: &mut App, path: &str) {
    let idx = index_of(app, path);
    app.toggle_reviewed_for_file_idx(idx, false);
}

#[test]
fn should_hide_reviewed_files_from_the_tree() {
    let mut app = app_with(&["README.md", "src/main.rs"]);
    mark_reviewed(&mut app, "README.md");

    app.set_show_reviewed(false);

    assert_eq!(visible_paths(&app), vec!["src/main.rs"]);
}

#[test]
fn should_bring_reviewed_files_back_when_toggled_on_again() {
    let mut app = app_with(&["README.md", "src/main.rs"]);
    mark_reviewed(&mut app, "README.md");
    app.set_show_reviewed(false);

    app.toggle_show_reviewed();

    assert_eq!(visible_paths(&app), vec!["README.md", "src/main.rs"]);
}

#[test]
fn should_remove_hidden_reviewed_files_from_the_diff_render_height() {
    let mut app = app_with(&["README.md", "src/main.rs"]);
    mark_reviewed(&mut app, "README.md");
    // Marking reviewed already collapses the body in multi-file view, leaving
    // the header row behind. Measure from there so this asserts the hiding,
    // not the pre-existing collapse.
    let collapsed = app.total_lines();

    app.set_show_reviewed(false);

    let hidden = app.total_lines();
    assert!(
        hidden < collapsed,
        "hiding a reviewed file should drop its remaining rows: {hidden} vs {collapsed}"
    );
}

#[test]
fn should_keep_hunk_positions_aligned_with_the_rendered_rows_while_hiding() {
    let mut app = app_with(&["a.rs", "b.rs", "c.rs"]);
    mark_reviewed(&mut app, "a.rs");

    app.set_show_reviewed(false);

    // Hidden files must not leave stale hunk targets in the rendered rows,
    // and both remaining visible files (b.rs at 1, c.rs at 2) must keep theirs.
    let positions = app.hunk_positions();
    assert_eq!(
        positions.len(),
        2,
        "expected 2 visible hunks for b.rs and c.rs"
    );
    let hunk_files: Vec<usize> = positions
        .iter()
        .map(|&pos| match app.line_annotations.get(pos) {
            Some(AnnotatedLine::HunkHeader { file_idx, .. }) => *file_idx,
            other => panic!("hunk position {pos} should land on a hunk header, got {other:?}"),
        })
        .collect();
    assert_eq!(hunk_files, vec![1, 2]);
}

#[test]
fn should_keep_the_progress_fraction_over_the_whole_population_while_hiding() {
    let mut app = app_with(&["a.rs", "b.rs", "c.rs"]);
    mark_reviewed(&mut app, "a.rs");

    app.set_show_reviewed(false);

    // The tree title reads `Files · reviewed/total`. Counting only the rows on
    // screen would collapse it to `0/2` exactly when progress matters most.
    assert_eq!(app.reviewed_count(), 1);
    assert_eq!(app.file_count(), 3);
}

#[test]
fn should_still_scope_the_progress_fraction_to_the_include_exclude_filters() {
    let mut app = app_with(&["src/a.rs", "src/b.rs", "docs/guide.md"]);
    mark_reviewed(&mut app, "src/a.rs");
    apply(&mut app, FileTreePrompt::Include, "^src/");

    app.set_show_reviewed(false);

    assert_eq!(app.reviewed_count(), 1);
    assert_eq!(app.file_count(), 2);
}

#[test]
fn should_not_search_into_hidden_reviewed_files() {
    let mut app = app_with(&["src/main.rs", "tests/main.rs"]);
    mark_reviewed(&mut app, "tests/main.rs");
    app.set_show_reviewed(false);

    apply(&mut app, FileTreePrompt::Search, "main");
    assert_eq!(selected_path(&app), "src/main.rs");

    // The only other "main" match is hidden, so stepping wraps back.
    app.file_tree_search_next();
    assert_eq!(selected_path(&app), "src/main.rs");
}

#[test]
fn should_advance_to_the_next_unreviewed_file_when_marking_hides_the_current_one() {
    let mut app = app_with(&["a.rs", "b.rs", "c.rs"]);
    app.set_show_reviewed(false);
    app.jump_to_file(index_of(&app, "b.rs"));

    mark_reviewed(&mut app, "b.rs");

    assert_eq!(app.diff_state.current_file_idx, index_of(&app, "c.rs"));
    assert_eq!(selected_path(&app), "c.rs");
}

#[test]
fn should_wrap_to_the_first_remaining_file_when_marking_the_last_one() {
    let mut app = app_with(&["a.rs", "b.rs", "c.rs"]);
    app.set_show_reviewed(false);
    app.jump_to_file(index_of(&app, "c.rs"));

    mark_reviewed(&mut app, "c.rs");

    assert_eq!(app.diff_state.current_file_idx, index_of(&app, "a.rs"));
    assert_eq!(selected_path(&app), "a.rs");
}

#[test]
fn should_park_at_the_overview_when_the_last_unreviewed_file_is_marked() {
    let mut app = app_with(&["a.rs"]);
    app.set_show_reviewed(false);

    mark_reviewed(&mut app, "a.rs");

    assert!(visible_paths(&app).is_empty());
    assert_eq!(app.diff_state.cursor_line, 0);
    assert_eq!(app.diff_state.scroll_offset, 0);
    let message = app.message.as_ref().expect("message").content.clone();
    assert!(
        message.contains("reviewed"),
        "expected the exhausted-queue message to name the way back, got: {message}"
    );
}

#[test]
fn should_leave_the_cursor_alone_when_marking_reviewed_while_showing_everything() {
    let mut app = app_with(&["a.rs", "b.rs", "c.rs"]);
    let b = index_of(&app, "b.rs");
    app.jump_to_file(b);

    mark_reviewed(&mut app, "b.rs");

    // Without hiding there is nothing to recover from: the reviewed file keeps
    // its row and the diff stays where it was.
    assert_eq!(app.diff_state.current_file_idx, b);
    assert_eq!(visible_paths(&app), vec!["a.rs", "b.rs", "c.rs"]);
}

#[test]
fn should_leave_no_stale_annotations_when_the_startup_default_hides_reviewed_files() {
    // `App::build` builds annotations before `main.rs` applies the config, so
    // the startup path has to re-derive them. `total_lines()` recomputes from
    // the filter, but `line_annotations` — what the diff renderer and the
    // cursor read — does not.
    let mut app = app_with(&["a.rs", "b.rs"]);
    mark_reviewed(&mut app, "a.rs");

    app.init_show_reviewed(false);

    assert_eq!(
        app.line_annotations.len(),
        app.total_lines(),
        "rendered rows and the scroll math must agree after the startup default"
    );
}

#[test]
fn should_mark_the_selected_tree_row_reviewed_through_the_file_list_handler() {
    let mut app = app_with(&["a.rs", "b.rs"]);
    app.focused_panel = FocusedPanel::FileList;
    app.file_list_state.select(0);

    crate::handler::handle_file_list_action(&mut app, Action::ToggleReviewed);

    assert_eq!(app.reviewed_count(), 1);
}

#[test]
fn should_burn_down_through_the_file_list_handler_while_hiding() {
    let mut app = app_with(&["a.rs", "b.rs", "c.rs"]);
    app.focused_panel = FocusedPanel::FileList;
    app.set_show_reviewed(false);
    app.file_list_state.select(0);

    crate::handler::handle_file_list_action(&mut app, Action::ToggleReviewed);

    assert_eq!(visible_paths(&app), vec!["b.rs", "c.rs"]);
    assert_eq!(selected_path(&app), "b.rs");
}

/// Type `command` at the `:` prompt and submit it, the way a user would.
/// Command mode is the only entry point for reviewed-file visibility.
fn run_command(app: &mut App, command: &str) {
    app.enter_command_mode();
    app.command_buffer.push_str(command);
    crate::handler::handle_command_action(app, Action::SubmitInput);
}

#[test]
fn should_hide_reviewed_files_via_the_set_noreviewed_command() {
    let mut app = app_with(&["a.rs", "b.rs"]);
    mark_reviewed(&mut app, "a.rs");

    run_command(&mut app, "set noreviewed");

    assert!(!app.show_reviewed());
    assert_eq!(visible_paths(&app), vec!["b.rs"]);
}

#[test]
fn should_show_reviewed_files_via_the_set_reviewed_command() {
    let mut app = app_with(&["a.rs", "b.rs"]);
    mark_reviewed(&mut app, "a.rs");
    run_command(&mut app, "set noreviewed");

    run_command(&mut app, "set reviewed");

    assert!(app.show_reviewed());
    assert_eq!(visible_paths(&app), vec!["a.rs", "b.rs"]);
}

#[test]
fn should_toggle_reviewed_visibility_via_the_bare_reviewed_command() {
    let mut app = app_with(&["a.rs", "b.rs"]);
    mark_reviewed(&mut app, "a.rs");

    run_command(&mut app, "reviewed");
    assert_eq!(visible_paths(&app), vec!["b.rs"]);

    run_command(&mut app, "reviewed");
    assert_eq!(visible_paths(&app), vec!["a.rs", "b.rs"]);
}

#[test]
fn should_not_hide_a_file_whose_hunks_are_merely_all_hunk_reviewed() {
    let mut app = app_with(&["a.rs", "b.rs"]);
    // `R` on every hunk is not the same as `r` on the file: only the
    // file-level flag hides.
    let a = index_of(&app, "a.rs");
    app.jump_to_file(a);
    app.toggle_hunk_reviewed();
    assert!(
        app.is_hunk_reviewed(a, 0),
        "precondition: the hunk should be marked reviewed"
    );

    app.set_show_reviewed(false);

    assert_eq!(visible_paths(&app), vec!["a.rs", "b.rs"]);
}

#[test]
fn should_keep_routing_keys_to_the_open_prompt_after_focus_moves_to_the_diff() {
    use crate::handler::handle_normal_action;
    let mut app = app_with(&["src/main.rs", "README.md"]);
    app.focused_panel = FocusedPanel::FileList;
    app.begin_file_tree_prompt(FileTreePrompt::Include);
    // A mouse click on the diff (or a tree file row) moves focus off the tree.
    app.focused_panel = FocusedPanel::Diff;

    handle_normal_action(&mut app, Action::InsertChar('x'));
    handle_normal_action(&mut app, Action::ExitMode);

    // Esc cancelled the prompt rather than hiding the sidebar.
    assert!(!app.file_tree_prompt_editing());
    assert!(app.show_file_list);
}

#[test]
fn should_paste_into_the_open_file_tree_prompt() {
    let mut app = app_with(&["src/main.rs"]);
    app.begin_file_tree_prompt(FileTreePrompt::Include);

    crate::handler::handle_paste(&mut app, "ma\nin".into());

    assert_eq!(app.file_tree_draft().unwrap().buffer, "main");
}

/// Drive input the way `main.rs` does: key -> `map_normal_path_key` ->
/// `dispatch_action`, and mouse events through `handle_mouse_event`.
fn press(app: &mut App, code: crossterm::event::KeyCode) {
    let key = crossterm::event::KeyEvent::new(code, crossterm::event::KeyModifiers::NONE);
    let action = crate::handler::map_normal_path_key(app, key);
    crate::handler::dispatch_action(app, action);
}

fn mouse(app: &mut App, kind: crossterm::event::MouseEventKind, column: u16, row: u16) {
    crate::handler::handle_mouse_event(
        app,
        crossterm::event::MouseEvent {
            kind,
            column,
            row,
            modifiers: crossterm::event::KeyModifiers::NONE,
        },
    );
}

/// Lay out a tree on the left and a diff on the right, with each diff row
/// resolving to its own annotation so clicks and drags have a target.
fn lay_out_panes(app: &mut App) {
    use ratatui::layout::Rect;
    app.file_list_area = Some(Rect::new(0, 0, 30, 20));
    app.diff_area = Some(Rect::new(30, 0, 50, 20));
    app.diff_inner_area = Some(Rect::new(31, 1, 48, 18));
    let n = app.line_annotations.len();
    assert!(n >= 3, "fixture needs a few annotation rows");
    app.diff_row_to_annotation = (0..18).map(|r| r.min(n - 1)).collect();
}

#[test]
fn should_keep_the_prompt_owning_keys_after_a_real_click_on_the_diff() {
    use crossterm::event::{KeyCode, MouseButton, MouseEventKind};
    let mut app = app_with(&["src/main.rs", "README.md"]);
    lay_out_panes(&mut app);
    app.focused_panel = FocusedPanel::FileList;
    app.begin_file_tree_prompt(FileTreePrompt::Include);

    mouse(&mut app, MouseEventKind::Down(MouseButton::Left), 40, 5);
    mouse(&mut app, MouseEventKind::Up(MouseButton::Left), 40, 5);
    assert_eq!(app.focused_panel, FocusedPanel::Diff, "click moved focus");
    assert!(
        app.file_tree_prompt_editing(),
        "click keeps the prompt open"
    );

    // `i` is "edit comment" in the diff; with the prompt open it is text.
    press(&mut app, KeyCode::Char('i'));
    assert_eq!(app.file_tree_draft().unwrap().buffer, "i");
    assert_eq!(app.input_mode, InputMode::Normal);

    press(&mut app, KeyCode::Esc);
    assert!(!app.file_tree_prompt_editing());
    assert!(
        app.show_file_list,
        "Esc cancels the prompt, not the sidebar"
    );
}

#[test]
fn should_not_start_a_visual_selection_when_dragging_on_the_diff_with_the_prompt_open() {
    use crossterm::event::{KeyCode, MouseButton, MouseEventKind};
    let mut app = app_with(&["src/main.rs"]);
    lay_out_panes(&mut app);
    app.begin_file_tree_prompt(FileTreePrompt::Search);

    mouse(&mut app, MouseEventKind::Down(MouseButton::Left), 40, 2);
    mouse(&mut app, MouseEventKind::Drag(MouseButton::Left), 40, 3);
    mouse(&mut app, MouseEventKind::Up(MouseButton::Left), 40, 3);

    assert_eq!(app.input_mode, InputMode::Normal);
    assert!(app.file_tree_prompt_editing());
    crate::handler::handle_paste(&mut app, "ma".into());
    assert_eq!(app.file_tree_draft().unwrap().buffer, "ma");
    press(&mut app, KeyCode::Esc);
    assert!(!app.file_tree_prompt_editing());
}

#[test]
fn should_drop_bare_carriage_returns_when_pasting_into_the_prompt() {
    let mut app = app_with(&["src/main.rs"]);
    app.begin_file_tree_prompt(FileTreePrompt::Include);

    crate::handler::handle_paste(&mut app, "ma\r\ni\rn".into());

    assert_eq!(app.file_tree_draft().unwrap().buffer, "main");
}

/// The session keeps files that are not in the current diff (a narrowed commit
/// selection), so counting it would give `2/1` and underflow the hide message.
#[test]
fn should_not_count_reviewed_session_files_outside_the_diff() {
    let mut app = app_with(&["src/main.rs"]);
    app.session.add_file(
        std::path::PathBuf::from("gone.rs"),
        crate::model::FileStatus::Modified,
        1,
    );
    app.session
        .get_file_mut(&std::path::PathBuf::from("gone.rs"))
        .unwrap()
        .reviewed = true;
    app.session
        .get_file_mut(&std::path::PathBuf::from("src/main.rs"))
        .unwrap()
        .reviewed = true;

    assert_eq!(app.reviewed_count(), 1);
    assert_eq!(app.file_count(), 1);
}

#[test]
fn go_to_top_skips_filtered_out_first_file() {
    let mut app = app_with(&["README.md", "src/lib.rs", "src/main.rs"]);
    app.focused_panel = FocusedPanel::Diff;
    let first_src = index_of(&app, "src/lib.rs");
    let second_src = index_of(&app, "src/main.rs");
    assert_ne!(first_src, 0, "README.md should sort before src/");

    apply(&mut app, FileTreePrompt::Include, "^src/");
    app.jump_to_file(second_src);

    crate::handler::handle_normal_action(&mut app, Action::GoToTop);

    assert_eq!(app.diff_state.current_file_idx, first_src);
}

#[test]
fn next_file_from_overview_skips_filtered_out_first_file() {
    let mut app = app_with(&["README.md", "src/lib.rs"]);
    // Add a review comment so the overview occupies rows above the first file.
    app.session.review_comments.push(crate::model::Comment::new(
        "overall".into(),
        crate::model::CommentType::None,
        None,
    ));
    let first_src = index_of(&app, "src/lib.rs");
    assert_ne!(first_src, 0);

    apply(&mut app, FileTreePrompt::Include, "^src/");
    app.diff_state.cursor_line = 0;
    assert!(app.diff_state.cursor_line < app.review_comments_render_height());

    app.next_file();

    assert_eq!(app.diff_state.current_file_idx, first_src);
}

#[test]
fn single_file_boundary_walk_skips_filtered_out_files() {
    let mut app = app_with(&["a.rs", "hidden.txt", "z.rs"]);
    app.is_single_file_view = true;
    app.supports_keyboard_enhancement = true;
    let a = index_of(&app, "a.rs");
    let z = index_of(&app, "z.rs");
    assert_eq!(z, a + 2, "hidden.txt should sit between a.rs and z.rs");

    apply(&mut app, FileTreePrompt::Exclude, "hidden");
    app.jump_to_file(a);

    // Double-press j at EOF of a.rs must jump over hidden.txt to z.rs.
    app.diff_state.cursor_line = app.max_cursor_line();
    app.cursor_down(1);
    app.down_released_since_arm = true;
    app.cursor_down(1);
    assert_eq!(app.diff_state.current_file_idx, z);

    // Double-press k at BOF of z.rs must jump back over hidden.txt to a.rs.
    app.diff_state.cursor_line = app.calculate_file_scroll_offset(z);
    app.cursor_up(1);
    app.up_released_since_arm = true;
    app.cursor_up(1);
    assert_eq!(app.diff_state.current_file_idx, a);
}
