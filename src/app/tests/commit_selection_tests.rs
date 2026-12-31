use crate::app::*;
use crate::forge::traits::{ForgeRepository, PrSessionKey};
use crate::model::FileStatus;
use crate::vcs::traits::VcsType;

struct DummyVcs {
    info: VcsInfo,
    range_diff: Vec<DiffFile>,
    draft_diff: Vec<DiffFile>,
    total_lines: u32,
    unstaged_diff: Vec<DiffFile>,
    unstaged_fetches: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

impl VcsBackend for DummyVcs {
    fn info(&self) -> &VcsInfo {
        &self.info
    }

    fn get_working_tree_diff(&self, _highlighter: &SyntaxHighlighter) -> Result<Vec<DiffFile>> {
        Err(TuicrError::NoChanges)
    }

    fn get_unstaged_diff(&self, _highlighter: &SyntaxHighlighter) -> Result<Vec<DiffFile>> {
        self.unstaged_fetches
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        if self.unstaged_diff.is_empty() {
            return Err(TuicrError::NoChanges);
        }
        Ok(self.unstaged_diff.clone())
    }

    fn get_commit_range_diff(
        &self,
        _revision_range: &crate::vcs::traits::ResolvedRevisionRange<'_>,
        _highlighter: &SyntaxHighlighter,
    ) -> Result<Vec<DiffFile>> {
        Ok(self.range_diff.clone())
    }

    fn load_revision_draft_diff(
        &self,
        _paths: &[PathBuf],
        _highlighter: &SyntaxHighlighter,
    ) -> Result<Vec<DiffFile>> {
        Ok(self.draft_diff.clone())
    }

    fn fetch_context_lines(
        &self,
        _file_path: &Path,
        _file_status: FileStatus,
        _ref_commit: Option<&str>,
        _start_line: u32,
        _end_line: u32,
    ) -> Result<Vec<DiffLine>> {
        Ok(Vec::new())
    }

    fn file_line_count(
        &self,
        _file_path: &Path,
        _file_status: FileStatus,
        _ref_commit: Option<&str>,
    ) -> Result<u32> {
        Ok(self.total_lines)
    }
}

fn build_app(commit_list: Vec<CommitInfo>) -> App {
    build_app_with_range_diff(commit_list, Vec::new())
}

fn build_app_with_range_diff(commit_list: Vec<CommitInfo>, range_diff: Vec<DiffFile>) -> App {
    build_app_with_range_diff_and_drafts(commit_list, range_diff, Vec::new())
}

fn build_app_with_range_diff_and_drafts(
    commit_list: Vec<CommitInfo>,
    range_diff: Vec<DiffFile>,
    draft_diff: Vec<DiffFile>,
) -> App {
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
        Box::new(DummyVcs {
            info: vcs_info.clone(),
            range_diff,
            draft_diff,
            total_lines: 0,
            unstaged_diff: Vec::new(),
            unstaged_fetches: Default::default(),
        }),
        vcs_info,
        Theme::dark(),
        None,
        false,
        Vec::new(),
        session,
        DiffSource::WorkingTree,
        InputMode::CommitSelect,
        commit_list,
        None,
        None,
    )
    .expect("failed to build test app")
}

fn normal_commit(id: &str) -> CommitInfo {
    CommitInfo {
        id: id.to_string(),
        short_id: id.to_string(),
        branch_name: None,
        summary: "Test commit".to_string(),
        body: None,
        author: "Test".to_string(),
        time: Utc::now(),
    }
}

#[test]
fn special_commit_count_counts_leading_special_entries() {
    let app = build_app(vec![
        App::staged_commit_entry(),
        App::unstaged_commit_entry(),
        normal_commit("abc123"),
    ]);

    assert_eq!(app.special_commit_count(), 2);
}

#[test]
fn special_commit_count_ignores_non_leading_special_entries() {
    let app = build_app(vec![normal_commit("abc123"), App::staged_commit_entry()]);

    assert_eq!(app.special_commit_count(), 0);
}

#[test]
fn toggle_commit_selection_from_all_selected_selects_only_cursor() {
    for cursor in 0..3 {
        let mut app = build_app(vec![
            normal_commit("abc123"),
            normal_commit("def456"),
            normal_commit("789abc"),
        ]);
        app.commit_selection_range = Some((0, 2));
        app.commit_list_cursor = cursor;

        app.toggle_commit_selection();

        assert_eq!(app.commit_selection_range, Some((cursor, cursor)));
    }
}

#[test]
fn toggle_commit_selection_keeps_partial_range_shrink_behavior() {
    let mut app = build_app(vec![
        normal_commit("abc123"),
        normal_commit("def456"),
        normal_commit("789abc"),
    ]);
    app.commit_selection_range = Some((0, 1));
    app.commit_list_cursor = 0;

    app.toggle_commit_selection();

    assert_eq!(app.commit_selection_range, Some((1, 1)));
}

#[test]
fn initial_commit_range_all_selects_full_span() {
    assert_eq!(
        App::initial_commit_range(CommitSelectionStart::All, 4),
        Some((0, 3))
    );
}

#[test]
fn initial_commit_range_oldest_selects_last_index() {
    // review_commits is stored newest-first, so the oldest commit is the last
    // index regardless of the display order.
    assert_eq!(
        App::initial_commit_range(CommitSelectionStart::Oldest, 4),
        Some((3, 3))
    );
}

#[test]
fn initial_commit_range_empty_is_none() {
    assert_eq!(
        App::initial_commit_range(CommitSelectionStart::Oldest, 0),
        None
    );
    assert_eq!(
        App::initial_commit_range(CommitSelectionStart::All, 0),
        None
    );
}

#[test]
fn commit_data_index_is_identity_when_descending() {
    let mut app = build_app(vec![
        normal_commit("a"),
        normal_commit("b"),
        normal_commit("c"),
    ]);
    app.review_commits = app.commit_list.clone();
    app.commit_order = CommitOrder::Descending;
    for i in 0..3 {
        assert_eq!(app.commit_data_index(i), i);
    }
}

#[test]
fn commit_data_index_mirrors_and_round_trips_when_ascending() {
    let mut app = build_app(vec![
        normal_commit("a"),
        normal_commit("b"),
        normal_commit("c"),
    ]);
    app.review_commits = app.commit_list.clone();
    app.commit_order = CommitOrder::Ascending;
    assert_eq!(app.commit_data_index(0), 2);
    assert_eq!(app.commit_data_index(2), 0);
    // The mapping is its own inverse (data <-> display row).
    for i in 0..3 {
        assert_eq!(app.commit_data_index(app.commit_data_index(i)), i);
    }
}

fn inline_selector_app(order: CommitOrder) -> App {
    let mut app = build_app(
        (0..12)
            .map(|i| normal_commit(&format!("c{i:06}")))
            .collect(),
    );
    app.review_commits = app.commit_list.clone();
    app.diff_source =
        DiffSource::CommitRange(app.review_commits.iter().map(|c| c.id.clone()).collect());
    app.input_mode = InputMode::Normal;
    app.commit_order = order;
    app.show_commit_selector = true;
    app.commit_selection_range = Some((0, 11));
    app
}

fn draw_inline_selector(app: &mut App, height: u16) -> ratatui::buffer::Buffer {
    use ratatui::{Terminal, backend::TestBackend};
    let mut terminal = Terminal::new(TestBackend::new(120, height)).unwrap();
    terminal
        .draw(|frame| crate::ui::render(frame, app))
        .expect("draw review");
    terminal.backend().buffer().clone()
}

fn assert_inline_cursor_visible(app: &App, buffer: &ratatui::buffer::Buffer) {
    let inner = app.commit_list_inner_area.expect("inline selector visible");
    let cursor_id = &app.review_commits[app.commit_list_cursor].short_id;
    let visible = (inner.y..inner.bottom()).any(|y| {
        let row: String = (inner.x..inner.right())
            .map(|x| buffer[(x, y)].symbol())
            .collect();
        row.contains('▸') && row.contains(cursor_id)
    });
    assert!(
        visible,
        "cursor {cursor_id} is missing from the rendered selector (offset={}, height={})",
        app.commit_list_scroll_offset, inner.height,
    );
}

#[test]
fn inline_selector_keeps_cycled_commits_visible_in_both_orders() {
    for order in [CommitOrder::Descending, CommitOrder::Ascending] {
        for next in [true, false] {
            let mut app = inline_selector_app(order);
            // Start at the opposite end so both directions cross a viewport edge.
            app.commit_list_cursor = if next { 0 } else { 11 };
            app.commit_selection_range = Some((app.commit_list_cursor, app.commit_list_cursor));
            draw_inline_selector(&mut app, 24);
            for _ in 0..14 {
                if next {
                    app.cycle_commit_next();
                } else {
                    app.cycle_commit_prev();
                }
                let buffer = draw_inline_selector(&mut app, 24);
                assert_inline_cursor_visible(&app, &buffer);
            }
        }
    }
}

#[test]
fn inline_selector_reveals_commit_cycled_while_hidden() {
    for order in [CommitOrder::Descending, CommitOrder::Ascending] {
        let mut app = inline_selector_app(order);
        draw_inline_selector(&mut app, 24);
        app.toggle_commit_selector();
        app.cycle_commit_next();
        draw_inline_selector(&mut app, 24);
        assert!(app.commit_list_inner_area.is_none());
        app.toggle_commit_selector();
        let buffer = draw_inline_selector(&mut app, 24);
        assert_inline_cursor_visible(&app, &buffer);
    }
}

#[test]
fn inline_selector_keeps_cursor_visible_after_resize() {
    for order in [CommitOrder::Descending, CommitOrder::Ascending] {
        let mut app = inline_selector_app(order);
        app.commit_list_cursor = 5;
        draw_inline_selector(&mut app, 24);
        let previous_height = app.commit_list_viewport_height;
        let buffer = draw_inline_selector(&mut app, 7);
        assert!(app.commit_list_viewport_height < previous_height);
        assert_inline_cursor_visible(&app, &buffer);
    }
}

#[test]
fn toggle_commit_selector_flips_visibility_and_drops_focus() {
    let mut app = build_app(vec![normal_commit("a"), normal_commit("b")]);
    app.show_commit_selector = true;
    app.focused_panel = FocusedPanel::CommitSelector;

    app.toggle_commit_selector();
    assert!(!app.show_commit_selector);
    // Hiding the focused pane returns focus to the diff.
    assert_eq!(app.focused_panel, FocusedPanel::Diff);

    app.toggle_commit_selector();
    assert!(app.show_commit_selector);
}

#[test]
fn has_review_commits_ignores_visibility_but_requires_multiple_non_worktree() {
    let mut app = build_app(vec![normal_commit("a"), normal_commit("b")]);
    app.review_commits = app.commit_list.clone();
    app.diff_source = DiffSource::CommitRange(vec!["a".to_string(), "b".to_string()]);

    app.show_commit_selector = false;
    assert!(app.has_review_commits());
    assert!(!app.has_inline_commit_selector());

    // Working-tree reviews never cycle commits.
    app.diff_source = DiffSource::WorkingTree;
    assert!(!app.has_review_commits());
}

#[test]
fn commit_selection_summary_shows_position_for_single_and_count_for_range() {
    let mut app = build_app(vec![
        normal_commit("a"),
        normal_commit("b"),
        normal_commit("c"),
    ]);
    app.review_commits = app.commit_list.clone();

    // Whole range selected -> no summary (caller shows the plain total).
    app.commit_selection_range = Some((0, 2));
    assert_eq!(app.commit_selection_summary(), None);

    // Single commit, descending: position == data index + 1, so cycling moves it.
    app.commit_order = CommitOrder::Descending;
    app.commit_selection_range = Some((0, 0));
    assert_eq!(
        app.commit_selection_summary().as_deref(),
        Some("commit 1/3")
    );
    app.commit_selection_range = Some((2, 2));
    assert_eq!(
        app.commit_selection_summary().as_deref(),
        Some("commit 3/3")
    );

    // Single commit, ascending: display position is mirrored (top row == 1).
    app.commit_order = CommitOrder::Ascending;
    app.commit_selection_range = Some((0, 0)); // newest -> bottom row
    assert_eq!(
        app.commit_selection_summary().as_deref(),
        Some("commit 3/3")
    );
    app.commit_selection_range = Some((2, 2)); // oldest -> top row
    assert_eq!(
        app.commit_selection_summary().as_deref(),
        Some("commit 1/3")
    );

    // Multi-commit subrange -> selected count.
    app.commit_order = CommitOrder::Descending;
    app.commit_selection_range = Some((0, 1));
    assert_eq!(
        app.commit_selection_summary().as_deref(),
        Some("2 of 3 commits")
    );
}

/// A file that lives only inside a commit, never in the working tree.
fn commit_only_file(path: &Path, hunks: Vec<DiffHunk>) -> DiffFile {
    DiffFile {
        old_path: None,
        new_path: Some(path.to_path_buf()),
        status: FileStatus::Modified,
        hunks,
        is_binary: false,
        is_too_large: false,
        is_commit_message: false,
        content_hash: 7,
    }
}

fn one_line_hunk() -> DiffHunk {
    DiffHunk {
        header: "@@ -1,1 +1,1 @@".to_string(),
        lines: vec![DiffLine {
            origin: LineOrigin::Addition,
            content: "let x = 1;".to_string(),
            old_lineno: None,
            new_lineno: Some(1),
            raw_content: None,
            highlighted_spans: None,
            stage: None,
        }],
        old_start: 1,
        old_count: 1,
        new_start: 1,
        new_count: 1,
    }
}

/// The index of `path` in the loaded diff. A single-commit selection also gets
/// a synthetic commit-message row, so the real file is not always first.
fn loaded_file_idx(app: &App, path: &Path) -> usize {
    app.diff_files
        .iter()
        .position(|file| file.display_path() == path)
        .expect("the commit's file should be loaded")
}

/// Marking a file reviewed with `r` must work for a file that only exists in a
/// selected commit, not just for staged and unstaged ones.
///
/// `toggle_reviewed_for_file_idx` looks the file up in `session.files` and
/// returns silently when it is absent. Only files that were registered with
/// `session.add_diff_file` are in there. Staged and unstaged files get
/// registered by the initial working-tree load, so they toggle. Files reached
/// by narrowing the inline commit pane never did.
#[test]
fn should_mark_a_commit_only_file_reviewed_after_narrowing_the_commit_pane() {
    let mut app = build_app(vec![normal_commit("c2"), normal_commit("c1")]);
    app.review_commits = app.commit_list.clone();
    let path = PathBuf::from("src/only_in_commit.rs");
    app.commit_diff_cache
        .insert((0, 0), vec![commit_only_file(&path, Vec::new())]);

    // Narrow the pane to c2 alone and load its diff.
    app.commit_selection_range = Some((0, 0));
    app.reload_inline_selection()
        .expect("reload should succeed");

    // when: the user presses `r` on it
    app.toggle_reviewed_for_file_idx(loaded_file_idx(&app, &path), true);

    // then
    assert!(
        app.session.is_file_reviewed(&path),
        "pressing r on a commit-only file must mark it reviewed"
    );
}

/// The hunk-level mark (`R`) has the same dependency on session registration as
/// the file-level one, so it failed in the same place for the same reason.
#[test]
fn should_mark_a_hunk_reviewed_in_a_commit_only_file_after_narrowing_the_commit_pane() {
    let mut app = build_app(vec![normal_commit("c2"), normal_commit("c1")]);
    app.review_commits = app.commit_list.clone();
    let path = PathBuf::from("src/only_in_commit.rs");
    app.commit_diff_cache
        .insert((0, 0), vec![commit_only_file(&path, vec![one_line_hunk()])]);

    app.commit_selection_range = Some((0, 0));
    app.reload_inline_selection()
        .expect("reload should succeed");
    let file_idx = loaded_file_idx(&app, &path);

    // when: the user puts the cursor on the hunk header and presses `R`
    let header_line = app
        .hunk_header_line(file_idx, 0)
        .expect("the hunk should have a header line");
    app.diff_state.cursor_line = header_line;
    app.toggle_hunk_reviewed();

    // then
    assert!(
        app.is_hunk_reviewed(file_idx, 0),
        "pressing R on a hunk in a commit-only file must mark it reviewed"
    );
}

/// Selecting every commit takes a different route to its files: the
/// whole-range copy in `range_diff_files`, not the subrange cache. So it needs
/// its own test. The two above would pass with that wider route still broken.
#[test]
fn should_mark_a_commit_only_file_reviewed_when_every_commit_is_selected() {
    let mut app = build_app(vec![normal_commit("c2"), normal_commit("c1")]);
    app.review_commits = app.commit_list.clone();
    let path = PathBuf::from("src/only_in_commit.rs");
    app.range_diff_files = Some(vec![commit_only_file(&path, Vec::new())]);

    app.commit_selection_range = Some((0, 1));
    app.reload_inline_selection()
        .expect("reload should succeed");

    // when
    app.toggle_reviewed_for_file_idx(loaded_file_idx(&app, &path), true);

    // then
    assert!(
        app.session.is_file_reviewed(&path),
        "pressing r must work when the whole commit range is selected"
    );
}

/// Leaving a comment needs the same session registration the review marks need,
/// because `add_comment_to_session` looks the file up the same way. It fails
/// loudly where `r` and `R` fail silently, so this asserts on the error rather
/// than on a missing mark.
#[test]
fn should_comment_on_a_commit_only_file_after_narrowing_the_commit_pane() {
    use crate::model::comment::{CommentType, LineSide};
    use crate::review_store::{AddCommentRequest, CommentTarget, add_comment_to_session};

    let mut app = build_app(vec![normal_commit("c2"), normal_commit("c1")]);
    app.review_commits = app.commit_list.clone();
    let path = PathBuf::from("src/only_in_commit.rs");
    app.commit_diff_cache
        .insert((0, 0), vec![commit_only_file(&path, vec![one_line_hunk()])]);

    app.commit_selection_range = Some((0, 0));
    app.reload_inline_selection()
        .expect("reload should succeed");

    // when: the user writes a line comment on the commit-only file
    let saved = add_comment_to_session(
        &mut app.session,
        AddCommentRequest {
            target: CommentTarget::Line {
                path: path.clone(),
                line: 1,
                side: LineSide::New,
            },
            content: "this landed two commits ago".to_string(),
            comment_type: CommentType::from_id("note"),
            author: "user".to_string(),
            commit_id: None,
        },
    );

    // then
    assert!(
        saved.is_ok(),
        "commenting on a commit-only file must not fail: {:?}",
        saved.err()
    );
    assert_eq!(
        app.session
            .files
            .get(&path)
            .expect("the file should be in the session")
            .line_comments
            .get(&1)
            .map(Vec::len),
        Some(1),
        "the comment must be stored against the file"
    );
}

#[test]
fn minimal_ui_starts_on_the_first_file_and_keeps_comment_rows() {
    use crate::model::comment::{Comment, CommentType, LineSide};

    let path = PathBuf::from("src/lib.rs");
    let mut app = build_app(vec![]);
    app.diff_files = vec![commit_only_file(&path, vec![one_line_hunk()])];
    App::register_diff_files(&mut app.session, &app.diff_files, false);
    app.session.review_comments.push(Comment::new(
        "review note stays".to_string(),
        CommentType::from_id("note"),
        None,
    ));
    app.session
        .files
        .get_mut(&path)
        .expect("file is registered")
        .line_comments
        .entry(1)
        .or_default()
        .push(Comment::new(
            "line note stays".to_string(),
            CommentType::from_id("note"),
            Some(LineSide::New),
        ));
    app.rebuild_annotations();

    // The default landing is the review-comments overview, above the file.
    assert!(app.is_cursor_in_overview());
    assert!(app.show_review_comments_header());

    app.minimal_ui = true;
    app.diff_state.viewport_width = 80;
    app.sort_files_by_directory(true);
    app.rebuild_annotations();
    assert!(!app.pending_minimal_ui_start);

    assert!(!app.is_cursor_in_overview());
    assert_eq!(app.current_file_path(), Some(&path));
    assert_eq!(
        app.diff_state.cursor_line,
        app.review_comments_render_height()
    );
    assert!(matches!(
        app.line_annotations.get(app.diff_state.cursor_line),
        Some(AnnotatedLine::FileHeader { file_idx: 0 })
    ));
    assert!(
        app.line_annotations
            .iter()
            .any(|line| matches!(line, AnnotatedLine::ReviewComment { .. }))
    );
    assert!(
        app.line_annotations
            .iter()
            .any(|line| matches!(line, AnnotatedLine::LineComment { .. }))
    );
    assert!(app.show_review_comments_header());

    let before = app.diff_state.cursor_line;
    app.next_hunk();
    assert!(app.diff_state.cursor_line > before);
    assert!(matches!(
        app.line_annotations[app.diff_state.cursor_line],
        AnnotatedLine::HunkHeader { .. }
    ));

    app.queue_editor_for_focused_item();
    let message = app
        .message
        .as_ref()
        .map(|message| message.content.as_str())
        .unwrap_or("");
    assert!(
        message.contains("src/lib.rs"),
        "editor handoff should resolve the open file, got {message:?}"
    );
}

#[test]
fn minimal_ui_status_bar_stays_for_operating_state() {
    let mut app = build_app(vec![]);
    assert!(app.shows_status_bar());

    app.input_mode = InputMode::Normal;
    app.minimal_ui = true;
    assert!(!app.shows_status_bar());

    for mode in [
        InputMode::Command,
        InputMode::Search,
        InputMode::Comment,
        InputMode::Confirm,
        InputMode::Help,
    ] {
        app.input_mode = mode;
        assert!(app.shows_status_bar(), "{mode:?}");
    }

    app.input_mode = InputMode::Normal;
    app.set_error("reload failed");
    assert!(app.shows_status_bar());
    app.message = None;
    app.dirty = true;
    assert!(app.shows_status_bar());
    app.dirty = false;
    app.forge_review_threads_loading = true;
    assert!(app.shows_status_bar());
    app.forge_review_threads_loading = false;
    app.pr_reload_state = Some(PrReloadRequest {
        repository: crate::forge::traits::ForgeRepository::github("github.com", "a", "b"),
        pr_number: 1,
        head_sha: "abc".to_string(),
        started_at: std::time::Instant::now(),
        anchor: None,
        restore_overview_cursor: None,
    });
    assert!(app.shows_status_bar());
    app.pr_reload_state = None;
    app.pending_count = Some(4);
    assert!(app.shows_status_bar());
    app.pending_count = None;
    app.begin_file_tree_prompt(FileTreePrompt::Include);
    assert!(app.shows_status_bar());

    app.file_filter.draft = None;
    assert!(!app.shows_status_bar());
}

#[test]
fn is_diff_sole_pane_only_when_no_other_panes_visible() {
    let mut app = build_app(vec![normal_commit("a"), normal_commit("b")]);
    app.review_commits = app.commit_list.clone();
    app.diff_source = DiffSource::CommitRange(vec!["a".to_string(), "b".to_string()]);

    // File list visible -> not sole.
    app.show_file_list = true;
    app.show_commit_selector = false;
    assert!(!app.is_diff_sole_pane());

    // File list hidden but commit selector visible -> not sole.
    app.show_file_list = false;
    app.show_commit_selector = true;
    assert!(app.has_inline_commit_selector());
    assert!(!app.is_diff_sole_pane());

    // Both hidden -> diff is the sole pane.
    app.show_commit_selector = false;
    assert!(app.is_diff_sole_pane());
}

#[test]
fn review_comments_header_hidden_while_empty() {
    let mut app = build_app(vec![normal_commit("a")]);
    app.is_single_file_view = false;

    // Empty section -> no header.
    assert!(!app.has_review_section_content());
    assert!(!app.show_review_comments_header());

    // A local review comment gives the section content -> header shows.
    app.session.review_comments.push(crate::model::Comment::new(
        "review-level".to_string(),
        crate::model::CommentType::from_id("note"),
        None,
    ));
    assert!(app.has_review_section_content());
    assert!(app.show_review_comments_header());

    // Single-file view always hides the header.
    app.is_single_file_view = true;
    assert!(!app.show_review_comments_header());
}

fn commit_with_body(id: &str, body: &str) -> CommitInfo {
    CommitInfo {
        body: Some(body.to_string()),
        ..normal_commit(id)
    }
}

#[test]
fn should_show_the_commit_message_when_one_commit_is_chosen_in_the_target_selector() {
    let path = PathBuf::from("src/only_in_commit.rs");
    let mut app = build_app_with_range_diff(
        vec![commit_with_body("c1", "why this change was made")],
        vec![commit_only_file(&path, vec![one_line_hunk()])],
    );
    app.commit_list_cursor = 0;
    app.commit_selection_range = Some((0, 0));

    // when: the user presses Enter on that one commit
    app.confirm_commit_selection()
        .expect("confirming one commit should load its diff");

    // then
    let message = app
        .diff_files
        .iter()
        .find(|file| file.is_commit_message)
        .expect("a single-commit review should carry its commit message");
    let rendered: Vec<&str> = message.hunks[0]
        .lines
        .iter()
        .map(|line| line.content.as_str())
        .collect();
    assert!(
        rendered.contains(&"why this change was made"),
        "the message body should be readable, got {rendered:?}"
    );
}

fn commit_message_path(short_id: &str) -> PathBuf {
    PathBuf::from(format!("Commit Message ({short_id})"))
}

fn commit_message_file(app: &App) -> Option<&DiffFile> {
    app.diff_files.iter().find(|file| file.is_commit_message)
}

fn single_commit_review() -> App {
    let mut app = build_app_with_range_diff(
        vec![commit_with_body("c1", "why this change was made")],
        vec![commit_only_file(
            &PathBuf::from("src/only_in_commit.rs"),
            vec![one_line_hunk()],
        )],
    );
    app.commit_selection_range = Some((0, 0));
    app.confirm_commit_selection().unwrap();
    app
}

#[test]
fn should_preserve_commit_message_and_comments_on_manual_reload() {
    let mut app = single_commit_review();
    let message = commit_message_file(&app).unwrap().clone();
    let comment = crate::model::comment::Comment::new(
        "Keep this explanation".into(),
        crate::model::comment::CommentType::None,
        Some(crate::model::comment::LineSide::New),
    );
    app.session
        .files
        .get_mut(message.display_path())
        .unwrap()
        .line_comments
        .insert(3, vec![comment.clone()]);
    app.save_current_session_merging_external().unwrap();

    // Repeated :e must neither drop nor duplicate the synthetic file.
    for _ in 0..2 {
        app.reload_diff_files().unwrap();
        assert_eq!(
            app.diff_files
                .iter()
                .filter(|f| f.is_commit_message)
                .count(),
            1
        );
        assert_eq!(
            commit_message_file(&app).unwrap().content_hash,
            message.content_hash
        );
        assert_eq!(
            app.session.files[message.display_path()].line_comments[&3][0].id,
            comment.id
        );
    }
}

#[test]
fn should_not_treat_commit_message_as_a_watched_diff_change() {
    let app = single_commit_review();
    assert!(commit_message_file(&app).is_some());
    assert!(app.fetch_changed_diff_files().unwrap().is_none());
}

#[test]
fn should_preserve_commit_message_when_watched_diff_changes() {
    let mut app = single_commit_review();
    let message_hash = commit_message_file(&app).unwrap().content_hash;
    let changed = commit_only_file(
        &PathBuf::from("src/newly_visible.rs"),
        vec![one_line_hunk()],
    );
    let request = DiffWatchReloadRequest {
        diff_source: app.diff_source.clone(),
        commit_selection_range: app.commit_selection_range,
    };
    let (tx, rx) = std::sync::mpsc::channel();
    tx.send(DiffWatchReloadEvent::Done {
        request: request.clone(),
        result: Ok(Some(vec![changed.clone()])),
        commits: None,
        change_status: None,
        working_tree_rows: Vec::new(),
    })
    .unwrap();
    app.diff_watch_reload = Some(DiffWatchReload { request, rx });

    assert!(app.poll_diff_watch_changes());
    assert_eq!(
        commit_message_file(&app).unwrap().content_hash,
        message_hash
    );
    assert!(
        app.diff_files
            .iter()
            .any(|f| f.display_path() == changed.display_path())
    );
    assert_eq!(app.diff_files.len(), 2);
}

#[test]
fn should_add_and_drop_the_commit_message_as_the_inline_pane_narrows_and_widens() {
    let path = PathBuf::from("src/only_in_commit.rs");
    let mut app = build_app(vec![commit_with_body("c2", "second"), normal_commit("c1")]);
    app.review_commits = app.commit_list.clone();
    app.commit_diff_cache
        .insert((0, 0), vec![commit_only_file(&path, vec![one_line_hunk()])]);
    app.range_diff_files = Some(vec![commit_only_file(&path, vec![one_line_hunk()])]);

    // when: the pane narrows to one commit
    app.commit_selection_range = Some((0, 0));
    app.reload_inline_selection()
        .expect("narrowing should load");

    // then
    assert_eq!(
        commit_message_file(&app).map(|file| file.display_path().clone()),
        Some(commit_message_path("c2")),
        "narrowing to one commit should show that commit's message"
    );

    // when: the pane widens back to both commits
    app.commit_selection_range = Some((0, 1));
    app.reload_inline_selection().expect("widening should load");

    // then
    assert!(
        commit_message_file(&app).is_none(),
        "a two-commit view has no single message to show"
    );
}

#[test]
fn should_not_show_a_commit_message_for_the_unstaged_row() {
    let path = PathBuf::from("src/only_in_commit.rs");
    let mut app = build_app(vec![App::unstaged_commit_entry(), normal_commit("c1")]);
    app.review_commits = app.commit_list.clone();
    app.commit_diff_cache
        .insert((0, 0), vec![commit_only_file(&path, vec![one_line_hunk()])]);

    // when: the pane narrows onto the unstaged row
    app.commit_selection_range = Some((0, 0));
    app.reload_inline_selection()
        .expect("narrowing should load");

    // then
    assert!(
        commit_message_file(&app).is_none(),
        "the unstaged placeholder is not a commit and has no message"
    );
}

#[test]
fn should_comment_on_the_commit_message_of_a_commit_chosen_from_the_target_selector() {
    use crate::model::comment::{CommentType, LineSide};
    use crate::review_store::{AddCommentRequest, CommentTarget, add_comment_to_session};

    let path = PathBuf::from("src/only_in_commit.rs");
    let mut app = build_app_with_range_diff(
        vec![commit_with_body("c1", "why this change was made")],
        vec![commit_only_file(&path, vec![one_line_hunk()])],
    );
    app.commit_list_cursor = 0;
    app.commit_selection_range = Some((0, 0));
    app.confirm_commit_selection()
        .expect("confirming one commit should load its diff");

    // when: the user writes a line comment on the commit message
    let saved = add_comment_to_session(
        &mut app.session,
        AddCommentRequest {
            target: CommentTarget::Line {
                path: commit_message_path("c1"),
                line: 3,
                side: LineSide::New,
            },
            content: "spell out why, not what".to_string(),
            comment_type: CommentType::None,
            author: "user".to_string(),
            commit_id: None,
        },
    );

    // then
    assert!(
        saved.is_ok(),
        "commenting on the commit message should succeed, got {:?}",
        saved.err()
    );
}

#[test]
fn mouse_wheel_moves_commit_picker_cursor_by_configured_lines() {
    let commits = (0..10).map(|i| normal_commit(&format!("c{i}"))).collect();
    let mut app = build_app(commits);
    app.commit_list_inner_area = Some(ratatui::layout::Rect::new(0, 0, 80, 20));
    app.commit_list_cursor = 0;
    let wheel = |app: &mut App, kind| {
        crate::handler::handle_mouse_event(
            app,
            crossterm::event::MouseEvent {
                kind,
                column: 5,
                row: 5,
                modifiers: crossterm::event::KeyModifiers::NONE,
            },
        );
    };

    wheel(&mut app, crossterm::event::MouseEventKind::ScrollDown);
    assert_eq!(app.commit_list_cursor, 3, "default is 3 per tick");

    app.mouse_scroll_lines = 1;
    wheel(&mut app, crossterm::event::MouseEventKind::ScrollDown);
    assert_eq!(app.commit_list_cursor, 4);
    wheel(&mut app, crossterm::event::MouseEventKind::ScrollUp);
    assert_eq!(app.commit_list_cursor, 3);
}

#[test]
fn enter_in_inline_selector_selects_only_cursor_commit() {
    use crate::handler::handle_commit_selector_action;
    use crate::input::Action;

    for (range, cursor) in [((0, 11), 4), ((2, 6), 4), ((2, 6), 9), ((4, 4), 4)] {
        let mut app = inline_selector_app(CommitOrder::Descending);
        app.focused_panel = FocusedPanel::CommitSelector;
        app.commit_selection_range = Some(range);
        app.commit_list_cursor = cursor;

        handle_commit_selector_action(&mut app, Action::Select);

        assert_eq!(app.commit_selection_range, Some((cursor, cursor)));
        assert_eq!(app.commit_list_cursor, cursor);
    }
}

#[test]
fn enter_in_inline_selector_selects_cursor_commit_when_none_selected() {
    use crate::handler::handle_commit_selector_action;
    use crate::input::Action;

    let mut app = inline_selector_app(CommitOrder::Descending);
    app.commit_selection_range = None;
    app.commit_list_cursor = 3;

    handle_commit_selector_action(&mut app, Action::Select);

    assert_eq!(app.commit_selection_range, Some((3, 3)));
}

#[test]
fn space_in_inline_selector_still_toggles_commit_selection() {
    use crate::handler::handle_commit_selector_action;
    use crate::input::Action;

    let mut app = inline_selector_app(CommitOrder::Descending);
    app.commit_selection_range = Some((2, 6));
    app.commit_list_cursor = 6;

    handle_commit_selector_action(&mut app, Action::ToggleExpand);

    assert_eq!(app.commit_selection_range, Some((2, 5)));
}

/// A commit subset hashes differently from the cumulative diff. Narrowing the
/// commit pane must not read that as the file changing and drop its mark.
#[test]
fn should_keep_a_file_reviewed_mark_when_narrowing_to_a_commit_with_a_different_hash() {
    let mut app = build_app(vec![normal_commit("c2"), normal_commit("c1")]);
    app.review_commits = app.commit_list.clone();
    let path = PathBuf::from("src/shared.rs");
    app.session.add_file(path.clone(), FileStatus::Modified, 7);
    app.session.get_file_mut(&path).unwrap().reviewed = true;
    let mut subset = commit_only_file(&path, Vec::new());
    subset.content_hash = 99;
    app.commit_diff_cache.insert((0, 0), vec![subset]);

    app.commit_selection_range = Some((0, 0));
    app.reload_inline_selection()
        .expect("reload should succeed");

    let review = app.session.files.get(&path).unwrap();
    assert!(review.reviewed, "narrowing must keep the reviewed mark");
    assert_eq!(review.content_hash, Some(7));
}

/// Widening back to the cached cumulative PR diff must not prune hunk marks
/// that only exist in a single commit's diff.
#[test]
fn should_keep_commit_only_hunk_marks_when_widening_to_the_cached_pr_diff() {
    let mut app = build_app(vec![normal_commit("c2"), normal_commit("c1")]);
    let path = PathBuf::from("src/shared.rs");
    let mut commit_file = commit_only_file(&path, vec![one_line_hunk()]);
    commit_file.content_hash = 99;
    let key = commit_file.hunk_review_keys().remove(0);
    app.session.add_file(path.clone(), FileStatus::Modified, 7);
    app.session
        .get_file_mut(&path)
        .unwrap()
        .reviewed_hunks
        .insert(key.clone());
    app.range_diff_files = Some(vec![commit_only_file(&path, Vec::new())]);

    app.apply_cached_full_pr_diff();

    assert!(
        app.session.files[&path].reviewed_hunks.contains(&key),
        "widening must keep hunk marks from individual commits"
    );
}

/// `r` pressed while narrowed to one commit marks that commit's diff of the
/// file, not the cumulative one. Widening back must neither show the
/// cumulative diff reviewed nor drop the narrowed mark, and the subset hash
/// must not overwrite the cumulative `content_hash`.
#[test]
fn should_scope_a_mark_made_while_narrowed_to_the_narrowed_diff() {
    let mut app = build_app(vec![normal_commit("c2"), normal_commit("c1")]);
    app.review_commits = app.commit_list.clone();
    app.diff_source = DiffSource::CommitRange(vec!["c1".into(), "c2".into()]);
    let path = PathBuf::from("src/shared.rs");
    let full = commit_only_file(&path, vec![one_line_hunk()]);
    app.session.add_diff_file(&full);
    app.range_diff_files = Some(vec![full]);
    let mut subset = commit_only_file(&path, vec![one_line_hunk()]);
    subset.content_hash = 99;
    app.commit_diff_cache.insert((0, 0), vec![subset]);
    let mut c1_diff = commit_only_file(&path, vec![one_line_hunk()]);
    c1_diff.content_hash = 98;
    app.commit_diff_cache.insert((1, 1), vec![c1_diff]);
    app.commit_selection_range = Some((0, 0));
    app.reload_inline_selection().unwrap();

    app.toggle_reviewed_for_file_idx(loaded_file_idx(&app, &path), true);
    assert!(
        app.session
            .is_diff_reviewed(&app.diff_files[loaded_file_idx(&app, &path)])
    );
    app.commit_selection_range = Some((0, 1));
    app.reload_inline_selection().unwrap();

    assert!(
        !app.session
            .is_diff_reviewed(&app.diff_files[loaded_file_idx(&app, &path)]),
        "a mark made while narrowed must not cover the cumulative diff"
    );
    assert!(!app.session.is_file_reviewed(&path));
    assert_eq!(app.session.files[&path].content_hash, Some(7));

    app.commit_selection_range = Some((0, 0));
    app.reload_inline_selection().unwrap();
    assert!(
        app.session
            .is_diff_reviewed(&app.diff_files[loaded_file_idx(&app, &path)]),
        "the narrowed mark must survive widening and narrowing again"
    );
}

#[test]
fn should_keep_wrap_preference_when_narrowing_the_commit_pane() {
    let path = PathBuf::from("src/only_in_commit.rs");
    let mut app = build_app(vec![normal_commit("c2"), normal_commit("c1")]);
    app.review_commits = app.commit_list.clone();
    app.commit_diff_cache
        .insert((0, 0), vec![commit_only_file(&path, Vec::new())]);
    app.diff_state.wrap_lines = true;

    app.commit_selection_range = Some((0, 0));
    app.reload_inline_selection()
        .expect("narrowing should load");

    assert!(app.diff_state.wrap_lines, "inline narrowing reset wrap");
}

fn two_commit_selector_app() -> App {
    build_app_with_range_diff(
        vec![normal_commit("c2"), normal_commit("c1")],
        vec![commit_only_file(
            &PathBuf::from("src/only_in_commit.rs"),
            vec![one_line_hunk()],
        )],
    )
}

#[test]
fn should_show_the_commit_pane_for_a_multi_commit_selection_by_default() {
    let mut app = two_commit_selector_app();
    app.commit_selection_range = Some((0, 1));

    app.confirm_commit_selection().unwrap();

    assert!(app.show_commit_selector);
    assert!(app.has_inline_commit_selector());
}

#[test]
fn should_keep_the_commit_pane_hidden_for_a_selector_review_when_show_commits_is_false() {
    // given `show_commits = false`
    let mut app = two_commit_selector_app();
    app.apply_show_commits_config(false);
    app.commit_selection_range = Some((0, 1));

    // when a multi-commit review opens from the selector
    app.confirm_commit_selection().unwrap();

    // then the pane stays hidden while `(` / `)` can still cycle commits
    assert!(!app.show_commit_selector);
    assert!(!app.has_inline_commit_selector());
    assert!(app.has_review_commits());
    assert_ne!(app.focused_panel, FocusedPanel::CommitSelector);
}

#[test]
fn should_let_the_user_reveal_the_commit_pane_without_changing_the_show_commits_preference() {
    let mut app = two_commit_selector_app();
    app.apply_show_commits_config(false);
    app.commit_selection_range = Some((0, 1));
    app.confirm_commit_selection().unwrap();

    // when the user toggles the pane on for this review
    app.toggle_commit_selector();

    // then it shows, and the configured preference is unchanged
    assert!(app.has_inline_commit_selector());
    assert!(!app.show_commits_on_open);
}

#[test]
fn should_hide_the_current_commit_pane_and_drop_its_focus_when_show_commits_is_false() {
    let mut app = build_app(vec![normal_commit("a"), normal_commit("b")]);
    app.show_commit_selector = true;
    app.focused_panel = FocusedPanel::CommitSelector;

    app.apply_show_commits_config(false);

    assert!(!app.show_commit_selector);
    assert_eq!(app.focused_panel, FocusedPanel::Diff);
}

fn esc_key() -> crossterm::event::KeyEvent {
    crossterm::event::KeyEvent::new(
        crossterm::event::KeyCode::Esc,
        crossterm::event::KeyModifiers::NONE,
    )
}

/// Esc in the inline commit selector returns focus to the diff. Normal mode
/// maps Esc to `ClearSearchHighlight` (#493), so the selector must treat that
/// action as its exit, and it still clears a visible search highlight.
#[test]
fn esc_in_inline_selector_returns_focus_to_diff() {
    let mut app = inline_selector_app(CommitOrder::Descending);
    app.focused_panel = FocusedPanel::CommitSelector;
    app.search_highlight_visible = true;

    let action = crate::handler::map_normal_path_key(&app, esc_key());
    crate::handler::dispatch_action(&mut app, action);

    assert_eq!(app.focused_panel, FocusedPanel::Diff);
    assert_eq!(app.commit_selection_range, Some((0, 11)));
    assert!(!app.search_highlight_visible);
}

/// Esc in the diff pane keeps clearing the search highlight and focus.
#[test]
fn esc_in_diff_pane_clears_search_highlight() {
    let mut app = inline_selector_app(CommitOrder::Descending);
    app.focused_panel = FocusedPanel::Diff;
    app.search_highlight_visible = true;

    let action = crate::handler::map_normal_path_key(&app, esc_key());
    crate::handler::dispatch_action(&mut app, action);

    assert!(!app.search_highlight_visible);
    assert_eq!(app.focused_panel, FocusedPanel::Diff);
}

#[test]
fn reload_inline_selection_does_not_serve_stale_cache_for_worktree_rows() {
    let dir = tempfile::tempdir().unwrap();
    let run = |args: &[&str]| {
        let status = std::process::Command::new("git")
            .args(args)
            .current_dir(dir.path())
            .env("GIT_AUTHOR_NAME", "test")
            .env("GIT_AUTHOR_EMAIL", "test@example.com")
            .env("GIT_COMMITTER_NAME", "test")
            .env("GIT_COMMITTER_EMAIL", "test@example.com")
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?} failed");
    };
    run(&["init", "-q"]);
    std::fs::write(dir.path().join("a.txt"), "base\n").unwrap();
    run(&["add", "a.txt"]);
    run(&["commit", "-qm", "init"]);

    let vcs = crate::vcs::git::GitBackend::discover_from(
        dir.path(),
        crate::vcs::git::GitBackendPreference::Libgit2,
        Default::default(),
    )
    .unwrap();
    let commits = vcs.get_recent_commits(0, 5).unwrap();
    let vcs_info = vcs.info().clone();
    let session = ReviewSession::new(
        vcs_info.root_path.clone(),
        vcs_info.head_commit.clone(),
        vcs_info.branch_name.clone(),
        SessionDiffSource::WorkingTree,
    );
    let mut app = App::build(
        Box::new(vcs),
        vcs_info,
        Theme::dark(),
        None,
        false,
        vec![],
        session,
        DiffSource::StagedUnstagedAndCommits(vec![commits[0].id.clone()]),
        InputMode::Normal,
        vec![],
        None,
        None,
    )
    .unwrap();
    app.review_commits = vec![
        App::unstaged_commit_entry(),
        App::staged_commit_entry(),
        commits[0].clone(),
    ];
    app.commit_list = app.review_commits.clone();

    // Select Staged row while nothing is staged -> empty diff.
    app.commit_selection_range = Some((1, 1));
    app.reload_inline_selection().unwrap();
    assert!(app.diff_files.is_empty());

    // Externally stage a change, then switch away and back to the Staged row.
    std::fs::write(dir.path().join("a.txt"), "staged change\n").unwrap();
    run(&["add", "a.txt"]);

    app.commit_selection_range = Some((1, 1));
    app.reload_inline_selection().unwrap();
    assert_eq!(
        app.diff_files.len(),
        1,
        "Staged row must reflect newly staged changes instead of stale cache"
    );
}

/// a -> b -> c, each touching my_file. Reviewing my_file with only `a`
/// selected must not mark b's different diff of my_file reviewed.
#[test]
fn should_not_carry_a_mark_made_on_one_commit_to_another_commits_diff() {
    let mut app = build_app(vec![
        normal_commit("c"),
        normal_commit("b"),
        normal_commit("a"),
    ]);
    app.review_commits = app.commit_list.clone();
    app.diff_source = DiffSource::CommitRange(vec!["a".into(), "b".into(), "c".into()]);
    let path = PathBuf::from("my_file.txt");
    let with_hash = |hash| DiffFile {
        content_hash: hash,
        ..commit_only_file(&path, vec![one_line_hunk()])
    };
    let full = with_hash(1);
    app.session.add_diff_file(&full);
    app.range_diff_files = Some(vec![full]);
    app.commit_diff_cache.insert((2, 2), vec![with_hash(10)]);
    app.commit_diff_cache.insert((1, 1), vec![with_hash(20)]);

    app.commit_selection_range = Some((2, 2));
    app.reload_inline_selection().unwrap();
    app.toggle_reviewed_for_file_idx(loaded_file_idx(&app, &path), true);

    app.commit_selection_range = Some((1, 1));
    app.reload_inline_selection().unwrap();

    assert!(
        !app.session
            .is_diff_reviewed(&app.diff_files[loaded_file_idx(&app, &path)]),
        "b's diff of my_file was never reviewed"
    );
    assert_eq!(app.reviewed_count(), 0);
}

/// A reload while narrowed refetches only the selected commit's diff. That
/// partial diff must not overwrite the whole-review `content_hash` or promote
/// the commit's mark into the whole-review `reviewed` flag.
#[test]
fn should_not_promote_a_narrowed_mark_when_reloading_while_narrowed() {
    let path = PathBuf::from("my_file.txt");
    let with_hash = |hash| DiffFile {
        content_hash: hash,
        ..commit_only_file(&path, vec![one_line_hunk()])
    };
    let mut app = build_app_with_range_diff(
        vec![normal_commit("c"), normal_commit("b"), normal_commit("a")],
        vec![with_hash(20)],
    );
    app.review_commits = app.commit_list.clone();
    app.diff_source = DiffSource::CommitRange(vec!["a".into(), "b".into(), "c".into()]);
    let full = with_hash(1);
    app.session.add_diff_file(&full);
    app.range_diff_files = Some(vec![full]);
    app.commit_diff_cache.insert((1, 1), vec![with_hash(20)]);
    // c and a change the file too, unreviewed: b's mark is not the whole review's.
    app.commit_diff_cache.insert((0, 0), vec![with_hash(30)]);
    app.commit_diff_cache.insert((2, 2), vec![with_hash(10)]);

    app.commit_selection_range = Some((1, 1));
    app.reload_inline_selection().unwrap();
    app.toggle_reviewed_for_file_idx(loaded_file_idx(&app, &path), true);
    assert_eq!(
        app.session.reviewed_count(),
        0,
        "test setup: a mark on one commit is not a whole-review mark"
    );

    app.reload_diff_files().unwrap();
    assert_eq!(
        app.session.files[&path].content_hash,
        Some(1),
        "a narrowed reload replaced the whole-review content hash"
    );
    assert!(
        !app.session.is_file_reviewed(&path),
        "a mark on one commit became the whole-review reviewed flag"
    );
    assert_eq!(
        app.session.reviewed_count(),
        0,
        "exit summary / review list would count the commit mark"
    );

    app.commit_selection_range = Some((0, 2));
    app.reload_inline_selection().unwrap();
    assert_eq!(
        app.reviewed_count(),
        0,
        "the whole-range diff was not reviewed"
    );
    assert_eq!(
        app.session.reviewed_count(),
        0,
        "exit summary / review list must agree with the UI"
    );
}

/// The reverse: a whole-range mark made before narrowing must survive a
/// reload of the narrowed view and count again after widening back.
#[test]
fn should_keep_a_whole_range_mark_through_a_narrowed_reload() {
    let path = PathBuf::from("my_file.txt");
    let with_hash = |hash| DiffFile {
        content_hash: hash,
        ..commit_only_file(&path, vec![one_line_hunk()])
    };
    let mut app = build_app_with_range_diff(
        vec![normal_commit("c"), normal_commit("b"), normal_commit("a")],
        vec![with_hash(20)],
    );
    app.review_commits = app.commit_list.clone();
    app.diff_source = DiffSource::CommitRange(vec!["a".into(), "b".into(), "c".into()]);
    let full = with_hash(1);
    app.session.add_diff_file(&full);
    app.range_diff_files = Some(vec![full]);
    app.commit_diff_cache.insert((1, 1), vec![with_hash(20)]);

    app.commit_selection_range = Some((0, 2));
    app.reload_inline_selection().unwrap();
    app.toggle_reviewed_for_file_idx(loaded_file_idx(&app, &path), true);
    assert_eq!(app.session.reviewed_count(), 1);

    app.commit_selection_range = Some((1, 1));
    app.reload_inline_selection().unwrap();
    app.reload_diff_files().unwrap();

    app.commit_selection_range = Some((0, 2));
    app.reload_inline_selection().unwrap();
    assert_eq!(
        app.reviewed_count(),
        1,
        "the whole-range mark disappeared from the UI"
    );
    assert_eq!(
        app.session.reviewed_count(),
        1,
        "exit summary / review list lost the whole-range mark"
    );
}

/// A narrowed reload fetches only the selected commit's hunks; hunk marks
/// made outside that view still belong to the wider review and must not be
/// pruned by it.
#[test]
fn should_keep_hunk_marks_outside_the_narrowed_view_on_reload() {
    let path = PathBuf::from("my_file.txt");
    let h1 = one_line_hunk();
    let mut h2 = one_line_hunk();
    h2.new_start = 50;
    h2.old_start = 50;
    h2.lines[0].new_lineno = Some(50);
    let full = DiffFile {
        content_hash: 1,
        ..commit_only_file(&path, vec![h1.clone(), h2.clone()])
    };
    let narrow = DiffFile {
        content_hash: 20,
        ..commit_only_file(&path, vec![h1])
    };
    let h2_key = full.hunk_review_key(1).unwrap();
    let mut app = build_app_with_range_diff(
        vec![normal_commit("c"), normal_commit("b"), normal_commit("a")],
        vec![narrow.clone()],
    );
    app.review_commits = app.commit_list.clone();
    app.diff_source = DiffSource::CommitRange(vec!["a".into(), "b".into(), "c".into()]);
    app.session.add_diff_file(&full);
    app.session
        .files
        .get_mut(&path)
        .unwrap()
        .toggle_hunk_reviewed(h2_key.clone());
    app.range_diff_files = Some(vec![full]);
    app.commit_diff_cache.insert((1, 1), vec![narrow]);

    app.commit_selection_range = Some((1, 1));
    app.reload_inline_selection().unwrap();
    app.reload_diff_files().unwrap();

    assert!(
        app.session.files[&path].reviewed_hunks.contains(&h2_key),
        "a narrowed reload pruned a hunk mark outside the narrowed view"
    );
}

/// `-r … --file` drafts are the same on-disk file in every commit selection,
/// so an edited draft must reconcile against the whole review on a narrowed
/// reload, unlike commit files whose narrowed diff is only a subset.
#[test]
fn should_reconcile_an_edited_draft_on_a_narrowed_reload() {
    let draft_path = PathBuf::from("notes.md");
    let draft_v1 = DiffFile {
        content_hash: 7,
        ..commit_only_file(&draft_path, vec![one_line_hunk()])
    };
    let draft_v2 = DiffFile {
        content_hash: 8,
        ..commit_only_file(&draft_path, vec![one_line_hunk()])
    };
    let range_file = DiffFile {
        content_hash: 20,
        ..commit_only_file(&PathBuf::from("my_file.txt"), vec![one_line_hunk()])
    };
    let commit_ids = vec!["a".to_string(), "b".to_string(), "c".to_string()];
    let mut app = build_app_with_range_diff_and_drafts(
        vec![normal_commit("c"), normal_commit("b"), normal_commit("a")],
        vec![range_file],
        vec![draft_v2.clone()],
    );
    app.review_commits = app.commit_list.clone();
    app.diff_source = DiffSource::CommitRange(commit_ids.clone());
    app.revision_review = Some(RevisionReview {
        range: ResolvedRevisionRange::from_owned_commit_ids(
            commit_ids,
            RevisionDiffTarget::CommitList,
        ),
        draft_paths: vec![draft_path.clone()],
        spec: None,
    });
    app.session.add_diff_file(&draft_v1);
    app.session
        .files
        .get_mut(&draft_path)
        .expect("draft registered")
        .mark_reviewed();
    assert!(app.session.is_file_reviewed(&draft_path));

    app.commit_selection_range = Some((1, 1));
    let (count, invalidated) = app.reload_diff_files().unwrap();

    assert_eq!(
        count, 3,
        "test setup: the narrowed range file, the commit message and the refreshed draft"
    );
    assert_eq!(
        invalidated, 1,
        "an edited draft must count as changed since last review"
    );
    let draft = &app.session.files[&draft_path];
    assert_eq!(
        draft.content_hash,
        Some(draft_v2.content_hash),
        "a narrowed reload kept the old draft content hash"
    );
    assert!(
        !draft.reviewed,
        "a narrowed reload kept the edited draft marked reviewed"
    );
}

#[test]
fn fresh_inline_diff_refreshes_line_counts_for_the_same_change_id() {
    use super::expand_gap_tests::{make_file_with_hunks, make_hunk};

    let file = make_file_with_hunks("modified.rs", vec![make_hunk(1, 4)]);
    let mut app = build_app(Vec::new());
    app.vcs_info.vcs_type = VcsType::Jujutsu;
    app.review_commits = vec![normal_commit("working-copy"), normal_commit("parent")];
    app.diff_source = DiffSource::CommitRange(vec!["parent".into(), "working-copy".into()]);
    app.commit_selection_range = Some((0, 1));
    app.diff_files = vec![file.clone()];
    let backend = |info, total_lines| {
        Box::new(DummyVcs {
            info,
            range_diff: vec![file.clone()],
            draft_diff: Vec::new(),
            total_lines,
            unstaged_diff: Vec::new(),
            unstaged_fetches: Default::default(),
        })
    };
    app.vcs = backend(app.vcs_info.clone(), 20);
    app.rebuild_annotations();
    assert_eq!(app.file_line_count_cache.get(&0), Some(&20));

    app.vcs = backend(app.vcs_info.clone(), 30);
    app.commit_selection_range = Some((0, 0));
    app.reload_inline_selection().unwrap();
    let idx = app
        .diff_files
        .iter()
        .position(|file| file.display_path() == Path::new("modified.rs"))
        .unwrap();
    assert_eq!(
        app.file_line_count_cache.get(&idx),
        Some(&30),
        "a fresh diff of an amended jj change must refresh its EOF line count"
    );

    app.vcs = backend(app.vcs_info.clone(), 40);
    app.reload_inline_selection().unwrap();
    assert_eq!(app.file_line_count_cache.get(&idx), Some(&30));
}

/// a -> b -> c. `file` maps each commit row (newest first: c, b, a) to the
/// hash of its diff of my_file.txt, `None` when the commit leaves it alone.
fn three_commit_app_with_file_diffs(file: [Option<u64>; 3]) -> (App, PathBuf) {
    let mut app = build_app(vec![
        normal_commit("c"),
        normal_commit("b"),
        normal_commit("a"),
    ]);
    app.review_commits = app.commit_list.clone();
    app.diff_source = DiffSource::CommitRange(vec!["a".into(), "b".into(), "c".into()]);
    let path = PathBuf::from("my_file.txt");
    let with_hash = |path: &Path, hash| DiffFile {
        content_hash: hash,
        ..commit_only_file(path, vec![one_line_hunk()])
    };
    let full = with_hash(&path, 1);
    app.session.add_diff_file(&full);
    app.range_diff_files = Some(vec![full]);
    for (row, hash) in file.into_iter().enumerate() {
        let files = match hash {
            Some(hash) => vec![with_hash(&path, hash)],
            None => vec![with_hash(Path::new("other.txt"), 99)],
        };
        app.commit_diff_cache.insert((row, row), files);
    }
    (app, path)
}

fn mark_on_commit(app: &mut App, row: usize, path: &Path) {
    app.commit_selection_range = Some((row, row));
    app.reload_inline_selection().unwrap();
    app.toggle_reviewed_for_file_idx(loaded_file_idx(app, path), true);
}

fn show_every_commit(app: &mut App) {
    app.commit_selection_range = Some((0, app.review_commits.len() - 1));
    app.reload_inline_selection().unwrap();
}

#[test]
fn should_review_a_file_in_total_once_each_of_its_commits_is_reviewed() {
    let (mut app, path) = three_commit_app_with_file_diffs([Some(30), Some(20), Some(10)]);

    for row in [2, 1, 0] {
        mark_on_commit(&mut app, row, &path);
    }

    assert!(
        app.session.is_file_reviewed(&path),
        "review list and the exit summary must count the file reviewed"
    );
    show_every_commit(&mut app);
    assert!(
        app.session
            .is_diff_reviewed(&app.diff_files[loaded_file_idx(&app, &path)])
    );
    assert_eq!(app.reviewed_count(), 1);
}

#[test]
fn should_review_a_file_in_total_from_only_the_commits_that_touch_it() {
    let (mut app, path) = three_commit_app_with_file_diffs([Some(30), None, Some(10)]);

    mark_on_commit(&mut app, 2, &path);
    assert!(
        !app.session.is_file_reviewed(&path),
        "c's change is still unreviewed"
    );
    mark_on_commit(&mut app, 0, &path);

    assert!(app.session.is_file_reviewed(&path));
}

#[test]
fn should_unreview_a_file_in_total_when_one_of_its_commits_is_unreviewed() {
    let (mut app, path) = three_commit_app_with_file_diffs([Some(30), Some(20), Some(10)]);
    for row in [2, 1, 0] {
        mark_on_commit(&mut app, row, &path);
    }

    mark_on_commit(&mut app, 1, &path);

    assert!(!app.session.is_file_reviewed(&path));
    show_every_commit(&mut app);
    assert!(
        !app.session
            .is_diff_reviewed(&app.diff_files[loaded_file_idx(&app, &path)])
    );
}

#[test]
fn should_show_a_file_partly_reviewed_when_some_selected_commits_review_it() {
    let (mut app, path) = three_commit_app_with_file_diffs([Some(30), Some(20), Some(10)]);
    mark_on_commit(&mut app, 2, &path);

    show_every_commit(&mut app);

    let file = &app.diff_files[loaded_file_idx(&app, &path)];
    assert!(app.is_diff_partly_reviewed(file));
    assert!(!app.session.is_diff_reviewed(file));
}

#[test]
fn should_not_show_a_file_partly_reviewed_outside_the_commits_that_review_it() {
    let (mut app, path) = three_commit_app_with_file_diffs([Some(30), Some(20), Some(10)]);
    mark_on_commit(&mut app, 2, &path);
    let c_and_b = DiffFile {
        content_hash: 50,
        ..commit_only_file(&path, vec![one_line_hunk()])
    };
    app.commit_diff_cache.insert((0, 1), vec![c_and_b]);

    app.commit_selection_range = Some((0, 1));
    app.reload_inline_selection().unwrap();
    let file = &app.diff_files[loaded_file_idx(&app, &path)];
    assert!(
        !app.is_diff_partly_reviewed(file),
        "a and its mark are not selected"
    );

    mark_on_commit(&mut app, 1, &path);
    mark_on_commit(&mut app, 0, &path);
    show_every_commit(&mut app);
    let file = &app.diff_files[loaded_file_idx(&app, &path)];
    assert!(
        !app.is_diff_partly_reviewed(file),
        "a file reviewed in total is not partly reviewed"
    );
}

/// A PR's whole-review mark is never built from its commits' marks, so
/// unmarking one commit's diff must leave it alone.
#[test]
fn should_keep_the_whole_pr_mark_when_a_commit_is_unmarked() {
    let (mut app, path) = three_commit_app_with_file_diffs([Some(30), Some(20), Some(10)]);
    app.diff_source = DiffSource::PullRequest(Box::new(PullRequestDiffSource {
        key: PrSessionKey::new(
            ForgeRepository::github("github.com", "agavra", "tuicr"),
            1030,
            "abcdef0123".to_string(),
        ),
        base_sha: "0000".to_string(),
        title: "test pr".to_string(),
        url: "https://github.com/agavra/tuicr/pull/1030".to_string(),
        head_ref_name: "feat".to_string(),
        base_ref_name: "main".to_string(),
        state: "OPEN".to_string(),
        closed: false,
        merged: false,
    }));
    show_every_commit(&mut app);
    app.toggle_reviewed_for_file_idx(loaded_file_idx(&app, &path), true);
    assert!(app.session.is_file_reviewed(&path));

    mark_on_commit(&mut app, 1, &path);
    mark_on_commit(&mut app, 1, &path);

    assert!(
        app.session.is_file_reviewed(&path),
        "unmarking one commit dropped the whole PR's mark"
    );
}

/// In `-r … -w`, the working tree's edits are part of the whole review's
/// diff: reviewing the file in each commit leaves them unseen.
#[test]
fn should_not_review_a_file_in_total_while_its_working_tree_edit_is_unreviewed() {
    let (mut app, path) = three_commit_app_with_file_diffs([None, Some(20), Some(10)]);
    app.review_commits[0] = App::unstaged_commit_entry();
    app.diff_source = DiffSource::StagedUnstagedAndCommits(vec!["a".into(), "b".into()]);
    app.commit_diff_cache.remove(&(0, 0));
    let unstaged = DiffFile {
        content_hash: 30,
        ..commit_only_file(&path, vec![one_line_hunk()])
    };
    app.vcs = Box::new(DummyVcs {
        info: app.vcs_info.clone(),
        range_diff: Vec::new(),
        draft_diff: Vec::new(),
        total_lines: 0,
        unstaged_diff: vec![unstaged],
        unstaged_fetches: Default::default(),
    });

    mark_on_commit(&mut app, 2, &path);
    mark_on_commit(&mut app, 1, &path);

    assert!(
        !app.session.is_file_reviewed(&path),
        "the commit marks reviewed the unseen working-tree edit"
    );
    mark_on_commit(&mut app, 0, &path);
    assert!(app.session.is_file_reviewed(&path));
}

fn set_unstaged_diff(app: &mut App, path: &Path, hash: u64) {
    app.vcs = Box::new(DummyVcs {
        info: app.vcs_info.clone(),
        range_diff: Vec::new(),
        draft_diff: Vec::new(),
        total_lines: 0,
        unstaged_diff: vec![DiffFile {
            content_hash: hash,
            ..commit_only_file(path, vec![one_line_hunk()])
        }],
        unstaged_fetches: Default::default(),
    });
}

/// A reload of the all-commits view keeps the working-tree rows that marks
/// need: the unstaged row's own mark still shows the file partly reviewed.
#[test]
fn should_keep_a_working_tree_row_mark_through_a_reload_of_every_commit() {
    let (mut app, path) = three_commit_app_with_file_diffs([None, Some(20), Some(10)]);
    app.review_commits[0] = App::unstaged_commit_entry();
    app.diff_source = DiffSource::StagedUnstagedAndCommits(vec!["a".into(), "b".into()]);
    app.commit_diff_cache.remove(&(0, 0));
    set_unstaged_diff(&mut app, &path, 30);
    mark_on_commit(&mut app, 0, &path);
    app.commit_selection_range = Some((0, 2));
    app.diff_files = app.range_diff_files.clone().unwrap();

    let shown = app.diff_files.clone();
    // What `:e` (`reload_diff_files` → `apply_diff_files`) runs.
    app.refresh_working_tree_rows(&shown, true);

    let file = &app.diff_files[loaded_file_idx(&app, &path)];
    assert!(
        app.is_diff_partly_reviewed(file),
        "the reload dropped the unstaged row's diff"
    );
}

/// `r` marks the working-tree diff on screen, not a newer one the working
/// tree has since moved to.
#[test]
fn should_not_mark_a_working_tree_edit_made_after_the_view_was_loaded() {
    let (mut app, path) = three_commit_app_with_file_diffs([None, Some(20), Some(10)]);
    app.review_commits[0] = App::unstaged_commit_entry();
    app.diff_source = DiffSource::StagedUnstagedAndCommits(vec!["a".into(), "b".into()]);
    app.commit_diff_cache.remove(&(0, 0));
    set_unstaged_diff(&mut app, &path, 30);
    app.commit_selection_range = Some((0, 0));
    app.reload_inline_selection().unwrap();

    set_unstaged_diff(&mut app, &path, 31);
    app.toggle_reviewed_for_file_idx(loaded_file_idx(&app, &path), true);

    let review = &app.session.files[&path];
    assert!(review.is_diff_reviewed(30));
    assert!(
        !review.is_diff_reviewed(31),
        "the edit made after the view was loaded got marked"
    );
}

/// a and b edit old.txt, c renames it to my_file.txt: a and b's edits are
/// part of my_file.txt's whole diff, under the name they had then.
#[test]
fn should_follow_a_file_through_a_rename_to_review_it_in_total() {
    let (mut app, path) = three_commit_app_with_file_diffs([Some(30), Some(20), Some(10)]);
    let old = PathBuf::from("old.txt");
    app.commit_diff_cache
        .get_mut(&(0, 0))
        .unwrap()
        .iter_mut()
        .for_each(|file| {
            file.status = FileStatus::Renamed;
            file.old_path = Some(old.clone());
        });
    for (row, hash) in [(1, 20), (2, 10)] {
        let edit = DiffFile {
            content_hash: hash,
            ..commit_only_file(&old, vec![one_line_hunk()])
        };
        app.commit_diff_cache.insert((row, row), vec![edit]);
    }

    mark_on_commit(&mut app, 0, &path);
    assert!(
        !app.session.is_file_reviewed(&path),
        "reviewing the rename alone reviewed the edits made before it"
    );
    show_every_commit(&mut app);
    let file = &app.diff_files[loaded_file_idx(&app, &path)];
    assert!(app.is_diff_partly_reviewed(file));

    mark_on_commit(&mut app, 1, &old);
    mark_on_commit(&mut app, 2, &old);
    assert!(app.session.is_file_reviewed(&path));
}

fn show_rows(app: &mut App, start: usize, end: usize) {
    app.commit_selection_range = Some((start, end));
    app.reload_inline_selection().unwrap();
}

fn shown_diff_reviewed(app: &App, path: &Path) -> bool {
    app.is_diff_reviewed(&app.diff_files[loaded_file_idx(app, path)])
}

/// a -> b -> c, c and b selected: their diff of the file is reviewed once
/// each of them is.
#[test]
fn should_review_a_diff_of_several_commits_once_each_of_them_is_reviewed() {
    let (mut app, path) = three_commit_app_with_file_diffs([Some(30), Some(20), Some(10)]);
    app.commit_diff_cache.insert(
        (0, 1),
        vec![DiffFile {
            content_hash: 50,
            ..commit_only_file(&path, vec![one_line_hunk()])
        }],
    );
    mark_on_commit(&mut app, 1, &path);

    show_rows(&mut app, 0, 1);
    let file = &app.diff_files[loaded_file_idx(&app, &path)];
    assert!(app.is_diff_partly_reviewed(file), "c is still unreviewed");

    mark_on_commit(&mut app, 0, &path);
    show_rows(&mut app, 0, 1);
    let file = &app.diff_files[loaded_file_idx(&app, &path)];
    assert!(
        app.is_diff_reviewed(file),
        "a diff reviewed in each of its commits shows unreviewed"
    );
    assert!(!app.is_diff_partly_reviewed(file));
}

fn three_commit_app_with_two_commit_diff(hash: u64) -> (App, PathBuf) {
    let (mut app, path) = three_commit_app_with_file_diffs([Some(30), Some(20), Some(10)]);
    app.commit_diff_cache.insert(
        (0, 1),
        vec![DiffFile {
            content_hash: hash,
            ..commit_only_file(&path, vec![one_line_hunk()])
        }],
    );
    (app, path)
}

/// A diff of several commits can hide a change one of them made and a later
/// one reverted, so marking it marks that diff only, not each commit's own.
#[test]
fn should_not_mark_each_commit_when_marking_a_diff_of_several() {
    let (mut app, path) = three_commit_app_with_two_commit_diff(50);
    show_rows(&mut app, 0, 1);
    app.toggle_reviewed_for_file_idx(loaded_file_idx(&app, &path), true);
    assert!(shown_diff_reviewed(&app, &path));

    for row in [0, 1] {
        show_rows(&mut app, row, row);
        assert!(
            !shown_diff_reviewed(&app, &path),
            "marking c and b marked row {row}'s own diff"
        );
    }
    show_rows(&mut app, 0, 1);
    assert!(
        shown_diff_reviewed(&app, &path),
        "the mark on c and b is gone"
    );
}

/// Unmarking a diff of several commits unmarks each of them, so neither it
/// nor the whole review reads back as reviewed while a keeps its mark.
#[test]
fn should_unmark_each_commit_when_unmarking_a_diff_of_several() {
    let (mut app, path) = three_commit_app_with_two_commit_diff(50);
    for row in [0, 1, 2] {
        mark_on_commit(&mut app, row, &path);
    }
    assert!(app.session.is_file_reviewed(&path));
    show_rows(&mut app, 0, 1);
    assert!(shown_diff_reviewed(&app, &path));

    app.toggle_reviewed_for_file_idx(loaded_file_idx(&app, &path), true);

    assert!(!shown_diff_reviewed(&app, &path));
    assert!(!app.session.is_file_reviewed(&path));
    for (row, reviewed) in [(0, false), (1, false), (2, true)] {
        show_rows(&mut app, row, row);
        assert_eq!(shown_diff_reviewed(&app, &path), reviewed, "row {row}");
    }
    show_rows(&mut app, 0, 1);
    assert!(!shown_diff_reviewed(&app, &path));
}

/// c edits my_file.txt, b renames old.txt to it, a edits old.txt.
fn three_commit_app_with_a_rename() -> (App, PathBuf, PathBuf) {
    let (mut app, path) = three_commit_app_with_file_diffs([Some(30), Some(20), Some(10)]);
    let old = PathBuf::from("old.txt");
    for file in app.commit_diff_cache.get_mut(&(1, 1)).unwrap() {
        file.status = FileStatus::Renamed;
        file.old_path = Some(old.clone());
    }
    app.commit_diff_cache.insert(
        (2, 2),
        vec![DiffFile {
            content_hash: 10,
            ..commit_only_file(&old, vec![one_line_hunk()])
        }],
    );
    app.commit_diff_cache.insert(
        (1, 2),
        vec![DiffFile {
            content_hash: 50,
            ..commit_only_file(&path, vec![one_line_hunk()])
        }],
    );
    (app, path, old)
}

/// Marking b and a together must not register old.txt as a reviewed file
/// of its own.
#[test]
fn should_not_count_a_file_by_its_old_name_when_marking_across_a_rename() {
    let (mut app, path, old) = three_commit_app_with_a_rename();

    show_rows(&mut app, 1, 2);
    app.toggle_reviewed_for_file_idx(loaded_file_idx(&app, &path), true);

    assert!(
        !app.session.files.contains_key(&old),
        "old.txt was registered as a file of its own"
    );
    assert_eq!(app.session.reviewed_count(), 0);
    show_rows(&mut app, 1, 2);
    assert!(
        shown_diff_reviewed(&app, &path),
        "the mark on b and a did not read back"
    );
}

/// a's own diff is marked, shown and toggled under old.txt only: marking b
/// and a together, then marking and unmarking a alone, leaves a unreviewed,
/// so the whole review stays unreviewed once c and b are marked.
#[test]
fn should_keep_a_commits_mark_under_the_name_it_shows() {
    let (mut app, path, old) = three_commit_app_with_a_rename();
    show_rows(&mut app, 1, 2);
    app.toggle_reviewed_for_file_idx(loaded_file_idx(&app, &path), true);

    show_rows(&mut app, 2, 2);
    assert!(!shown_diff_reviewed(&app, &old));
    mark_on_commit(&mut app, 2, &old);
    mark_on_commit(&mut app, 2, &old);
    mark_on_commit(&mut app, 1, &path);
    mark_on_commit(&mut app, 0, &path);

    assert!(
        app.session
            .files
            .values()
            .all(|review| !review.is_diff_reviewed(10)),
        "a's diff is still marked somewhere"
    );
    assert!(
        !app.session.is_file_reviewed(&path),
        "the whole review is reviewed while a is not"
    );
}

/// A diff of several commits shown reviewed from its commits' own marks
/// follows those marks however they change: `:clear` here.
#[test]
fn should_unreview_a_diff_of_several_commits_when_clear_drops_their_marks() {
    let (mut app, path) = three_commit_app_with_two_commit_diff(50);
    for row in [0, 1] {
        mark_on_commit(&mut app, row, &path);
    }
    show_rows(&mut app, 0, 1);
    assert!(shown_diff_reviewed(&app, &path));

    app.clear_comments(ClearScope::CommentsAndReviewed);

    assert!(
        !shown_diff_reviewed(&app, &path),
        "the diff still shows reviewed with no mark left"
    );
}

/// The same when another process unmarks a commit: the session poll merges
/// the change, then rebuilds the view.
#[test]
fn should_unreview_a_diff_of_several_commits_when_a_merged_change_unmarks_one() {
    let (mut app, path) = three_commit_app_with_two_commit_diff(50);
    for row in [0, 1] {
        mark_on_commit(&mut app, row, &path);
    }
    show_rows(&mut app, 0, 1);
    assert!(shown_diff_reviewed(&app, &path));

    app.session
        .get_file_mut(&path)
        .unwrap()
        .set_diff_reviewed(30, false);
    app.rebuild_annotations();

    assert!(
        !shown_diff_reviewed(&app, &path),
        "the diff still shows reviewed with c unmarked"
    );
}

/// A merged session bringing a file this one never registered, with only a
/// mark on it, counts as a change, which is what makes the session poll
/// rebuild the view.
#[test]
fn should_count_a_merged_file_holding_only_marks_as_a_change() {
    let (app, _) = three_commit_app_with_file_diffs([Some(30), Some(20), Some(10)]);
    let mut current = app.session.clone();
    let base = app.session.clone();
    let mut latest = app.session.clone();
    let old = DiffFile {
        content_hash: 10,
        ..commit_only_file(Path::new("old.txt"), vec![one_line_hunk()])
    };
    latest.add_diff_file(&old);
    latest
        .get_file_mut(&PathBuf::from("old.txt"))
        .unwrap()
        .set_diff_reviewed(10, true);

    let changed = App::merge_external_session_changes(&mut current, &base, &latest);

    assert!(changed > 0, "the merged mark does not count as a change");
}

/// A session saved with each commit's own mark but no whole-review mark, as
/// before marks added up, opens reviewed in total.
#[test]
fn should_review_a_file_in_total_on_open_when_each_commit_is_already_reviewed() {
    let (mut app, path) = three_commit_app_with_file_diffs([Some(30), Some(20), Some(10)]);
    let review = app.session.files.get_mut(&path).unwrap();
    review.reviewed_diffs.extend([30, 20, 10]);
    assert!(!app.session.is_file_reviewed(&path));

    show_every_commit(&mut app);

    assert!(
        app.session.is_file_reviewed(&path),
        "review list and the exit summary still count the file unreviewed"
    );
    let file = &app.diff_files[loaded_file_idx(&app, &path)];
    assert!(!app.is_diff_partly_reviewed(file));
}

/// Unmarking the whole review's diff unmarks each commit too, or opening the
/// review again would review it in total from them.
#[test]
fn should_unmark_each_commit_when_unmarking_the_whole_review() {
    let (mut app, path) = three_commit_app_with_file_diffs([Some(30), Some(20), Some(10)]);
    for row in [0, 1, 2] {
        mark_on_commit(&mut app, row, &path);
    }
    show_every_commit(&mut app);
    assert!(app.session.is_file_reviewed(&path));

    app.toggle_reviewed_for_file_idx(loaded_file_idx(&app, &path), true);
    show_every_commit(&mut app);

    assert!(
        !app.session.is_file_reviewed(&path),
        "the whole review is reviewed again from its commits"
    );
}

/// Unmarking the whole review only unmarks each commit when every commit
/// was marked, the one case the open would mark it again from: marking and
/// unmarking it in between keeps a partial review.
#[test]
fn should_keep_some_commits_marks_when_the_whole_review_is_marked_and_unmarked() {
    let (mut app, path) = three_commit_app_with_file_diffs([Some(30), Some(20), Some(10)]);
    for row in [0, 1] {
        mark_on_commit(&mut app, row, &path);
    }
    show_every_commit(&mut app);

    app.toggle_reviewed_for_file_idx(loaded_file_idx(&app, &path), true);
    app.toggle_reviewed_for_file_idx(loaded_file_idx(&app, &path), true);

    let review = &app.session.files[&path];
    assert!(
        review.is_diff_reviewed(30) && review.is_diff_reviewed(20),
        "marking and unmarking the whole review dropped c's and b's own marks"
    );
    let file = &app.diff_files[loaded_file_idx(&app, &path)];
    assert!(app.is_diff_partly_reviewed(file));
}

/// Moving between selections that leave the working-tree rows out fetches
/// them at most once, not on every move.
#[test]
fn should_not_refetch_working_tree_rows_for_selections_without_them() {
    let (mut app, path) = three_commit_app_with_file_diffs([None, Some(20), Some(10)]);
    app.review_commits[0] = App::unstaged_commit_entry();
    app.diff_source = DiffSource::StagedUnstagedAndCommits(vec!["a".into(), "b".into()]);
    app.commit_diff_cache.remove(&(0, 0));
    set_unstaged_diff(&mut app, &path, 30);
    mark_on_commit(&mut app, 1, &path);
    let fetches = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    app.vcs = Box::new(DummyVcs {
        info: app.vcs_info.clone(),
        range_diff: Vec::new(),
        draft_diff: Vec::new(),
        total_lines: 0,
        unstaged_diff: Vec::new(),
        unstaged_fetches: fetches.clone(),
    });

    for row in [2, 1, 2, 1] {
        show_rows(&mut app, row, row);
    }

    assert!(
        fetches.load(std::sync::atomic::Ordering::SeqCst) <= 1,
        "the unstaged row was fetched on every move: {fetches:?}"
    );
}

/// With no commit selected, a reload is a full one and installs a new whole
/// diff: the working-tree rows' older diffs must not outlive it, or their
/// marks would review the new edit in total unseen.
#[test]
fn should_drop_working_tree_rows_on_a_reload_with_no_commit_selected() {
    let (mut app, path) = three_commit_app_with_file_diffs([None, Some(20), Some(10)]);
    app.review_commits[0] = App::unstaged_commit_entry();
    app.diff_source = DiffSource::StagedUnstagedAndCommits(vec!["a".into(), "b".into()]);
    app.commit_diff_cache.remove(&(0, 0));
    set_unstaged_diff(&mut app, &path, 30);
    mark_on_commit(&mut app, 0, &path);
    app.commit_selection_range = None;

    let edited = DiffFile {
        content_hash: 2,
        ..commit_only_file(&path, vec![one_line_hunk()])
    };
    app.session.add_diff_file(&edited);
    app.refresh_working_tree_rows(std::slice::from_ref(&edited), true);

    assert!(
        !app.commit_diff_cache.contains_key(&(0, 0)),
        "the unstaged row kept its diff from before the reload"
    );
}

/// A diff-watch tick on a view of several rows carries the working-tree rows'
/// own diffs, read by the worker: applying it keeps them, so `◩` stays.
#[test]
fn should_keep_working_tree_rows_read_by_a_diff_watch_tick() {
    let (mut app, path) = three_commit_app_with_file_diffs([None, Some(20), Some(10)]);
    app.review_commits[0] = App::unstaged_commit_entry();
    app.diff_source = DiffSource::StagedUnstagedAndCommits(vec!["a".into(), "b".into()]);
    app.commit_diff_cache.remove(&(0, 0));
    set_unstaged_diff(&mut app, &path, 30);
    mark_on_commit(&mut app, 0, &path);
    app.commit_selection_range = Some((0, 2));
    app.diff_files = app.range_diff_files.clone().unwrap();
    let unstaged = app.commit_diff_cache[&(0, 0)].clone();

    let request = DiffWatchReloadRequest {
        diff_source: app.diff_source.clone(),
        commit_selection_range: app.commit_selection_range,
    };
    let other = commit_only_file(&PathBuf::from("other.txt"), vec![one_line_hunk()]);
    let mut files = app.diff_files.clone();
    files.push(other);
    let (tx, rx) = std::sync::mpsc::channel();
    tx.send(DiffWatchReloadEvent::Done {
        request: request.clone(),
        result: Ok(Some(files)),
        commits: None,
        change_status: None,
        working_tree_rows: vec![(0, unstaged)],
    })
    .unwrap();
    app.diff_watch_reload = Some(DiffWatchReload { request, rx });
    app.input_mode = InputMode::Normal;
    assert!(
        app.poll_diff_watch_changes(),
        "test setup: the tick was not applied"
    );

    let file = &app.diff_files[loaded_file_idx(&app, &path)];
    assert!(
        app.is_diff_partly_reviewed(file),
        "a diff-watch tick dropped the unstaged row's diff"
    );
}

/// `-r … -w` on every row, with the unstaged row's own diff marked (hash 30).
fn working_tree_app_on_every_row() -> (App, PathBuf) {
    let (mut app, path) = three_commit_app_with_file_diffs([None, Some(20), Some(10)]);
    app.review_commits[0] = App::unstaged_commit_entry();
    app.diff_source = DiffSource::StagedUnstagedAndCommits(vec!["a".into(), "b".into()]);
    app.commit_diff_cache.remove(&(0, 0));
    set_unstaged_diff(&mut app, &path, 30);
    mark_on_commit(&mut app, 0, &path);
    app.commit_selection_range = Some((0, 2));
    app.diff_files = app.range_diff_files.clone().unwrap();
    app.input_mode = InputMode::Normal;
    (app, path)
}

fn deliver_watch_tick(
    app: &mut App,
    result: std::result::Result<Option<Vec<DiffFile>>, String>,
    change_status: Option<VcsChangeStatus>,
    working_tree_rows: Vec<(usize, Vec<DiffFile>)>,
) -> bool {
    let request = DiffWatchReloadRequest {
        diff_source: app.diff_source.clone(),
        commit_selection_range: app.commit_selection_range,
    };
    let (tx, rx) = std::sync::mpsc::channel();
    tx.send(DiffWatchReloadEvent::Done {
        request: request.clone(),
        result,
        commits: None,
        change_status,
        working_tree_rows,
    })
    .unwrap();
    app.diff_watch_reload = Some(DiffWatchReload { request, rx });
    app.poll_diff_watch_changes()
}

/// Staging moves an edit between the working-tree rows and leaves their
/// combined diff alone, so the tick reports no change: the rows it read
/// still replace the old ones.
#[test]
fn should_take_working_tree_rows_from_a_tick_whose_diff_is_unchanged() {
    let (mut app, path) = working_tree_app_on_every_row();
    let moved = DiffFile {
        content_hash: 31,
        ..commit_only_file(&path, vec![one_line_hunk()])
    };

    deliver_watch_tick(&mut app, Ok(None), None, vec![(0, vec![moved])]);

    let file = &app.diff_files[loaded_file_idx(&app, &path)];
    assert!(
        !app.is_diff_partly_reviewed(file),
        "the unstaged row kept its old, marked diff"
    );
}

/// A side emptying or filling only redraws the pane: the rows read for the
/// tick still name the same entries and are kept.
#[test]
fn should_keep_working_tree_rows_when_only_a_side_empties() {
    let (mut app, path) = working_tree_app_on_every_row();
    let unstaged = app.commit_diff_cache[&(0, 0)].clone();
    let mut files = app.diff_files.clone();
    files.push(commit_only_file(
        &PathBuf::from("other.txt"),
        vec![one_line_hunk()],
    ));

    let ids =
        |app: &App| -> Vec<String> { app.review_commits.iter().map(|c| c.id.clone()).collect() };
    let rows = ids(&app);

    // The staged side is known empty now; the unstaged row stays.
    deliver_watch_tick(
        &mut app,
        Ok(Some(files)),
        Some(VcsChangeStatus {
            staged: false,
            unstaged: true,
        }),
        vec![(0, unstaged)],
    );
    assert_eq!(ids(&app), rows, "test setup: the pane was renumbered");

    let file = &app.diff_files[loaded_file_idx(&app, &path)];
    assert!(
        app.is_diff_partly_reviewed(file),
        "a side emptying dropped the rows read for the tick"
    );
}

/// A watch tick spawned before a reload compared its diff with the screen as
/// it was then: once the reload installs a newer one, its answer (and the
/// working-tree rows it read) must not land on top.
#[test]
fn should_drop_an_in_flight_watch_tick_when_a_selection_reloads() {
    let (mut app, path) = working_tree_app_on_every_row();
    let stale = DiffFile {
        content_hash: 31,
        ..commit_only_file(&path, vec![one_line_hunk()])
    };
    let request = DiffWatchReloadRequest {
        diff_source: app.diff_source.clone(),
        commit_selection_range: Some((1, 1)),
    };
    let (tx, rx) = std::sync::mpsc::channel();
    tx.send(DiffWatchReloadEvent::Done {
        request: request.clone(),
        result: Ok(None),
        commits: None,
        change_status: None,
        working_tree_rows: vec![(0, vec![stale])],
    })
    .unwrap();
    app.diff_watch_reload = Some(DiffWatchReload { request, rx });

    show_rows(&mut app, 1, 1);
    app.poll_diff_watch_changes();

    assert_eq!(
        app.commit_diff_cache[&(0, 0)][0].content_hash,
        30,
        "an older watch tick replaced the unstaged row's diff"
    );
}

/// A tick that rebuilt the commit pane under new row numbers drops the
/// working-tree rows it read for the old ones, rather than filing them under
/// whatever entry now has that number.
#[test]
fn should_drop_working_tree_rows_read_before_the_pane_was_renumbered() {
    let (mut app, _) = working_tree_app_on_every_row();
    let unstaged = app.commit_diff_cache[&(0, 0)].clone();
    let mut files = app.diff_files.clone();
    files.push(commit_only_file(
        &PathBuf::from("other.txt"),
        vec![one_line_hunk()],
    ));
    let ids =
        |app: &App| -> Vec<String> { app.review_commits.iter().map(|c| c.id.clone()).collect() };
    let rows = ids(&app);

    // Both sides known empty: the unstaged row goes and the commits move up.
    deliver_watch_tick(
        &mut app,
        Ok(Some(files)),
        Some(VcsChangeStatus::default()),
        vec![(0, unstaged)],
    );
    assert_ne!(ids(&app), rows, "test setup: the pane was not renumbered");

    assert!(
        app.commit_diff_cache
            .get(&(0, 0))
            .is_none_or(|files| files.iter().all(|file| file.content_hash != 30)),
        "the unstaged row's diff was filed under the commit now on row 0"
    );
}

/// `:e` likewise: a tick in flight stays tracked, so no second worker starts
/// beside it, but its answer is discarded when it lands.
#[test]
fn should_discard_an_in_flight_watch_tick_after_a_manual_reload() {
    let path = PathBuf::from("my_file.txt");
    let file = DiffFile {
        content_hash: 1,
        ..commit_only_file(&path, vec![one_line_hunk()])
    };
    let mut app =
        build_app_with_range_diff(vec![normal_commit("b"), normal_commit("a")], vec![file]);
    app.review_commits = app.commit_list.clone();
    app.diff_source = DiffSource::CommitRange(vec!["a".into(), "b".into()]);
    app.commit_selection_range = Some((0, 1));
    app.input_mode = InputMode::Normal;
    let stale = DiffFile {
        content_hash: 99,
        ..commit_only_file(&path, vec![one_line_hunk()])
    };
    let request = DiffWatchReloadRequest {
        diff_source: app.diff_source.clone(),
        commit_selection_range: app.commit_selection_range,
    };
    let (tx, rx) = std::sync::mpsc::channel();
    tx.send(DiffWatchReloadEvent::Done {
        request: request.clone(),
        result: Ok(Some(vec![stale])),
        commits: None,
        change_status: None,
        working_tree_rows: Vec::new(),
    })
    .unwrap();
    app.diff_watch_reload = Some(DiffWatchReload { request, rx });

    app.reload_diff_files().unwrap();
    assert!(
        app.diff_watch_reload.is_some(),
        "the tick in flight is no longer tracked: a second worker could start"
    );
    app.poll_diff_watch_changes();

    assert_eq!(
        app.diff_files[loaded_file_idx(&app, &path)].content_hash,
        1,
        "the older tick's diff replaced the reload's"
    );
}
