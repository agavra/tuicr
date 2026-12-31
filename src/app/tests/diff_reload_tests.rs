use crate::app::*;
use crate::model::FileStatus;
use crate::vcs::traits::VcsType;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

/// Fake `VcsBackend` whose fetch results are queued per call, so a test can
/// return different diffs across successive fetches.
///
/// `VcsBackend` methods take `&self`, so the queue and call counter need
/// interior mutability. The counter is an `Arc<AtomicUsize>`, not `Rc<Cell<_>>`:
/// `VcsBackend: Send` (`src/vcs/traits.rs`) rules out `Rc`.
struct ScriptedVcs {
    info: VcsInfo,
    working_tree_diff_results: RefCell<VecDeque<Result<Vec<DiffFile>>>>,
    working_tree_diff_calls: Arc<AtomicUsize>,
    /// One entry per fetch: whether that call was handed a highlighter with no
    /// grammars loaded. Lets a test check which fetch got the cheap parse.
    grammar_counts: Arc<Mutex<Vec<usize>>>,
    commit_range_diff_results: RefCell<VecDeque<Result<Vec<DiffFile>>>>,
    /// The commit ids each `get_commit_range_diff` call was asked for, in
    /// call order, so a test can tell a narrowed subrange fetch apart from a
    /// full-range one.
    commit_range_diff_ids: Arc<Mutex<Vec<Vec<String>>>>,
    resolve_results: RefCell<VecDeque<Result<ResolvedRevisionRange<'static>>>>,
    resolve_specs: Arc<Mutex<Vec<String>>>,
}

impl ScriptedVcs {
    fn new() -> Self {
        Self::with_info(test_vcs_info())
    }

    fn with_info(info: VcsInfo) -> Self {
        Self {
            info,
            working_tree_diff_results: RefCell::new(VecDeque::new()),
            working_tree_diff_calls: Arc::new(AtomicUsize::new(0)),
            grammar_counts: Arc::new(Mutex::new(Vec::new())),
            commit_range_diff_results: RefCell::new(VecDeque::new()),
            commit_range_diff_ids: Arc::new(Mutex::new(Vec::new())),
            resolve_results: RefCell::new(VecDeque::new()),
            resolve_specs: Arc::new(Mutex::new(Vec::new())),
        }
    }

    /// Queue one `get_working_tree_diff` response. Responses are returned in
    /// FIFO order, one per call; calling past the end of the queue panics so
    /// an unexpectedly-extra fetch fails loudly instead of blocking forever.
    fn push_working_tree_diff(&self, result: Result<Vec<DiffFile>>) {
        self.working_tree_diff_results
            .borrow_mut()
            .push_back(result);
    }

    /// Queue one `get_commit_range_diff` response. Same FIFO/panic-past-the-end
    /// contract as `push_working_tree_diff`.
    fn push_commit_range_diff(&self, result: Result<Vec<DiffFile>>) {
        self.commit_range_diff_results
            .borrow_mut()
            .push_back(result);
    }

    /// A handle to the call counter that stays readable after the mock has been
    /// moved into `App`.
    fn call_counter(&self) -> Arc<AtomicUsize> {
        Arc::clone(&self.working_tree_diff_calls)
    }

    /// A handle to the per-call grammar counts, readable after the same move.
    fn grammar_counts(&self) -> Arc<Mutex<Vec<usize>>> {
        Arc::clone(&self.grammar_counts)
    }

    /// A handle to the per-call commit ids seen by `get_commit_range_diff`,
    /// readable after the mock has been moved into `App`.
    fn commit_range_diff_ids(&self) -> Arc<Mutex<Vec<Vec<String>>>> {
        Arc::clone(&self.commit_range_diff_ids)
    }

    fn push_resolved_range(&self, range: ResolvedRevisionRange<'static>) {
        self.resolve_results.borrow_mut().push_back(Ok(range));
    }
}

impl VcsBackend for ScriptedVcs {
    fn info(&self) -> &VcsInfo {
        &self.info
    }

    fn get_working_tree_diff(&self, highlighter: &SyntaxHighlighter) -> Result<Vec<DiffFile>> {
        self.working_tree_diff_calls.fetch_add(1, Ordering::SeqCst);
        self.grammar_counts
            .lock()
            .expect("grammar counts poisoned")
            .push(highlighter.syntax_set.syntaxes().len());
        self.working_tree_diff_results
            .borrow_mut()
            .pop_front()
            .expect("ScriptedVcs: get_working_tree_diff called more times than scripted")
    }

    fn get_commit_range_diff(
        &self,
        revision_range: &ResolvedRevisionRange<'_>,
        _highlighter: &SyntaxHighlighter,
    ) -> Result<Vec<DiffFile>> {
        self.commit_range_diff_ids
            .lock()
            .expect("commit range diff ids poisoned")
            .push(revision_range.commit_ids.to_vec());
        self.commit_range_diff_results
            .borrow_mut()
            .pop_front()
            .expect("ScriptedVcs: get_commit_range_diff called more times than scripted")
    }

    fn resolve_revision_range(&self, revisions: &str) -> Result<ResolvedRevisionRange<'static>> {
        self.resolve_specs
            .lock()
            .expect("resolve specs poisoned")
            .push(revisions.to_string());
        self.resolve_results
            .borrow_mut()
            .pop_front()
            .expect("ScriptedVcs: resolve_revision_range called more times than scripted")
    }

    fn get_commits_info(&self, ids: &[String]) -> Result<Vec<CommitInfo>> {
        Ok(ids.iter().map(|id| make_commit_info(id)).collect())
    }

    fn stage_file(&self, _path: &Path) -> Result<()> {
        Ok(())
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
        Ok(0)
    }
}

fn test_vcs_info() -> VcsInfo {
    VcsInfo {
        root_path: PathBuf::from("/tmp"),
        head_commit: "abc123".to_string(),
        branch_name: Some("main".to_string()),
        vcs_type: VcsType::Git,
    }
}

fn build_app_with_scripted_vcs(initial_files: Vec<DiffFile>, vcs: ScriptedVcs) -> App {
    let vcs_info = vcs.info().clone();
    let session = ReviewSession::new(
        vcs_info.root_path.clone(),
        vcs_info.head_commit.clone(),
        vcs_info.branch_name.clone(),
        SessionDiffSource::WorkingTree,
    );

    App::build(
        Box::new(vcs),
        vcs_info,
        Theme::dark(),
        None,
        false,
        initial_files,
        session,
        DiffSource::WorkingTree,
        InputMode::Normal,
        Vec::new(),
        None,
        None,
    )
    .expect("failed to build test app")
}

struct TestReviewsDir {
    dir: tempfile::TempDir,
}

impl TestReviewsDir {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("failed to create test reviews dir");
        crate::persistence::storage::set_test_reviews_dir(Some(dir.path().to_path_buf()));
        Self { dir }
    }

    fn fail_writes(&self) {
        let path = self.dir.path().join("not-a-directory");
        std::fs::write(&path, "blocking file").expect("blocking file should be created");
        crate::persistence::storage::set_test_reviews_dir(Some(path));
    }
}

impl Drop for TestReviewsDir {
    fn drop(&mut self) {
        crate::persistence::storage::set_test_reviews_dir(None);
    }
}

/// Hunks are left empty: these tests never render content.
fn make_diff_file(path: &str, status: FileStatus, content_hash: u64) -> DiffFile {
    DiffFile {
        old_path: None,
        new_path: Some(PathBuf::from(path)),
        status,
        hunks: Vec::new(),
        is_binary: false,
        is_too_large: false,
        is_commit_message: false,
        content_hash,
    }
}

fn make_hunk(new_start: u32, content: &str) -> DiffHunk {
    DiffHunk {
        header: format!("@@ -{new_start},1 +{new_start},1 @@"),
        lines: vec![DiffLine {
            origin: LineOrigin::Context,
            content: content.to_string(),
            old_lineno: Some(new_start),
            new_lineno: Some(new_start),
            raw_content: None,
            highlighted_spans: None,
            stage: None,
        }],
        old_start: new_start,
        old_count: 1,
        new_start,
        new_count: 1,
    }
}

fn renamed_file_app(status: FileStatus) -> (tempfile::TempDir, git2::Repository, App) {
    let dir = tempfile::tempdir().unwrap();
    let repo = git2::Repository::init(dir.path()).unwrap();
    let content: String = (1..=20).map(|n| format!("line {n}\n")).collect();
    std::fs::write(dir.path().join("old.txt"), &content).unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(Path::new("old.txt")).unwrap();
    index.write().unwrap();
    let tree_id = index.write_tree().unwrap();
    let sig = git2::Signature::now("Test", "test@example.com").unwrap();
    {
        let tree = repo.find_tree(tree_id).unwrap();
        repo.commit(Some("HEAD"), &sig, &sig, "initial", &tree, &[])
            .unwrap();
    }
    if status == FileStatus::Renamed {
        std::fs::rename(dir.path().join("old.txt"), dir.path().join("new.txt")).unwrap();
    } else {
        std::fs::copy(dir.path().join("old.txt"), dir.path().join("new.txt")).unwrap();
        // A copy must not stage unrelated edits to its source, either.
        std::fs::write(dir.path().join("old.txt"), "unreviewed source edit\n").unwrap();
    }
    let vcs = crate::vcs::GitBackend::discover_from(
        dir.path(),
        crate::vcs::GitBackendPreference::Libgit2,
        crate::vcs::VcsDiffOptions::default(),
    )
    .unwrap();
    let info = vcs.info().clone();
    let session = ReviewSession::new(
        info.root_path.clone(),
        info.head_commit.clone(),
        info.branch_name.clone(),
        SessionDiffSource::Unstaged,
    );
    // Supply the rename/copy record consumed by the app independently of
    // the backend's similarity threshold and copy-detection configuration.
    let mut file = make_diff_file("new.txt", status, 1);
    file.old_path = Some("old.txt".into());
    file.hunks = vec![make_hunk(10, "line 10")];
    let app = App::build(
        Box::new(vcs),
        info,
        Theme::dark(),
        None,
        false,
        vec![file],
        session,
        DiffSource::Unstaged,
        InputMode::Normal,
        Vec::new(),
        None,
        None,
    )
    .unwrap();
    (dir, repo, app)
}

#[test]
fn should_stage_both_paths_of_reviewed_rename() {
    let _reviews = TestReviewsDir::new();
    let (_dir, repo, mut app) = renamed_file_app(FileStatus::Renamed);
    assert!(
        repo.index()
            .unwrap()
            .get_path(Path::new("old.txt"), 0)
            .is_some()
    );
    assert!(
        repo.index()
            .unwrap()
            .get_path(Path::new("new.txt"), 0)
            .is_none()
    );
    app.session
        .get_file_mut(&PathBuf::from("new.txt"))
        .unwrap()
        .mark_reviewed();

    app.stage_reviewed_files();

    let mut index = repo.index().unwrap();
    index.read(true).unwrap();
    assert!(index.get_path(Path::new("new.txt"), 0).is_some());
    assert!(index.get_path(Path::new("old.txt"), 0).is_none());
}

/// `S` stages what the diff shows as reviewed: a mark made on a narrowed
/// view's diff, whose hash differs from the whole review's.
#[test]
fn should_stage_a_file_marked_on_the_diff_shown() {
    let _reviews = TestReviewsDir::new();
    let (_dir, repo, mut app) = renamed_file_app(FileStatus::Renamed);
    let file_idx = app
        .diff_files
        .iter()
        .position(|file| file.display_path() == Path::new("new.txt"))
        .unwrap();
    app.diff_files[file_idx].content_hash ^= 1;
    app.toggle_reviewed_for_file_idx(file_idx, false);

    app.stage_reviewed_files();

    let mut index = repo.index().unwrap();
    index.read(true).unwrap();
    assert!(index.get_path(Path::new("new.txt"), 0).is_some());
}

#[test]
fn should_keep_wrap_preference_when_staging_empties_the_diff() {
    let _reviews = TestReviewsDir::new();
    let (_dir, _repo, mut app) = renamed_file_app(FileStatus::Renamed);
    app.diff_state.wrap_lines = true;
    app.session
        .get_file_mut(&PathBuf::from("new.txt"))
        .unwrap()
        .mark_reviewed();

    app.stage_reviewed_files();

    assert!(app.diff_files.is_empty(), "staging should empty the diff");
    assert!(app.diff_state.wrap_lines, "staging reload reset wrap");
}

#[test]
fn should_stage_only_destination_of_reviewed_copy() {
    let _reviews = TestReviewsDir::new();
    let (_dir, repo, mut app) = renamed_file_app(FileStatus::Copied);
    let source_id = repo
        .index()
        .unwrap()
        .get_path(Path::new("old.txt"), 0)
        .unwrap()
        .id;
    assert!(
        repo.index()
            .unwrap()
            .get_path(Path::new("new.txt"), 0)
            .is_none()
    );
    app.session
        .get_file_mut(&PathBuf::from("new.txt"))
        .unwrap()
        .mark_reviewed();

    app.stage_reviewed_files();

    let mut index = repo.index().unwrap();
    index.read(true).unwrap();
    assert!(index.get_path(Path::new("new.txt"), 0).is_some());
    assert_eq!(
        index.get_path(Path::new("old.txt"), 0).unwrap().id,
        source_id
    );
}

#[test]
fn should_expand_destination_context_for_rename_and_copy() {
    for status in [FileStatus::Renamed, FileStatus::Copied] {
        let _reviews = TestReviewsDir::new();
        let (dir, repo, mut app) = renamed_file_app(status);
        for committed in [false, true] {
            if committed {
                let mut index = repo.index().unwrap();
                index.add_path(Path::new("new.txt")).unwrap();
                if status == FileStatus::Renamed {
                    index.remove_path(Path::new("old.txt")).unwrap();
                }
                index.write().unwrap();
                let tree_id = index.write_tree().unwrap();
                let tree = repo.find_tree(tree_id).unwrap();
                let parent = repo.head().unwrap().peel_to_commit().unwrap();
                let sig = git2::Signature::now("Test", "test@example.com").unwrap();
                let oid = repo
                    .commit(Some("HEAD"), &sig, &sig, "move or copy", &tree, &[&parent])
                    .unwrap();
                app.diff_source = DiffSource::CommitRange(vec![oid.to_string()]);
                std::fs::write(dir.path().join("new.txt"), "wrong worktree context\n").unwrap();
                app.clear_expanded_gaps();
            }
            let gap = GapId {
                file_idx: 0,
                hunk_idx: 0,
            };
            assert!(app.get_expanded_line(&gap, 0).is_none());

            app.expand_gap(gap.clone(), ExpandDirection::Down, Some(2))
                .unwrap();

            assert_eq!(app.get_expanded_line(&gap, 0).unwrap().content, "line 1");
            assert_eq!(app.get_expanded_line(&gap, 1).unwrap().content, "line 2");
            assert_eq!(
                app.context_provider()
                    .file_line_count(
                        Some(&PathBuf::from("old.txt")),
                        Some(&PathBuf::from("new.txt")),
                        status,
                    )
                    .unwrap(),
                20
            );
        }
    }
}

fn make_commit_info(id: &str) -> CommitInfo {
    CommitInfo {
        id: id.to_string(),
        short_id: id.to_string(),
        branch_name: None,
        summary: format!("commit {id}"),
        body: None,
        author: "tester".to_string(),
        time: chrono::Utc::now(),
    }
}

#[test]
fn should_reload_diff_files_installing_fetched_files() {
    let old_file = make_diff_file("old.rs", FileStatus::Modified, 1);
    let fetched = vec![
        make_diff_file("a.rs", FileStatus::Added, 10),
        make_diff_file("b.rs", FileStatus::Added, 20),
    ];
    let vcs = ScriptedVcs::new();
    vcs.push_working_tree_diff(Ok(fetched));
    let mut app = build_app_with_scripted_vcs(vec![old_file], vcs);

    let (file_count, invalidated_count) = app.reload_diff_files().expect("reload should succeed");

    assert_eq!(file_count, 2);
    assert_eq!(invalidated_count, 0);
    let paths: std::collections::HashSet<_> = app
        .diff_files
        .iter()
        .map(|f| f.display_path().clone())
        .collect();
    assert_eq!(
        paths,
        [PathBuf::from("a.rs"), PathBuf::from("b.rs")]
            .into_iter()
            .collect()
    );
}

#[test]
fn should_keep_pre_reconciliation_session_as_persisted_snapshot() {
    let old = make_diff_file("a.rs", FileStatus::Modified, 1);
    let current = make_diff_file("a.rs", FileStatus::Modified, 2);
    let vcs = ScriptedVcs::new();
    let vcs_info = vcs.info().clone();
    let mut session = ReviewSession::new(
        vcs_info.root_path.clone(),
        vcs_info.head_commit.clone(),
        vcs_info.branch_name.clone(),
        SessionDiffSource::WorkingTree,
    );
    session.add_diff_file(&old);

    let app = App::build(
        Box::new(vcs),
        vcs_info,
        Theme::dark(),
        None,
        false,
        vec![current],
        session,
        DiffSource::WorkingTree,
        InputMode::Normal,
        Vec::new(),
        None,
        None,
    )
    .expect("app should build");

    assert_eq!(
        app.session
            .files
            .get(old.display_path())
            .expect("working file should be registered")
            .content_hash,
        Some(2)
    );
    assert_eq!(
        app.persisted_session_snapshot
            .files
            .get(old.display_path())
            .expect("snapshot file should be registered")
            .content_hash,
        Some(1)
    );
}

#[test]
fn should_reload_persisted_snapshot_when_resetting_tracking() {
    let _reviews = TestReviewsDir::new();
    let old = make_diff_file("a.rs", FileStatus::Modified, 1);
    let current = make_diff_file("a.rs", FileStatus::Modified, 2);
    let vcs = ScriptedVcs::new();
    let vcs_info = vcs.info().clone();
    let mut session = ReviewSession::new(
        vcs_info.root_path.clone(),
        vcs_info.head_commit.clone(),
        vcs_info.branch_name.clone(),
        SessionDiffSource::WorkingTree,
    );
    session.add_diff_file(&old);
    crate::persistence::storage::save_session(&session).expect("persisted session should save");
    let mut app = App::build(
        Box::new(vcs),
        vcs_info,
        Theme::dark(),
        None,
        false,
        vec![current],
        session,
        DiffSource::WorkingTree,
        InputMode::Normal,
        Vec::new(),
        None,
        None,
    )
    .expect("app should build");

    app.reset_persisted_session_tracking()
        .expect("tracking reset should succeed");

    assert_eq!(
        app.persisted_session_snapshot
            .files
            .get(old.display_path())
            .expect("snapshot file should be registered")
            .content_hash,
        Some(1)
    );
}

#[test]
fn should_propagate_corrupt_session_when_resetting_tracking() {
    let _reviews = TestReviewsDir::new();
    let file = make_diff_file("a.rs", FileStatus::Modified, 1);
    let vcs = ScriptedVcs::new();
    let mut app = build_app_with_scripted_vcs(vec![file], vcs);
    let path = crate::persistence::storage::session_path(&app.session)
        .expect("session path should resolve");
    std::fs::create_dir_all(path.parent().expect("session path should have a parent"))
        .expect("session directory should be created");
    std::fs::write(&path, "{not valid json").expect("corrupt session should be written");

    let result = app.reset_persisted_session_tracking();

    assert!(
        matches!(result, Err(TuicrError::CorruptedSession(_))),
        "expected a corrupted-session error, got {result:?}"
    );
}

#[test]
fn should_observe_successfully_saved_session() {
    let _reviews = TestReviewsDir::new();
    let file = make_diff_file("a.rs", FileStatus::Modified, 1);
    let vcs = ScriptedVcs::new();
    let mut app = build_app_with_scripted_vcs(vec![file], vcs);
    app.session.review_comments.push(Comment::new(
        "saved".to_string(),
        CommentType::from_id("note"),
        None,
    ));
    app.dirty = true;

    let path = app
        .save_current_session_merging_external()
        .expect("session should save");

    assert_eq!(app.session_path.as_ref(), Some(&path));
    assert!(app.session_file_state.is_some());
    assert_eq!(app.persisted_session_snapshot.review_comments.len(), 1);
    assert!(!app.dirty);
}

#[test]
fn should_observe_externally_reloaded_session() {
    let _reviews = TestReviewsDir::new();
    let file = make_diff_file("a.rs", FileStatus::Modified, 1);
    let vcs = ScriptedVcs::new();
    let mut app = build_app_with_scripted_vcs(vec![file], vcs);
    let path = app
        .save_current_session_merging_external()
        .expect("initial session should save");
    let mut external =
        crate::persistence::storage::load_session(&path).expect("persisted session should load");
    external.review_comments.push(Comment::new(
        "external".to_string(),
        CommentType::from_id("note"),
        None,
    ));
    crate::persistence::storage::save_session(&external).expect("external session should save");

    let added = app
        .reload_persisted_session_if_changed(true)
        .expect("external session should reload");

    assert_eq!(added, 1);
    assert_eq!(app.session_path.as_ref(), Some(&path));
    assert!(app.session_file_state.is_some());
    assert_eq!(app.persisted_session_snapshot.review_comments.len(), 1);
}

#[test]
fn should_persist_full_local_reload_invalidation() {
    let _reviews = TestReviewsDir::new();
    let kept_hunk = make_hunk(10, "kept");
    let stale_hunk = make_hunk(20, "stale");
    let mut initial = make_diff_file("a.rs", FileStatus::Modified, 1);
    initial.hunks = vec![kept_hunk.clone(), stale_hunk];
    let mut changed = make_diff_file("a.rs", FileStatus::Modified, 2);
    changed.hunks = vec![kept_hunk];
    let absent = make_diff_file("absent.rs", FileStatus::Modified, 3);
    let vcs = ScriptedVcs::new();
    vcs.push_working_tree_diff(Ok(vec![changed]));
    let mut app = build_app_with_scripted_vcs(vec![initial.clone(), absent.clone()], vcs);
    let initial_keys = initial.hunk_review_keys();
    let initial_review = app
        .session
        .files
        .get_mut(initial.display_path())
        .expect("file should be registered");
    initial_review.reviewed = true;
    initial_review.reviewed_hunks.extend(initial_keys.clone());
    app.session
        .files
        .get_mut(absent.display_path())
        .expect("absent file should be registered")
        .reviewed = true;
    let path = app
        .save_current_session_merging_external()
        .expect("initial session should save");

    let (_, invalidated) = app.reload_diff_files().expect("reload should succeed");

    assert_eq!(invalidated, 1);
    let live = app
        .session
        .files
        .get(initial.display_path())
        .expect("live file should remain registered");
    assert_eq!(live.content_hash, Some(2));
    assert!(!live.reviewed);
    let persisted =
        crate::persistence::storage::load_session(&path).expect("persisted session should load");
    let saved = persisted
        .files
        .get(initial.display_path())
        .expect("persisted file should remain registered");
    assert_eq!(saved.content_hash, Some(2));
    assert!(!saved.reviewed);
    assert_eq!(
        saved.reviewed_hunks,
        [initial_keys[0].clone()].into_iter().collect()
    );
    let absent_saved = persisted
        .files
        .get(absent.display_path())
        .expect("absent persisted entry should remain");
    assert_eq!(absent_saved.content_hash, Some(3));
    assert!(absent_saved.reviewed);
}

#[test]
fn should_preserve_dirty_state_and_external_comment_during_manual_reload() {
    let _reviews = TestReviewsDir::new();
    let initial_a = make_diff_file("a.rs", FileStatus::Modified, 1);
    let initial_b = make_diff_file("b.rs", FileStatus::Modified, 1);
    let changed_a = make_diff_file("a.rs", FileStatus::Modified, 2);
    let vcs = ScriptedVcs::new();
    vcs.push_working_tree_diff(Ok(vec![changed_a, initial_b.clone()]));
    let mut app = build_app_with_scripted_vcs(vec![initial_a.clone(), initial_b.clone()], vcs);
    let path = app
        .save_current_session_merging_external()
        .expect("initial session should save");
    app.session
        .files
        .get_mut(initial_b.display_path())
        .expect("file should be registered")
        .mark_reviewed();
    app.dirty = true;
    let mut external =
        crate::persistence::storage::load_session(&path).expect("persisted session should load");
    external
        .files
        .get_mut(initial_a.display_path())
        .expect("file should be registered")
        .file_comments
        .push(Comment::new(
            "external".to_string(),
            CommentType::from_id("note"),
            None,
        ));
    crate::persistence::storage::save_session(&external).expect("external comment should save");
    app.command_buffer = "e".to_string();

    crate::handler::handle_command_action(&mut app, crate::input::Action::SubmitInput);

    assert!(app.dirty);
    assert!(
        app.session
            .files
            .get(initial_b.display_path())
            .expect("live file should remain registered")
            .reviewed
    );
    assert_eq!(
        app.session
            .files
            .get(initial_a.display_path())
            .expect("live file should remain registered")
            .file_comments
            .len(),
        1
    );
    let persisted =
        crate::persistence::storage::load_session(&path).expect("persisted session should load");
    assert!(
        !persisted
            .files
            .get(initial_b.display_path())
            .expect("persisted file should remain registered")
            .reviewed
    );
    assert_eq!(
        persisted
            .files
            .get(initial_a.display_path())
            .expect("persisted file should remain registered")
            .file_comments
            .len(),
        1
    );
}

#[test]
fn should_leave_displayed_diff_unchanged_when_manual_reload_cannot_persist() {
    let reviews = TestReviewsDir::new();
    let initial = make_diff_file("a.rs", FileStatus::Modified, 1);
    let changed = make_diff_file("a.rs", FileStatus::Modified, 2);
    let vcs = ScriptedVcs::new();
    vcs.push_working_tree_diff(Ok(vec![changed]));
    let mut app = build_app_with_scripted_vcs(vec![initial], vcs);
    app.save_current_session_merging_external()
        .expect("initial session should save");
    reviews.fail_writes();
    app.command_buffer = "e".to_string();

    crate::handler::handle_command_action(&mut app, crate::input::Action::SubmitInput);

    assert_eq!(app.diff_files[0].content_hash, 1);
    assert!(matches!(
        app.message.as_ref().map(|message| &message.message_type),
        Some(MessageType::Error)
    ));
}

#[test]
fn should_surface_persistence_failure_after_staging() {
    let reviews = TestReviewsDir::new();
    let initial = make_diff_file("a.rs", FileStatus::Modified, 1);
    let changed = make_diff_file("a.rs", FileStatus::Modified, 2);
    let vcs = ScriptedVcs::new();
    vcs.push_working_tree_diff(Ok(vec![changed]));
    let mut app = build_app_with_scripted_vcs(vec![initial.clone()], vcs);
    app.diff_source = DiffSource::Unstaged;
    app.session
        .files
        .get_mut(initial.display_path())
        .expect("file should be registered")
        .mark_reviewed();
    app.save_current_session_merging_external()
        .expect("initial session should save");
    reviews.fail_writes();

    app.stage_reviewed_files();

    assert_eq!(app.diff_files[0].content_hash, 1);
    assert!(matches!(
        app.message.as_ref().map(|message| &message.message_type),
        Some(MessageType::Error)
    ));
    assert!(
        app.message
            .as_ref()
            .is_some_and(|message| message.content.starts_with("Reload after staging failed:"))
    );
}

#[test]
fn should_not_persist_strict_subset_reload() {
    let _reviews = TestReviewsDir::new();
    let initial = make_diff_file("a.rs", FileStatus::Modified, 1);
    let changed = make_diff_file("a.rs", FileStatus::Modified, 2);
    let vcs = ScriptedVcs::new();
    vcs.push_commit_range_diff(Ok(vec![changed]));
    let mut app = build_app_with_scripted_vcs(vec![initial.clone()], vcs);
    app.diff_source = DiffSource::CommitRange(vec!["c1".to_string(), "c2".to_string()]);
    app.review_commits = vec![make_commit_info("c2"), make_commit_info("c1")];
    app.commit_selection_range = Some((0, 0));
    let path = app
        .save_current_session_merging_external()
        .expect("initial session should save");

    app.reload_diff_files().expect("reload should succeed");

    assert_eq!(
        app.diff_files
            .iter()
            .find(|file| file.display_path() == initial.display_path())
            .expect("reloaded file should remain visible")
            .content_hash,
        2
    );
    let persisted =
        crate::persistence::storage::load_session(&path).expect("persisted session should load");
    assert_eq!(
        persisted
            .files
            .get(initial.display_path())
            .expect("persisted file should remain registered")
            .content_hash,
        Some(1)
    );
}

/// A `-w` review's commit pane can be narrowed with `)`, but `:e` still
/// fetches the whole worktree (`narrowed_fetch_source` leaves working-tree
/// sources alone). That fetch is whole-review content, so a real edit must
/// reconcile its reviewed mark instead of being treated as a partial view.
#[test]
fn should_reconcile_a_full_worktree_reload_when_the_commit_pane_is_narrowed() {
    let _reviews = TestReviewsDir::new();
    let whole = make_diff_file("a.rs", FileStatus::Modified, 1);
    let edited = make_diff_file("a.rs", FileStatus::Modified, 9);
    let vcs = ScriptedVcs::new();
    vcs.push_working_tree_diff(Ok(vec![edited.clone()]));
    let mut app = build_app_with_scripted_vcs(vec![whole], vcs);
    app.diff_source = DiffSource::StagedAndUnstaged;
    app.review_commits = vec![make_commit_info("c2"), make_commit_info("c1")];
    app.commit_selection_range = Some((1, 1));
    app.toggle_reviewed_for_file_idx(0, false);
    assert_eq!(app.session.reviewed_count(), 1);

    let (file_count, invalidated) = app.reload_diff_files().expect("reload should succeed");

    assert_eq!(
        file_count, 2,
        "test setup: the worktree file and commit message"
    );
    assert_eq!(
        invalidated, 1,
        "a real worktree edit must count as changed since last review"
    );
    let review = &app.session.files[&PathBuf::from("a.rs")];
    assert_eq!(
        review.content_hash,
        Some(edited.content_hash),
        "a full worktree reload kept the stale whole-review content hash"
    );
    assert!(
        !review.reviewed,
        "a real worktree edit kept the stale reviewed mark"
    );
    assert_eq!(app.session.reviewed_count(), 0);
}

/// With every commit deselected the narrowed diff stays, until a reload shows
/// what no selection stands for: the whole review.
#[test]
fn should_read_context_at_the_whole_range_once_a_reload_shows_it() {
    let _reviews = TestReviewsDir::new();
    let vcs = ScriptedVcs::new();
    for hash in [1, 2] {
        let file = make_diff_file("a.rs", FileStatus::Modified, hash);
        vcs.push_commit_range_diff(Ok(vec![file]));
    }
    let mut app = build_app_with_scripted_vcs(Vec::new(), vcs);
    app.diff_source = DiffSource::CommitRange(vec!["c1".to_string(), "c2".to_string()]);
    app.review_commits = vec![make_commit_info("c2"), make_commit_info("c1")];
    assert_eq!(app.ref_commit(), Some("c2"));

    app.commit_selection_range = Some((1, 1));
    app.reload_diff_files().expect("reload should succeed");
    app.commit_selection_range = None;
    assert_eq!(app.ref_commit(), Some("c1"));

    app.reload_diff_files().expect("reload should succeed");
    assert_eq!(app.ref_commit(), Some("c2"));
}

/// A watch worker can read the files, then lose the race to a manual reload
/// that reads newer content. Its result must not land on top of the reload.
#[test]
fn should_drop_a_pending_watch_result_once_a_manual_reload_landed() {
    let _reviews = TestReviewsDir::new();
    let version = |hash| vec![make_diff_file("a.rs", FileStatus::Modified, hash)];
    let request = DiffWatchReloadRequest {
        diff_source: DiffSource::WorkingTree,
        commit_selection_range: None,
    };
    for newest in [Some(3), None] {
        let vcs = ScriptedVcs::new();
        if let Some(hash) = newest {
            vcs.push_working_tree_diff(Ok(version(hash)));
        }
        let mut app = build_app_with_scripted_vcs(version(1), vcs);
        let (tx, rx) = std::sync::mpsc::channel();
        app.diff_watch_reload = Some(DiffWatchReload {
            request: request.clone(),
            rx,
        });
        let _ = tx.send(DiffWatchReloadEvent::Done {
            request: request.clone(),
            result: Ok(Some(version(2))),
            commits: None,
            change_status: None,
        });

        match newest {
            Some(_) => {
                app.reload_diff_files().expect("reload should succeed");
            }
            None => app.show_emptied_review(),
        }
        app.poll_diff_watch_changes();

        let shown: Vec<u64> = app.diff_files.iter().map(|f| f.content_hash).collect();
        assert_eq!(shown, Vec::from_iter(newest));
    }
}

/// `content_hash` covers line text only, so hunks that merely moved keep it.
#[test]
fn should_return_fetched_files_when_only_line_numbers_or_the_old_path_changed() {
    let at = |start, old_path: Option<&str>| {
        let mut file = make_diff_file("a.rs", FileStatus::Modified, 1);
        file.old_path = old_path.map(PathBuf::from);
        file.hunks = vec![make_hunk(start, "same text")];
        file
    };
    for (shown, fetched, changed) in [
        (at(10, None), at(10, None), false),
        (at(10, None), at(13, None), true),
        (at(10, Some("b.rs")), at(10, Some("c.rs")), true),
    ] {
        let vcs = ScriptedVcs::new();
        vcs.push_working_tree_diff(Ok(vec![fetched.clone()]));
        vcs.push_working_tree_diff(Ok(vec![fetched]));
        let app = build_app_with_scripted_vcs(vec![shown], vcs);

        let result = app
            .fetch_changed_diff_files()
            .expect("fetch should succeed");

        assert_eq!(result.is_some(), changed);
    }
}

#[test]
fn should_return_none_when_fetched_diff_is_unchanged() {
    let files = vec![
        make_diff_file("a.rs", FileStatus::Modified, 1),
        make_diff_file("b.rs", FileStatus::Modified, 2),
    ];
    let vcs = ScriptedVcs::new();
    vcs.push_working_tree_diff(Ok(files.clone()));
    let app = build_app_with_scripted_vcs(files, vcs);

    let result = app.fetch_changed_diff_files();

    assert!(
        matches!(result, Ok(None)),
        "expected Ok(None), got {result:?}"
    );
}

#[test]
fn should_return_fetched_files_when_diff_changed() {
    let initial = vec![make_diff_file("a.rs", FileStatus::Modified, 1)];
    let changed = vec![make_diff_file("a.rs", FileStatus::Modified, 2)];
    let vcs = ScriptedVcs::new();
    // The probe and the real fetch each consume one scripted response.
    vcs.push_working_tree_diff(Ok(changed.clone()));
    vcs.push_working_tree_diff(Ok(changed));
    let app = build_app_with_scripted_vcs(initial, vcs);

    let result = app
        .fetch_changed_diff_files()
        .expect("fetch should succeed");
    let files = result.expect("expected Some(files) since content_hash changed");

    assert_eq!(files.len(), 1);
    assert_eq!(files[0].display_path(), &PathBuf::from("a.rs"));
    assert_eq!(files[0].content_hash, 2);
}

/// An unchanged tick must cost exactly one backend fetch, the cheap probe. A
/// second fetch means the expensive path ran anyway and the gate saved nothing.
#[test]
fn should_fetch_once_when_probe_finds_no_change() {
    let files = vec![
        make_diff_file("a.rs", FileStatus::Modified, 1),
        make_diff_file("b.rs", FileStatus::Modified, 2),
    ];
    let vcs = ScriptedVcs::new();
    vcs.push_working_tree_diff(Ok(files.clone()));
    let counter = vcs.call_counter();
    let app = build_app_with_scripted_vcs(files, vcs);

    let result = app.fetch_changed_diff_files();

    assert!(
        matches!(result, Ok(None)),
        "expected Ok(None), got {result:?}"
    );
    assert_eq!(
        counter.load(Ordering::SeqCst),
        1,
        "unchanged tick must cost one cheap probe, not a second full fetch"
    );
}

/// A change must cost two fetches: the cheap probe that detects it, then the
/// highlighted fetch that gets applied.
#[test]
fn should_fetch_twice_when_probe_finds_a_change() {
    let initial = vec![make_diff_file("a.rs", FileStatus::Modified, 1)];
    let changed = vec![make_diff_file("a.rs", FileStatus::Modified, 2)];
    let vcs = ScriptedVcs::new();
    vcs.push_working_tree_diff(Ok(changed.clone()));
    vcs.push_working_tree_diff(Ok(changed));
    let counter = vcs.call_counter();
    let app = build_app_with_scripted_vcs(initial, vcs);

    let files = app
        .fetch_changed_diff_files()
        .expect("fetch should succeed")
        .expect("expected Some(files) since content_hash changed");

    assert_eq!(files[0].content_hash, 2);
    assert_eq!(
        counter.load(Ordering::SeqCst),
        2,
        "a changed tick pays probe plus real fetch"
    );
}

/// The probe only saves anything if it runs against a highlighter with no
/// grammars. Swapping it for the real one leaves every other test in this file
/// passing, because the call counts and the returned diff are unchanged, while
/// the gate quietly costs a full highlight pass on every tick.
#[test]
fn should_probe_with_a_grammar_free_highlighter_then_fetch_with_the_real_one() {
    let initial = vec![make_diff_file("a.rs", FileStatus::Modified, 1)];
    let changed = vec![make_diff_file("a.rs", FileStatus::Modified, 2)];
    let vcs = ScriptedVcs::new();
    vcs.push_working_tree_diff(Ok(changed.clone()));
    vcs.push_working_tree_diff(Ok(changed));
    let grammars = vcs.grammar_counts();
    let app = build_app_with_scripted_vcs(initial, vcs);

    app.fetch_changed_diff_files()
        .expect("fetch should succeed")
        .expect("expected Some(files) since content_hash changed");

    let counts = grammars.lock().expect("grammar counts poisoned");
    assert_eq!(counts.len(), 2, "expected a probe fetch and a real fetch");
    assert_eq!(counts[0], 0, "the probe must load no grammars");
    assert!(
        counts[1] > 0,
        "the applied fetch must use the real highlighter, got {} grammars",
        counts[1]
    );
}

/// `src/app/reviewed.rs:36` matches on `Err(TuicrError::NoChanges)` from
/// `reload_diff_files` to clear the diff view after staging empties it out;
/// the split must keep propagating that error through `?`.
#[test]
fn should_propagate_no_changes_when_backend_reports_no_changes() {
    let initial = vec![make_diff_file("a.rs", FileStatus::Modified, 1)];
    let vcs = ScriptedVcs::new();
    vcs.push_working_tree_diff(Ok(Vec::new()));
    let mut app = build_app_with_scripted_vcs(initial, vcs);

    let result = app.reload_diff_files();

    assert!(
        matches!(result, Err(TuicrError::NoChanges)),
        "expected Err(NoChanges), got {result:?}"
    );
}

/// Regression test: narrow the inline commit selector to a subset of commits,
/// then trigger a generic reload (`:e`, editor exit both route through
/// `reload_diff_files`). The reload must keep re-fetching the narrowed
/// subrange, not silently widen back out to every commit in the review while
/// the selector still shows the subset. Before the fix,
/// `fetch_diff_files_for_source` matched purely on `self.diff_source`'s full
/// commit list and never consulted `commit_selection_range`.
#[test]
fn should_reload_diff_files_keeping_narrowed_commit_selection() {
    let narrowed = vec![make_diff_file("c3.rs", FileStatus::Modified, 30)];
    let vcs = ScriptedVcs::new();
    vcs.push_commit_range_diff(Ok(narrowed.clone()));
    let commit_ids_seen = vcs.commit_range_diff_ids();
    let mut app = build_app_with_scripted_vcs(narrowed, vcs);
    app.diff_source =
        DiffSource::CommitRange(vec!["c1".to_string(), "c2".to_string(), "c3".to_string()]);
    // `review_commits` is always stored newest-first; narrowed to just the
    // newest commit (c3), matching the initially loaded `diff_files` above.
    app.review_commits = vec![
        make_commit_info("c3"),
        make_commit_info("c2"),
        make_commit_info("c1"),
    ];
    app.commit_selection_range = Some((0, 0));

    app.reload_diff_files().expect("reload should succeed");

    assert_eq!(
        commit_ids_seen
            .lock()
            .expect("commit ids poisoned")
            .as_slice(),
        [vec!["c3".to_string()]],
        "reload must fetch only the narrowed selection, not the full commit range"
    );
}

/// Same narrowing bug, exercised through the diff-watch shared gate
/// (`changed_diff_files_for_source`) instead of `reload_diff_files`.
/// `diff_watch_fetch` runs this gate on a worker thread from a snapshot with
/// no `App` access, so the fix has to live in the gate itself, not only in
/// the `&self` reload path this test's sibling covers.
#[test]
fn should_fetch_changed_diff_files_keeping_narrowed_commit_selection() {
    let narrowed = vec![make_diff_file("c3.rs", FileStatus::Modified, 30)];
    let vcs = ScriptedVcs::new();
    vcs.push_commit_range_diff(Ok(narrowed.clone()));
    let commit_ids_seen = vcs.commit_range_diff_ids();
    let mut app = build_app_with_scripted_vcs(narrowed, vcs);
    app.diff_source =
        DiffSource::CommitRange(vec!["c1".to_string(), "c2".to_string(), "c3".to_string()]);
    app.review_commits = vec![
        make_commit_info("c3"),
        make_commit_info("c2"),
        make_commit_info("c1"),
    ];
    app.commit_selection_range = Some((0, 0));

    app.fetch_changed_diff_files()
        .expect("fetch should succeed");

    assert_eq!(
        commit_ids_seen
            .lock()
            .expect("commit ids poisoned")
            .as_slice(),
        [vec!["c3".to_string()]],
        "diff-watch's probe fetch must use the narrowed selection, not the full commit range"
    );
}

#[test]
fn should_request_a_redraw_when_an_external_writer_deletes_a_comment() {
    // An agent deleting a comment through `tuicr review delete` adds nothing,
    // but the open TUI still has to repaint to drop it from the screen (#769).
    let _reviews = TestReviewsDir::new();
    let file = make_diff_file("a.rs", FileStatus::Modified, 1);
    let mut app = build_app_with_scripted_vcs(vec![file], ScriptedVcs::new());
    app.session.review_comments.push(Comment::new(
        "question?".to_string(),
        CommentType::from_id("note"),
        None,
    ));
    let path = app
        .save_current_session_merging_external()
        .expect("session should save");
    let mut external =
        crate::persistence::storage::load_session(&path).expect("persisted session should load");
    external.review_comments.clear();
    let external_path =
        crate::persistence::storage::save_session(&external).expect("external session should save");
    // Bump the mtime deterministically past the watcher's last observation.
    std::fs::File::options()
        .write(true)
        .open(&external_path)
        .expect("open saved session")
        .set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(2))
        .expect("bump mtime");

    app.review_watch_interval = Some(std::time::Duration::from_millis(1));
    app.next_review_watch_at = std::time::Instant::now() - std::time::Duration::from_millis(1);
    let redraw = app.poll_persisted_session_changes();

    assert!(app.session.review_comments.is_empty());
    assert!(redraw, "an external deletion must schedule a redraw");
}

#[test]
fn should_redraw_and_drop_the_annotation_when_one_of_two_line_comments_is_deleted() {
    // Removing one comment from a line that keeps another must count as a
    // change too, or the deleted comment stays on screen.
    let _reviews = TestReviewsDir::new();
    let mut file = make_diff_file("a.rs", FileStatus::Modified, 1);
    file.hunks = vec![make_hunk(10, "line")];
    let mut app = build_app_with_scripted_vcs(vec![file], ScriptedVcs::new());
    let review = app
        .session
        .get_file_mut(&PathBuf::from("a.rs"))
        .expect("file registered");
    for text in ["first", "second"] {
        review.add_line_comment(
            10,
            Comment::new(
                text.to_string(),
                CommentType::from_id("note"),
                Some(LineSide::New),
            ),
        );
    }
    let path = app
        .save_current_session_merging_external()
        .expect("session should save");
    let line_comment_rows = |app: &App| {
        app.line_annotations
            .iter()
            .filter(|a| matches!(a, AnnotatedLine::LineComment { .. }))
            .count()
    };
    let before = line_comment_rows(&app);

    let mut external =
        crate::persistence::storage::load_session(&path).expect("persisted session should load");
    external
        .get_file_mut(&PathBuf::from("a.rs"))
        .expect("file")
        .line_comments
        .get_mut(&10)
        .expect("line 10")
        .remove(0);
    let external_path =
        crate::persistence::storage::save_session(&external).expect("external session should save");
    std::fs::File::options()
        .write(true)
        .open(&external_path)
        .expect("open saved session")
        .set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(2))
        .expect("bump mtime");

    app.review_watch_interval = Some(std::time::Duration::from_millis(1));
    app.next_review_watch_at = std::time::Instant::now() - std::time::Duration::from_millis(1);
    let redraw = app.poll_persisted_session_changes();

    let remaining = &app.session.files[&PathBuf::from("a.rs")].line_comments[&10];
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].content, "second");
    assert!(redraw, "a partial line deletion must schedule a redraw");
    assert!(
        line_comment_rows(&app) < before,
        "the deleted comment must leave the annotation cache"
    );
}

/// An external `tuicr review clear` removes a hunk mark on disk. A TUI save
/// that also carries a local hunk mark must not write the cleared one back.
#[test]
fn should_not_resurrect_an_externally_cleared_hunk_mark_when_saving() {
    let _reviews = TestReviewsDir::new();
    let mut file = make_diff_file("a.rs", FileStatus::Modified, 1);
    file.hunks = vec![make_hunk(10, "base"), make_hunk(20, "local")];
    let keys = file.hunk_review_keys();
    let path = file.display_path().clone();
    let mut app = build_app_with_scripted_vcs(vec![file], ScriptedVcs::new());
    app.session
        .files
        .get_mut(&path)
        .unwrap()
        .reviewed_hunks
        .insert(keys[0].clone());
    let saved = app.save_current_session_merging_external().unwrap();

    let mut external = crate::persistence::storage::load_session(&saved).unwrap();
    external
        .files
        .get_mut(&path)
        .unwrap()
        .reviewed_hunks
        .clear();
    crate::persistence::storage::save_session(&external).unwrap();
    app.session
        .files
        .get_mut(&path)
        .unwrap()
        .reviewed_hunks
        .insert(keys[1].clone());
    app.save_current_session_merging_external().unwrap();

    let expected: std::collections::BTreeSet<String> = [keys[1].clone()].into_iter().collect();
    let on_disk = crate::persistence::storage::load_session(&saved).unwrap();
    assert_eq!(on_disk.files[&path].reviewed_hunks, expected);
    assert_eq!(app.session.files[&path].reviewed_hunks, expected);
    assert_eq!(
        app.persisted_session_snapshot.files[&path].reviewed_hunks,
        expected
    );
}

#[test]
fn should_refresh_symbolic_revision_range_in_place() {
    let _reviews = TestReviewsDir::new();
    let old = make_diff_file("a.rs", FileStatus::Modified, 1);
    let unchanged = make_diff_file("a.rs", FileStatus::Modified, 1);
    let added = make_diff_file("b.rs", FileStatus::Added, 2);
    let vcs = ScriptedVcs::new();
    vcs.push_resolved_range(ResolvedRevisionRange::from_owned_commit_ids(
        vec!["c1".to_string(), "c2".to_string(), "c3".to_string()],
        RevisionDiffTarget::CommitList,
    ));
    vcs.push_commit_range_diff(Ok(vec![unchanged.clone(), added.clone()]));
    let mut app = build_app_with_scripted_vcs(vec![old.clone()], vcs);
    app.session.add_diff_file(&old);
    app.session
        .get_file_mut(old.display_path())
        .expect("old file registered")
        .mark_reviewed();
    app.session.review_comments.push(crate::model::Comment::new(
        "keep me".to_string(),
        crate::model::CommentType::from_id("note"),
        None,
    ));
    app.diff_source = DiffSource::CommitRange(vec!["c1".to_string(), "c2".to_string()]);
    app.revision_review = Some(RevisionReview {
        range: ResolvedRevisionRange::from_owned_commit_ids(
            vec!["c1".to_string(), "c2".to_string()],
            RevisionDiffTarget::CommitList,
        ),
        draft_paths: Vec::new(),
        spec: Some("main..HEAD".to_string()),
    });
    app.review_commits = vec![make_commit_info("c2"), make_commit_info("c1")];
    app.commit_selection_range = Some((0, 1));
    app.session.commit_range = Some(vec!["c1".to_string(), "c2".to_string()]);

    let refresh = app
        .refresh_revision_range()
        .expect("refresh should resolve and reload");

    match refresh {
        RevisionRefresh::Reloaded {
            file_count,
            invalidated,
            added_commits,
        } => {
            assert_eq!(file_count, 2);
            assert_eq!(invalidated, 0);
            assert_eq!(added_commits, 1);
        }
        _ => panic!("expected a reloaded range"),
    }
    assert_eq!(
        app.diff_source,
        DiffSource::CommitRange(vec!["c1".to_string(), "c2".to_string(), "c3".to_string()])
    );
    assert!(
        app.session.is_file_reviewed(&PathBuf::from("a.rs")),
        "unchanged file lost its reviewed mark"
    );
    assert_eq!(app.session.review_comments.len(), 1, "comment was dropped");
    assert_eq!(
        app.session.commit_range,
        Some(vec!["c1".to_string(), "c2".to_string(), "c3".to_string()])
    );
    assert_eq!(
        app.review_commits.first().map(|commit| commit.id.as_str()),
        Some("c3"),
        "the commit selector did not learn the new head"
    );
    assert!(
        app.diff_files
            .iter()
            .any(|file| file.display_path() == &PathBuf::from("b.rs")),
        "new commit's file is missing from the refreshed diff"
    );
}

#[test]
fn should_reset_reviewed_mark_when_a_refreshed_file_changes() {
    let _reviews = TestReviewsDir::new();
    let old = make_diff_file("a.rs", FileStatus::Modified, 1);
    let changed = make_diff_file("a.rs", FileStatus::Modified, 2);
    let vcs = ScriptedVcs::new();
    vcs.push_resolved_range(ResolvedRevisionRange::from_owned_commit_ids(
        vec!["c1".to_string(), "c2".to_string(), "c3".to_string()],
        RevisionDiffTarget::CommitList,
    ));
    vcs.push_commit_range_diff(Ok(vec![changed]));
    let mut app = build_app_with_scripted_vcs(vec![old.clone()], vcs);
    app.session.add_diff_file(&old);
    app.session
        .get_file_mut(old.display_path())
        .expect("old file registered")
        .reviewed = true;
    app.diff_source = DiffSource::CommitRange(vec!["c1".to_string(), "c2".to_string()]);
    app.revision_review = Some(RevisionReview {
        range: ResolvedRevisionRange::from_owned_commit_ids(
            vec!["c1".to_string(), "c2".to_string()],
            RevisionDiffTarget::CommitList,
        ),
        draft_paths: Vec::new(),
        spec: Some("main..HEAD".to_string()),
    });
    app.review_commits = vec![make_commit_info("c2"), make_commit_info("c1")];
    app.commit_selection_range = Some((0, 1));

    let refresh = app.refresh_revision_range().expect("refresh should reload");

    match refresh {
        RevisionRefresh::Reloaded {
            invalidated,
            added_commits,
            ..
        } => {
            assert_eq!(invalidated, 1);
            assert_eq!(added_commits, 1);
        }
        _ => panic!("expected a reloaded range"),
    }
    assert!(
        !app.session.is_file_reviewed(&PathBuf::from("a.rs")),
        "a changed file kept its reviewed mark"
    );
}

#[test]
fn should_report_an_unchanged_revision_range() {
    let _reviews = TestReviewsDir::new();
    let old = make_diff_file("a.rs", FileStatus::Modified, 1);
    let vcs = ScriptedVcs::new();
    vcs.push_resolved_range(ResolvedRevisionRange::from_owned_commit_ids(
        vec!["c1".to_string(), "c2".to_string()],
        RevisionDiffTarget::CommitList,
    ));
    let mut app = build_app_with_scripted_vcs(vec![old], vcs);
    app.diff_source = DiffSource::CommitRange(vec!["c1".to_string(), "c2".to_string()]);
    app.revision_review = Some(RevisionReview {
        range: ResolvedRevisionRange::from_owned_commit_ids(
            vec!["c1".to_string(), "c2".to_string()],
            RevisionDiffTarget::CommitList,
        ),
        draft_paths: Vec::new(),
        spec: Some("main..HEAD".to_string()),
    });

    let refresh = app
        .refresh_revision_range()
        .expect("refresh should resolve");

    assert!(matches!(refresh, RevisionRefresh::Unchanged));
}

#[test]
fn should_not_refresh_a_review_without_a_revision_expression() {
    let _reviews = TestReviewsDir::new();
    let old = make_diff_file("a.rs", FileStatus::Modified, 1);
    let vcs = ScriptedVcs::new();
    let mut app = build_app_with_scripted_vcs(vec![old], vcs);
    app.diff_source = DiffSource::CommitRange(vec!["c1".to_string()]);

    let refresh = app.refresh_revision_range().expect("no-op refresh");

    assert!(matches!(refresh, RevisionRefresh::NotApplicable));
}

/// App opened on the commit range `old_ids`. `with_progress` seeds one comment
/// and one reviewed mark so a refresh's identity transition can be checked;
/// without it the session stays empty, as for a fresh `-r` with no prior review.
fn build_refreshable_app(
    old_files: Vec<DiffFile>,
    vcs: ScriptedVcs,
    old_ids: &[&str],
    with_progress: bool,
) -> App {
    let mut app = build_app_with_scripted_vcs(old_files.clone(), vcs);
    let old_ids: Vec<String> = old_ids.iter().map(|id| id.to_string()).collect();
    app.session.diff_source = SessionDiffSource::CommitRange;
    app.session.commit_range = Some(old_ids.clone());
    app.session.base_commit = old_ids.last().cloned().unwrap_or_default();
    if with_progress {
        if let Some(file) = old_files.first() {
            app.session
                .get_file_mut(file.display_path())
                .expect("initial file should be registered")
                .reviewed = true;
        }
        app.session.review_comments.push(Comment::new(
            "keep me".to_string(),
            CommentType::from_id("note"),
            None,
        ));
    }
    app.diff_source = DiffSource::CommitRange(old_ids.clone());
    app.revision_review = Some(RevisionReview {
        range: ResolvedRevisionRange::from_owned_commit_ids(
            old_ids.clone(),
            RevisionDiffTarget::CommitList,
        ),
        draft_paths: Vec::new(),
        spec: Some("main..HEAD".to_string()),
    });
    app.review_commits = old_ids
        .iter()
        .rev()
        .map(|id| make_commit_info(id))
        .collect();
    app.commit_selection_range = Some((0, app.review_commits.len().saturating_sub(1)));
    app.reset_persisted_session_tracking()
        .expect("old session should persist");
    app
}

fn refreshed_range(ids: &[&str]) -> ResolvedRevisionRange<'static> {
    ResolvedRevisionRange::from_owned_commit_ids(
        ids.iter().map(|id| id.to_string()).collect(),
        RevisionDiffTarget::CommitList,
    )
}

#[test]
fn should_refresh_a_narrowed_range_and_reopen_with_comments_and_marks() {
    let _reviews = TestReviewsDir::new();
    let old = make_diff_file("a.rs", FileStatus::Modified, 1);
    let vcs = ScriptedVcs::new();
    vcs.push_resolved_range(refreshed_range(&["c1", "c2", "c3", "c4"]));
    vcs.push_commit_range_diff(Ok(vec![
        make_diff_file("a.rs", FileStatus::Modified, 1),
        make_diff_file("b.rs", FileStatus::Added, 2),
    ]));
    let mut app = build_refreshable_app(vec![old], vcs, &["c1", "c2", "c3"], true);
    // The selector shows only c2..c3, a strict subset of the opened range.
    app.commit_selection_range = Some((0, 1));
    assert!(App::is_strict_commit_selection(
        app.commit_selection_range,
        app.review_commits.len()
    ));
    let old_path = app
        .session_path
        .clone()
        .expect("old session path should resolve");
    let (_tx, rx) = std::sync::mpsc::channel();
    app.diff_watch_reload = Some(DiffWatchReload {
        request: DiffWatchReloadRequest {
            diff_source: DiffSource::CommitRange(vec![
                "c1".to_string(),
                "c2".to_string(),
                "c3".to_string(),
            ]),
            commit_selection_range: app.commit_selection_range,
        },
        rx,
    });

    let refresh = app.refresh_revision_range().expect("refresh should reload");
    assert!(matches!(refresh, RevisionRefresh::Reloaded { .. }));

    let new_ids = vec![
        "c1".to_string(),
        "c2".to_string(),
        "c3".to_string(),
        "c4".to_string(),
    ];
    assert_eq!(
        app.commit_selection_range,
        Some((0, 3)),
        "the refresh did not reopen on the whole new range"
    );
    assert_eq!(
        app.session.commit_range.as_deref(),
        Some(new_ids.as_slice())
    );
    let new_path =
        crate::persistence::storage::session_path(&app.session).expect("new path should resolve");
    assert_ne!(old_path, new_path, "the refreshed range kept the old slug");
    assert_eq!(
        app.session_path.as_ref(),
        Some(&new_path),
        "the live session is not tracked under its new slug"
    );
    assert!(
        new_path.exists(),
        "the refreshed session was not saved under the new slug"
    );
    assert!(
        !old_path.exists(),
        "the previous slug's session file was left behind"
    );
    assert!(
        app.diff_watch_reload.is_none(),
        "a watch fetched against the old range survived the refresh"
    );

    let (_path, reopened) = crate::persistence::storage::load_latest_session_for_context(
        Path::new("/tmp"),
        Some("main"),
        "c4",
        SessionDiffSource::CommitRange,
        Some(&new_ids),
    )
    .expect("lookup should succeed")
    .expect("the refreshed range must reopen");
    assert!(
        reopened.is_file_reviewed(&PathBuf::from("a.rs")),
        "reopening the refreshed range lost the reviewed mark"
    );
    assert_eq!(
        reopened.review_comments.len(),
        1,
        "reopening the refreshed range lost the comment"
    );
    assert_eq!(
        reopened.commit_range.as_deref(),
        Some(new_ids.as_slice()),
        "the saved session kept the old range identity"
    );
}

#[test]
fn should_merge_a_session_already_saved_under_the_refreshed_slug() {
    let _reviews = TestReviewsDir::new();
    let old = make_diff_file("a.rs", FileStatus::Modified, 1);
    let vcs = ScriptedVcs::new();
    vcs.push_resolved_range(refreshed_range(&["c1", "c2", "c3"]));
    vcs.push_commit_range_diff(Ok(vec![
        make_diff_file("a.rs", FileStatus::Modified, 1),
        make_diff_file("b.rs", FileStatus::Added, 2),
    ]));
    // A previous process reviewed this exact range before the refresh.
    let mut existing = ReviewSession::new(
        PathBuf::from("/tmp"),
        "c3".to_string(),
        Some("main".to_string()),
        SessionDiffSource::CommitRange,
    );
    existing.commit_range = Some(vec!["c1".to_string(), "c2".to_string(), "c3".to_string()]);
    existing.add_diff_file(&make_diff_file("a.rs", FileStatus::Modified, 1));
    existing
        .get_file_mut(&PathBuf::from("a.rs"))
        .expect("existing file should be registered")
        .reviewed = true;
    existing.review_comments.push(Comment::new(
        "already there".to_string(),
        CommentType::from_id("note"),
        None,
    ));
    crate::persistence::storage::save_session(&existing).expect("existing session should save");

    let mut app = build_refreshable_app(vec![old], vcs, &["c1", "c2"], true);
    // The live session has the same file unmarked; the existing session's
    // mark is new information and must be adopted.
    app.session
        .get_file_mut(&PathBuf::from("a.rs"))
        .expect("live file should be registered")
        .reviewed = false;
    // Another writer added to the old file after the app's last poll.
    let old_path = app
        .session_path
        .clone()
        .expect("old session path should resolve");
    let mut external =
        crate::persistence::storage::load_session(&old_path).expect("old session should load");
    external.review_comments.push(Comment::new(
        "added externally".to_string(),
        CommentType::from_id("note"),
        None,
    ));
    crate::persistence::storage::save_session(&external).expect("external write should save");

    app.refresh_revision_range().expect("refresh should reload");

    let mut contents: Vec<_> = app
        .session
        .review_comments
        .iter()
        .map(|comment| comment.content.as_str())
        .collect();
    contents.sort_unstable();
    assert_eq!(
        contents,
        ["added externally", "already there", "keep me"],
        "the transition dropped a comment (its own, the existing slug's, or an external write)"
    );
    assert!(
        app.session.is_file_reviewed(&PathBuf::from("a.rs")),
        "the existing session's reviewed mark was not adopted"
    );
}

#[test]
fn should_clean_up_an_empty_refreshed_session_when_it_was_ephemeral() {
    let _reviews = TestReviewsDir::new();
    let old = make_diff_file("a.rs", FileStatus::Modified, 1);
    let vcs = ScriptedVcs::new();
    vcs.push_resolved_range(refreshed_range(&["c1", "c2", "c3"]));
    vcs.push_commit_range_diff(Ok(vec![make_diff_file("a.rs", FileStatus::Modified, 1)]));
    let mut app = build_refreshable_app(vec![old], vcs, &["c1", "c2"], false);
    let old_path = app
        .session_path
        .clone()
        .expect("old session path should resolve");
    assert!(
        app.ephemeral_session_paths.contains(&old_path),
        "the startup session was not tracked as ephemeral"
    );

    app.refresh_revision_range().expect("refresh should reload");
    let new_path = app
        .session_path
        .clone()
        .expect("new session path should resolve");
    assert!(
        app.ephemeral_session_paths.contains(&new_path),
        "the refreshed file would not be cleaned up on quit"
    );
    assert!(!app.ephemeral_session_paths.contains(&old_path));

    app.cleanup_empty_ephemeral_sessions()
        .expect("cleanup should succeed");
    assert!(
        !new_path.exists(),
        "an empty refreshed session file survived the quit cleanup"
    );
    let new_ids = vec!["c1".to_string(), "c2".to_string(), "c3".to_string()];
    let reopened = crate::persistence::storage::load_latest_session_for_context(
        Path::new("/tmp"),
        Some("main"),
        "c3",
        SessionDiffSource::CommitRange,
        Some(&new_ids),
    )
    .expect("lookup should succeed");
    assert!(
        reopened.is_none(),
        "the empty refreshed session was left in the registry"
    );
}
