use crate::app::*;
use crate::model::{DiffFile, DiffHunk, DiffLine, FileStatus, LineOrigin};
use crate::vcs::traits::{VcsBackend, VcsInfo, VcsType};
use std::fs;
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

fn hunk(start: u32, count: u32) -> DiffHunk {
    let lines = (0..count)
        .map(|i| DiffLine {
            origin: LineOrigin::Context,
            content: format!("line {}", start + i),
            old_lineno: Some(start + i),
            new_lineno: Some(start + i),
            raw_content: None,
            highlighted_spans: None,
            stage: None,
        })
        .collect();
    DiffHunk {
        header: format!("@@ -{start},{count} +{start},{count} @@"),
        lines,
        old_start: start,
        old_count: count,
        new_start: start,
        new_count: count,
    }
}

fn file(path: &str, hunks: Vec<DiffHunk>) -> DiffFile {
    let content_hash = DiffFile::compute_content_hash(&hunks);
    DiffFile {
        is_unavailable: false,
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

fn app_with(files: Vec<DiffFile>) -> App {
    app_with_root(PathBuf::from("/tmp"), files)
}

fn app_with_root(root_path: PathBuf, files: Vec<DiffFile>) -> App {
    let vcs_info = VcsInfo {
        root_path,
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
    App::build(
        Box::new(StubVcs(vcs_info.clone())),
        vcs_info,
        crate::theme::Theme::dark(),
        None,
        false,
        files,
        session,
        DiffSource::WorkingTree,
        InputMode::Normal,
        Vec::new(),
        None,
        None,
    )
    .expect("build app")
}

#[test]
fn collapsing_selected_directory_keeps_tree_selection() {
    let mut app = app_with(vec![
        file("README.md", vec![hunk(1, 1)]),
        file("src/app.rs", vec![hunk(1, 1)]),
        file("src/main.rs", vec![hunk(1, 1)]),
    ]);
    app.expand_all_dirs();

    let tree_idx = app
        .build_visible_items()
        .iter()
        .position(|item| {
            matches!(
                item,
                FileTreeItem::Directory { path, .. } if path == "src"
            )
        })
        .expect("src directory");
    app.file_list_state.select(tree_idx);

    app.toggle_directory("src");

    assert_eq!(app.file_list_state.selected(), tree_idx);
    assert!(matches!(
        app.get_selected_tree_item(),
        Some(FileTreeItem::Directory { path, .. }) if path == "src"
    ));
}

#[test]
fn editor_target_uses_selected_file_list_row() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("main.rs");
    fs::write(&path, "fn main() {}\n").expect("write file");

    let mut app = app_with_root(
        dir.path().to_path_buf(),
        vec![file("main.rs", vec![hunk(1, 1)])],
    );
    app.focused_panel = FocusedPanel::FileList;
    app.queue_editor_for_focused_item();

    let target = app.take_pending_editor_target().expect("editor target");
    assert_eq!(target.path, path);
    assert_eq!(target.line, None);
}

#[test]
fn edit_command_uses_selected_file_list_row() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("main.rs");
    fs::write(&path, "fn main() {}\n").expect("write file");

    let mut app = app_with_root(
        dir.path().to_path_buf(),
        vec![file("main.rs", vec![hunk(1, 1)])],
    );
    app.focused_panel = FocusedPanel::FileList;
    app.enter_command_mode();
    app.command_buffer = "edit".to_string();

    crate::handler::handle_command_action(&mut app, crate::input::Action::SubmitInput);

    let target = app.take_pending_editor_target().expect("editor target");
    assert_eq!(target.path, path);
    assert_eq!(target.line, None);
    assert_eq!(app.input_mode, InputMode::Normal);
}

#[test]
fn editor_target_uses_diff_cursor_line() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("main.rs");
    fs::write(&path, "line 1\nline 2\nline 3\n").expect("write file");

    let mut app = app_with_root(
        dir.path().to_path_buf(),
        vec![file("main.rs", vec![hunk(1, 3)])],
    );
    app.focused_panel = FocusedPanel::Diff;
    app.diff_state.cursor_line = app
        .line_annotations
        .iter()
        .position(|annotation| {
            matches!(
                annotation,
                AnnotatedLine::DiffLine {
                    new_lineno: Some(2),
                    ..
                }
            )
        })
        .expect("diff line annotation");
    app.queue_editor_for_focused_item();

    let target = app.take_pending_editor_target().expect("editor target");
    assert_eq!(target.path, path);
    assert_eq!(target.line, Some(2));
}

#[test]
fn editor_target_warns_for_missing_local_file() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut app = app_with_root(
        dir.path().to_path_buf(),
        vec![file("missing.rs", vec![hunk(1, 1)])],
    );
    app.focused_panel = FocusedPanel::Diff;

    app.queue_editor_for_focused_item();

    assert!(app.take_pending_editor_target().is_none());
    assert!(
        app.message
            .as_ref()
            .expect("warning")
            .content
            .contains("file does not exist")
    );
}

/// Content the fake backend serves for a revision.
///
/// Echoing the SHA back lets a test assert *which* revision (and therefore
/// which diff side) the editor target was resolved against.
fn revision_content(sha: &str) -> String {
    format!("content at {sha}\n")
}

struct FakeForgeBackend {
    local_checkout: Option<PathBuf>,
    /// When set, `fetch_file_content` fails with this message instead of
    /// serving `revision_content`.
    error: Option<String>,
}

impl FakeForgeBackend {
    fn serving(local_checkout: Option<PathBuf>) -> Self {
        Self {
            local_checkout,
            error: None,
        }
    }

    fn failing(message: &str) -> Self {
        Self {
            local_checkout: None,
            error: Some(message.to_string()),
        }
    }
}

impl crate::forge::traits::ForgeBackend for FakeForgeBackend {
    fn list_pull_requests(
        &self,
        _query: crate::forge::traits::PullRequestListQuery,
    ) -> crate::error::Result<crate::forge::traits::PagedPullRequests> {
        unimplemented!()
    }
    fn get_pull_request(
        &self,
        _target: crate::forge::traits::PullRequestTarget,
    ) -> crate::error::Result<crate::forge::traits::PullRequestDetails> {
        unimplemented!()
    }
    fn get_pull_request_diff(
        &self,
        _pr: &crate::forge::traits::PullRequestDetails,
    ) -> crate::error::Result<Vec<crate::model::FilePatch>> {
        unimplemented!()
    }
    fn fetch_file_lines(
        &self,
        _request: crate::forge::traits::ForgeFileLinesRequest,
    ) -> crate::error::Result<Vec<DiffLine>> {
        unimplemented!()
    }
    fn list_review_threads(
        &self,
        _pr: &crate::forge::traits::PullRequestDetails,
    ) -> crate::error::Result<Vec<crate::forge::remote_comments::RemoteReviewThread>> {
        unimplemented!()
    }
    fn list_pull_request_commits(
        &self,
        _pr: &crate::forge::traits::PullRequestDetails,
    ) -> crate::error::Result<Vec<crate::forge::traits::PullRequestCommit>> {
        unimplemented!()
    }
    fn get_pull_request_commit_range_diff(
        &self,
        _pr: &crate::forge::traits::PullRequestDetails,
        _start_sha: &str,
        _end_sha: &str,
    ) -> crate::error::Result<Vec<crate::model::FilePatch>> {
        unimplemented!()
    }
    fn create_review(
        &self,
        _pr: &crate::forge::traits::PullRequestDetails,
        _request: crate::forge::traits::CreateReviewRequest<'_>,
    ) -> crate::error::Result<crate::forge::traits::GhCreateReviewResponse> {
        unimplemented!()
    }
    fn fetch_file_content(
        &self,
        request: crate::forge::traits::ForgeFileLinesRequest,
    ) -> crate::error::Result<String> {
        match &self.error {
            Some(message) => Err(crate::error::TuicrError::Forge(message.clone())),
            None => Ok(revision_content(request.sha())),
        }
    }
    fn local_checkout_path(&self) -> Option<PathBuf> {
        self.local_checkout.clone()
    }
}

/// PR review app over `files`, with a synthetic root as PR mode really has.
///
/// These cases deliberately stop short of writing a revision snapshot — that
/// would land in the real temp dir and outlive the run — so
/// `editor_target::materialize` and friends are covered by their own unit tests
/// instead.
fn pr_app(backend: FakeForgeBackend, files: Vec<DiffFile>) -> (App, String, String) {
    let head_sha = "1a2b3c4d5e6f7a8b".to_string();
    let base_sha = "9f8e7d6c5b4a3928".to_string();
    let mut app = app_with_root(PathBuf::from("forge:github.com/agavra/tuicr"), files);
    app.diff_source = DiffSource::PullRequest(Box::new(PullRequestDiffSource {
        key: crate::forge::traits::PrSessionKey::new(
            crate::forge::traits::ForgeRepository::github("github.com", "agavra", "tuicr"),
            7,
            head_sha.clone(),
        ),
        base_sha: base_sha.clone(),
        title: "a pull request".to_string(),
        url: "https://github.com/agavra/tuicr/pull/7".to_string(),
        head_ref_name: "feature".to_string(),
        base_ref_name: "main".to_string(),
        state: "OPEN".to_string(),
        closed: false,
        merged: false,
    }));
    app.forge_backend = Some(Box::new(backend));
    app.focused_panel = FocusedPanel::FileList;
    (app, head_sha, base_sha)
}

#[test]
fn pr_editor_target_prefers_a_worktree_copy_of_the_pr_revision() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("main.rs");

    let (mut app, head_sha, _) = pr_app(
        FakeForgeBackend::serving(Some(dir.path().to_path_buf())),
        vec![file("main.rs", vec![hunk(1, 1)])],
    );
    // The checkout holds exactly the reviewed content, so the editor should get
    // the real file — the only copy edits can land in.
    fs::write(&path, revision_content(&head_sha)).expect("write file");

    app.queue_editor_for_focused_item();

    let target = app.take_pending_editor_target().expect("editor target");
    assert_eq!(target.path, path);
    assert_eq!(target.label, "main.rs");
}

/// Narrowed to one commit, the diff and its line numbers belong to that
/// commit's comparison: its files open at its head, its deletions at its base.
#[test]
fn pr_editor_target_opens_the_revision_of_a_narrowed_diff() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut deleted = file("main.rs", vec![hunk(1, 1)]);
    deleted.status = FileStatus::Deleted;
    deleted.old_path = deleted.new_path.take();
    for (diff_file, sha) in [
        (file("main.rs", vec![hunk(1, 1)]), "narrow-head"),
        (deleted, "narrow-base"),
    ] {
        let path = dir.path().join("main.rs");
        let (mut app, ..) = pr_app(
            FakeForgeBackend::serving(Some(dir.path().to_path_buf())),
            vec![diff_file],
        );
        app.applied_pr_context = Some(("narrow-base".to_string(), "narrow-head".to_string()));
        // The worktree copy is handed over only when it holds the revision asked for.
        fs::write(&path, revision_content(sha)).expect("write file");

        app.queue_editor_for_focused_item();

        let target = app.take_pending_editor_target().expect("editor target");
        assert_eq!(target.path, path, "expected the content at {sha}");
    }
}

/// A file the PR deletes only exists at the base, so its snapshot must live in
/// the directory named for the base SHA, not the head SHA.
#[test]
fn pr_editor_target_snapshots_a_deleted_file_under_the_base_sha() {
    let base = tempfile::tempdir().expect("tempdir");
    crate::app::editor_target::TEST_BASE.with(|b| *b.borrow_mut() = Some(base.path().join("s")));
    let mut deleted = file("gone.rs", vec![hunk(1, 1)]);
    deleted.status = FileStatus::Deleted;
    deleted.old_path = deleted.new_path.take();
    let (mut app, head_sha, base_sha) = pr_app(FakeForgeBackend::serving(None), vec![deleted]);

    app.queue_editor_for_focused_item();
    crate::app::editor_target::TEST_BASE.with(|b| *b.borrow_mut() = None);

    let target = app.take_pending_editor_target().expect("editor target");
    let path = target.path.display().to_string();
    assert!(path.contains(&base_sha), "{path}");
    assert!(!path.contains(&head_sha), "{path}");
    assert_eq!(
        fs::read_to_string(&target.path).unwrap(),
        revision_content(&base_sha)
    );
}

#[test]
fn pr_editor_target_warns_when_a_binary_file_is_not_in_the_checkout() {
    let mut binary = file("logo.png", vec![hunk(1, 1)]);
    binary.is_binary = true;
    let (mut app, _, _) = pr_app(FakeForgeBackend::serving(None), vec![binary]);

    app.queue_editor_for_focused_item();

    assert!(app.take_pending_editor_target().is_none());
    assert!(
        app.message
            .as_ref()
            .expect("warning")
            .content
            .contains("binary file"),
        "{:?}",
        app.message
    );
}

#[test]
fn pr_editor_target_warns_with_the_forge_error() {
    let (mut app, _, _) = pr_app(
        FakeForgeBackend::failing("HTTP 404: no such path"),
        vec![file("main.rs", vec![hunk(1, 1)])],
    );

    app.queue_editor_for_focused_item();

    assert!(app.take_pending_editor_target().is_none());
    assert!(
        app.message
            .as_ref()
            .expect("warning")
            .content
            .contains("HTTP 404: no such path"),
        "{:?}",
        app.message
    );
}

#[test]
fn editor_target_warns_when_a_synthetic_root_has_no_checkout() {
    // Not PR mode: nothing can resolve the synthetic root to a directory.
    let mut app = app_with_root(
        PathBuf::from("forge:github.com/agavra/tuicr"),
        vec![file("main.rs", vec![hunk(1, 1)])],
    );
    app.focused_panel = FocusedPanel::FileList;

    app.queue_editor_for_focused_item();

    assert!(app.take_pending_editor_target().is_none());
    assert!(
        app.message
            .as_ref()
            .expect("warning")
            .content
            .contains("no local checkout")
    );
}

#[test]
fn toggle_preserves_file_position() {
    let files = vec![
        file("a.rs", vec![hunk(1, 3)]),
        file("b.rs", vec![hunk(1, 3)]),
        file("c.rs", vec![hunk(1, 3)]),
    ];
    let mut app = app_with(files);
    app.diff_state.current_file_idx = 1;
    let expected_multi = app.calculate_file_scroll_offset(1);
    app.diff_state.scroll_offset = expected_multi;

    app.toggle_single_file_view();
    assert!(app.is_single_file_view);
    let expected_single = app.calculate_file_scroll_offset(1);
    assert_eq!(app.diff_state.scroll_offset, expected_single);
    assert_eq!(app.diff_state.cursor_line, expected_single);

    app.toggle_single_file_view();
    assert!(!app.is_single_file_view);
    let expected_back = app.calculate_file_scroll_offset(1);
    assert_eq!(app.diff_state.scroll_offset, expected_back);
    assert_eq!(app.diff_state.cursor_line, expected_back);
}

#[test]
fn cursor_down_stops_at_last_line_without_keyboard_enhancement() {
    // Without kitty keyboard reporting, a held j arrives as a stream of
    // Press events with no Release, so it can't be told from a second
    // press. j must stop on the last line instead of walking.
    let files = vec![
        file("a.rs", vec![hunk(1, 3)]),
        file("b.rs", vec![hunk(1, 3)]),
    ];
    let mut app = app_with(files);
    assert!(!app.supports_keyboard_enhancement);
    app.toggle_single_file_view();
    app.diff_state.cursor_line = app.max_cursor_line();
    let max_a = app.max_cursor_line();

    for _ in 0..10 {
        app.cursor_down(1);
    }
    app.cursor_down(10);
    assert_eq!(app.diff_state.current_file_idx, 0);
    assert_eq!(app.diff_state.cursor_line, max_a);
    assert!(!app.primed_walk_next);
}

#[test]
fn cursor_up_stops_at_first_line_without_keyboard_enhancement() {
    let files = vec![
        file("a.rs", vec![hunk(1, 3)]),
        file("b.rs", vec![hunk(1, 3)]),
    ];
    let mut app = app_with(files);
    assert!(!app.supports_keyboard_enhancement);
    app.jump_to_file(1);
    app.toggle_single_file_view();
    let file_top = app.diff_state.cursor_line;
    assert_eq!(file_top, 0);

    for _ in 0..10 {
        app.cursor_up(1);
    }
    app.cursor_up(10);
    assert_eq!(app.diff_state.current_file_idx, 1);
    assert_eq!(app.diff_state.cursor_line, file_top);
    assert!(!app.primed_walk_prev);
}

#[test]
fn next_and_prev_file_switch_files_without_keyboard_enhancement() {
    let files = vec![
        file("a.rs", vec![hunk(1, 3)]),
        file("b.rs", vec![hunk(1, 3)]),
    ];
    let mut app = app_with(files);
    assert!(!app.supports_keyboard_enhancement);
    app.toggle_single_file_view();
    app.jump_to_file(0);
    app.diff_state.cursor_line = app.max_cursor_line();
    app.cursor_down(1);
    assert_eq!(app.diff_state.current_file_idx, 0);

    // `}` moves on from the edge where j stopped, and `{` comes back.
    app.next_file();
    assert_eq!(app.diff_state.current_file_idx, 1);
    assert_eq!(
        app.diff_state.cursor_line,
        app.calculate_file_scroll_offset(1)
    );

    app.cursor_up(1);
    assert_eq!(app.diff_state.current_file_idx, 1);

    app.prev_file();
    assert_eq!(app.diff_state.current_file_idx, 0);
}

#[test]
fn release_then_press_walks_up_when_keyboard_enhancement_supported() {
    let files = vec![
        file("a.rs", vec![hunk(1, 3)]),
        file("b.rs", vec![hunk(1, 3)]),
    ];
    let mut app = app_with(files);
    app.supports_keyboard_enhancement = true;
    app.is_single_file_view = true;
    app.diff_state.current_file_idx = 1;
    let file_top = app.calculate_file_scroll_offset(1);
    app.diff_state.cursor_line = file_top;

    // First press at file top arms primed_walk_prev and stays.
    app.cursor_up(1);
    assert_eq!(app.diff_state.current_file_idx, 1);
    assert_eq!(app.diff_state.cursor_line, file_top);
    assert!(app.primed_walk_prev);

    // Held k (no release) keeps the cursor parked.
    app.cursor_up(1);
    assert_eq!(app.diff_state.current_file_idx, 1);
    assert_eq!(app.diff_state.cursor_line, file_top);

    // After an Up-Release, the next press walks to the previous file.
    app.up_released_since_arm = true;
    app.cursor_up(1);
    assert_eq!(app.diff_state.current_file_idx, 0);
    assert!(!app.primed_walk_prev);
    assert!(!app.up_released_since_arm);
}

#[test]
fn primed_walk_clears_on_non_overflow_cursor_move() {
    let files = vec![
        file("a.rs", vec![hunk(1, 5)]),
        file("b.rs", vec![hunk(1, 5)]),
    ];
    let mut app = app_with(files);
    app.supports_keyboard_enhancement = true;
    app.is_single_file_view = true;
    app.diff_state.current_file_idx = 0;
    app.diff_state.cursor_line = app.max_cursor_line();
    app.cursor_down(1); // arms
    assert!(app.primed_walk_next);

    // A non-overflow move (cursor up within file) clears the next prime.
    app.cursor_up(1);
    assert!(!app.primed_walk_next);
    assert_eq!(app.diff_state.current_file_idx, 0);
}

#[test]
fn next_hunk_crosses_into_next_file_in_single_file_view() {
    let files = vec![
        file("a.rs", vec![hunk(1, 3), hunk(10, 3)]),
        file("b.rs", vec![hunk(1, 3), hunk(10, 3)]),
    ];
    let mut app = app_with(files);
    app.is_single_file_view = true;
    app.diff_state.current_file_idx = 0;
    app.rebuild_annotations();
    let positions = app.hunk_positions();
    let last_hunk = *positions.last().expect("a.rs has two hunks");
    app.diff_state.cursor_line = last_hunk;

    // From a.rs's last hunk, `]` should land on b.rs's first hunk.
    app.next_hunk();
    assert_eq!(app.diff_state.current_file_idx, 1);
    let new_first = *app.hunk_positions().first().expect("b.rs has hunks");
    assert_eq!(app.diff_state.cursor_line, new_first);
}

#[test]
fn prev_hunk_crosses_into_prev_file_in_single_file_view() {
    let files = vec![
        file("a.rs", vec![hunk(1, 3), hunk(10, 3)]),
        file("b.rs", vec![hunk(1, 3), hunk(10, 3)]),
    ];
    let mut app = app_with(files);
    app.is_single_file_view = true;
    app.diff_state.current_file_idx = 1;
    app.rebuild_annotations();
    let first_hunk = *app.hunk_positions().first().expect("b.rs has hunks");
    app.diff_state.cursor_line = first_hunk;

    // From b.rs's first hunk, `[` should land on a.rs's last hunk.
    app.prev_hunk();
    assert_eq!(app.diff_state.current_file_idx, 0);
    let new_last = *app.hunk_positions().last().expect("a.rs has hunks");
    assert_eq!(app.diff_state.cursor_line, new_last);
}

#[test]
fn held_key_does_not_walk_when_keyboard_enhancement_supported() {
    // Simulates kitty REPORT_EVENT_TYPES: held-j auto-repeats arm the
    // prime but the release flag never trips, so consecutive
    // cursor_down calls park on max forever.
    let files = vec![
        file("a.rs", vec![hunk(1, 3)]),
        file("b.rs", vec![hunk(1, 3)]),
    ];
    let mut app = app_with(files);
    app.supports_keyboard_enhancement = true;
    app.is_single_file_view = true;
    app.diff_state.current_file_idx = 0;
    app.diff_state.cursor_line = app.max_cursor_line();
    let max_a = app.max_cursor_line();

    // 10 consecutive presses (no release) stay parked on max.
    for _ in 0..10 {
        app.cursor_down(1);
    }
    assert_eq!(app.diff_state.current_file_idx, 0);
    assert_eq!(app.diff_state.cursor_line, max_a);
    assert!(app.primed_walk_next);
    assert!(!app.down_released_since_arm);
}

#[test]
fn release_then_press_walks_when_keyboard_enhancement_supported() {
    let files = vec![
        file("a.rs", vec![hunk(1, 3)]),
        file("b.rs", vec![hunk(1, 3)]),
    ];
    let mut app = app_with(files);
    app.supports_keyboard_enhancement = true;
    app.is_single_file_view = true;
    app.diff_state.current_file_idx = 0;
    app.diff_state.cursor_line = app.max_cursor_line();

    // First press: arm.
    app.cursor_down(1);
    assert!(app.primed_walk_next);
    assert_eq!(app.diff_state.current_file_idx, 0);

    // Simulate a Down-Release event from the main loop.
    app.down_released_since_arm = true;

    // Second press: walks.
    app.cursor_down(1);
    assert_eq!(app.diff_state.current_file_idx, 1);
    assert!(!app.primed_walk_next);
    assert!(!app.down_released_since_arm);
}

#[test]
fn rebound_cursor_release_matches_the_key_without_modifiers_or_case() {
    use crate::handler::{handle_key, handle_key_release};
    use crate::input::{Action, Binding, KeyContext, Keymap};
    use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

    let mut app = app_with(vec![
        file("a.rs", vec![hunk(1, 3)]),
        file("b.rs", vec![hunk(1, 3)]),
    ]);
    app.supports_keyboard_enhancement = true;
    app.is_single_file_view = true;
    app.focused_panel = FocusedPanel::Diff;
    app.diff_state.cursor_line = app.max_cursor_line();
    app.keymap = Keymap::build(
        ';',
        &[Binding::new(
            KeyContext::Diff,
            "<C-n>",
            Action::CursorDown(1),
        )],
    )
    .0;

    let key = KeyCode::Char('n');
    let press = KeyEvent::new(key, KeyModifiers::CONTROL);
    handle_key(&mut app, press);
    handle_key_release(
        &mut app,
        KeyEvent::new_with_kind(
            KeyCode::Char('m'),
            KeyModifiers::NONE,
            KeyEventKind::Release,
        ),
    );
    handle_key(&mut app, press);
    assert_eq!(app.diff_state.current_file_idx, 0);

    handle_key_release(
        &mut app,
        KeyEvent::new_with_kind(
            KeyCode::Char('N'),
            KeyModifiers::NONE,
            KeyEventKind::Release,
        ),
    );
    handle_key(&mut app, press);
    assert_eq!(app.diff_state.current_file_idx, 1);
}

#[test]
fn effective_file_height_is_zero_for_non_current_in_single_file_view() {
    let files = vec![
        file("a.rs", vec![hunk(1, 3)]),
        file("b.rs", vec![hunk(1, 3)]),
    ];
    let mut app = app_with(files);
    app.is_single_file_view = true;
    app.diff_state.current_file_idx = 0;
    let other = &app.diff_files[1].clone();
    assert_eq!(app.effective_file_height(1, other), 0);
    let current = &app.diff_files[0].clone();
    assert!(app.effective_file_height(0, current) > 0);
}

#[test]
fn reviewed_banner_keeps_annotations_aligned_with_rendered_rows() {
    let mut app = app_with(vec![file("a.rs", vec![hunk(1, 3)])]);
    app.toggle_single_file_view();

    let before = app.line_annotations.len();
    app.toggle_reviewed();

    // Single-file view renders the focused file under a "Marked reviewed"
    // banner, so both the annotation stream and the height model grow by
    // exactly that one row.
    assert!(app.session.is_file_reviewed(&PathBuf::from("a.rs")));
    assert_eq!(app.line_annotations.len(), before + 1);
    assert_eq!(app.line_annotations.len(), app.total_lines());
    assert!(matches!(
        app.line_annotations.first(),
        Some(AnnotatedLine::ReviewedBanner { file_idx: 0 })
    ));
    assert!(matches!(
        app.line_annotations.get(1),
        Some(AnnotatedLine::HunkHeader { .. })
    ));

    // With the banner occupying row 0, moving down from it lands on the
    // hunk header the renderer draws directly beneath it.
    app.diff_state.cursor_line = 0;
    app.cursor_down(1);
    assert!(matches!(
        app.line_annotations.get(app.diff_state.cursor_line),
        Some(AnnotatedLine::HunkHeader { .. })
    ));
}

#[test]
fn jump_to_top_stays_in_current_file_in_single_file_view() {
    let files = vec![
        file("alpha.rs", vec![hunk(1, 5)]),
        file("beta.rs", vec![hunk(1, 40)]),
    ];
    let mut app = app_with(files);
    app.toggle_single_file_view();
    app.jump_to_file(1);
    app.jump_to_bottom();
    assert_eq!(app.diff_state.current_file_idx, 1);
    assert!(app.diff_state.cursor_line > app.calculate_file_scroll_offset(1));

    app.jump_to_top();

    assert_eq!(app.diff_state.current_file_idx, 1);
    assert_eq!(
        app.diff_state.cursor_line,
        app.calculate_file_scroll_offset(1)
    );
    assert_eq!(app.diff_state.scroll_offset, 0);
}
