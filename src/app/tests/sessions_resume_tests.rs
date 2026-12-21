//! Resuming a persisted review through the Sessions tab.
//!
//! These drive `sessions_tab_select` — the production entry point — against
//! sessions persisted in an isolated reviews dir. An earlier version called the
//! loaders directly through test-only wrappers; that passed while the dispatch
//! routed `WorkingTree` to the unstaged-only loader, so it guarded nothing.

use crate::app::*;
use crate::handler::{
    CommandAfterDispatch, WriteQuitKey, finish_write_quit, handle_export_and_quit,
};
use crate::input::Action;
use crate::model::FileStatus;
use crate::review_store::{SessionKind, SessionSummary};
use crate::vcs::traits::{ResolvedRevisionRange, RevisionDiffTarget, VcsType};
use std::sync::{Arc, Mutex};

/// Redirects persisted-session storage to a temp dir for the current thread.
struct TestReviewsDir {
    _dir: tempfile::TempDir,
}

impl TestReviewsDir {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("failed to create test reviews dir");
        crate::persistence::storage::set_test_reviews_dir(Some(dir.path().to_path_buf()));
        Self { _dir: dir }
    }
}

impl Drop for TestReviewsDir {
    fn drop(&mut self) {
        crate::persistence::storage::set_test_reviews_dir(None);
    }
}

/// What the app asked the VCS for, so tests can assert the diff was requested
/// the right way round rather than trusting the app's own bookkeeping.
#[derive(Default)]
struct VcsCalls {
    range_ids: Option<Vec<String>>,
    working_tree: usize,
    unstaged: usize,
    staged: usize,
    unstaged_changes: bool,
    draft_loads: Vec<Vec<PathBuf>>,
}

struct RecordingVcs {
    info: VcsInfo,
    commits: Vec<CommitInfo>,
    drafts: Vec<DiffFile>,
    calls: Arc<Mutex<VcsCalls>>,
}

impl VcsBackend for RecordingVcs {
    fn info(&self) -> &VcsInfo {
        &self.info
    }

    /// Stands in for a Git checkout (`VcsType::Git` in its info).
    fn working_copy_model(&self) -> WorkingCopyModel {
        WorkingCopyModel::StagingIndex
    }

    /// Non-empty: a `-w` review of a fully staged tree still has a diff.
    fn get_working_tree_diff(&self, _highlighter: &SyntaxHighlighter) -> Result<Vec<DiffFile>> {
        self.calls.lock().unwrap().working_tree += 1;
        Ok(vec![diff_file("worktree.py")])
    }

    /// Empty: the unstaged diff and the whole-working-tree diff differ, so
    /// routing to the wrong one is visible.
    fn get_unstaged_diff(&self, _highlighter: &SyntaxHighlighter) -> Result<Vec<DiffFile>> {
        self.calls.lock().unwrap().unstaged += 1;
        Err(TuicrError::NoChanges)
    }

    fn get_staged_diff(&self, _highlighter: &SyntaxHighlighter) -> Result<Vec<DiffFile>> {
        self.calls.lock().unwrap().staged += 1;
        Ok(vec![diff_file("staged.py")])
    }

    fn get_working_tree_with_commits_diff(
        &self,
        _commit_ids: &[String],
        _highlighter: &SyntaxHighlighter,
    ) -> Result<Vec<DiffFile>> {
        Ok(vec![diff_file("staged.py")])
    }

    /// Staged changes only, so the `-r -w` pane has one working-tree row.
    fn get_change_status(&self) -> Result<crate::vcs::traits::VcsChangeStatus> {
        Ok(crate::vcs::traits::VcsChangeStatus {
            staged: true,
            unstaged: self.calls.lock().unwrap().unstaged_changes,
        })
    }

    fn get_commits_info(&self, ids: &[String]) -> Result<Vec<CommitInfo>> {
        let mut out = Vec::new();
        for id in ids {
            match self.commits.iter().find(|c| &c.id == id) {
                Some(commit) => out.push(commit.clone()),
                None => {
                    return Err(TuicrError::VcsCommand(format!("Commit not found {id}")));
                }
            }
        }
        Ok(out)
    }

    fn get_recent_commits(&self, offset: usize, limit: usize) -> Result<Vec<CommitInfo>> {
        Ok(self
            .commits
            .iter()
            .skip(offset)
            .take(limit)
            .cloned()
            .collect())
    }

    fn get_commit_range_diff(
        &self,
        revision_range: &ResolvedRevisionRange<'_>,
        _highlighter: &SyntaxHighlighter,
    ) -> Result<Vec<DiffFile>> {
        self.calls.lock().unwrap().range_ids = Some(revision_range.commit_ids.to_vec());
        Ok(vec![diff_file("ranged.py")])
    }

    fn supports_revision_drafts(&self) -> bool {
        true
    }

    fn load_revision_draft_diff(
        &self,
        paths: &[PathBuf],
        _highlighter: &SyntaxHighlighter,
    ) -> Result<Vec<DiffFile>> {
        self.calls.lock().unwrap().draft_loads.push(paths.to_vec());
        let mut files = Vec::new();
        for path in paths {
            match self.drafts.iter().find(|file| file.display_path() == path) {
                Some(file) => files.push(file.clone()),
                None => {
                    return Err(TuicrError::InvalidInput(format!(
                        "Draft file '{}': expected an untracked file in the Git checkout",
                        path.display()
                    )));
                }
            }
        }
        Ok(files)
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

fn diff_file(path: &str) -> DiffFile {
    DiffFile {
        old_path: Some(PathBuf::from(path)),
        new_path: Some(PathBuf::from(path)),
        status: FileStatus::Modified,
        hunks: Vec::new(),
        is_binary: false,
        is_too_large: false,
        is_commit_message: false,
        content_hash: 0,
    }
}

fn draft_file(path: &str) -> DiffFile {
    DiffFile {
        old_path: None,
        new_path: Some(PathBuf::from(path)),
        status: FileStatus::Added,
        ..diff_file(path)
    }
}

fn commit(id: &str) -> CommitInfo {
    CommitInfo {
        id: id.to_string(),
        short_id: id.chars().take(7).collect(),
        branch_name: None,
        summary: format!("commit {id}"),
        body: None,
        author: "Test".to_string(),
        time: Utc::now(),
    }
}

/// App over `commits` (newest-first, as the selector displays them).
fn build_app(commits: Vec<CommitInfo>) -> (App, Arc<Mutex<VcsCalls>>) {
    build_app_with_drafts(commits, Vec::new())
}

fn build_app_with_drafts(
    commits: Vec<CommitInfo>,
    drafts: Vec<DiffFile>,
) -> (App, Arc<Mutex<VcsCalls>>) {
    let vcs_info = VcsInfo {
        root_path: PathBuf::from("/tmp"),
        head_commit: commits.first().map(|c| c.id.clone()).unwrap_or_default(),
        branch_name: Some("main".to_string()),
        vcs_type: VcsType::Git,
    };
    let session = ReviewSession::new(
        vcs_info.root_path.clone(),
        vcs_info.head_commit.clone(),
        vcs_info.branch_name.clone(),
        SessionDiffSource::WorkingTree,
    );
    let calls = Arc::new(Mutex::new(VcsCalls::default()));
    let app = App::build(
        Box::new(RecordingVcs {
            info: vcs_info.clone(),
            commits: commits.clone(),
            drafts,
            calls: Arc::clone(&calls),
        }),
        vcs_info,
        Theme::dark(),
        None,
        false,
        Vec::new(),
        session,
        DiffSource::WorkingTree,
        InputMode::CommitSelect,
        commits,
        None,
        None,
    )
    .expect("failed to build test app");
    (app, calls)
}

/// Persist a session and put its listing row in the Sessions tab, so
/// `sessions_tab_select` resolves it exactly as it would in the TUI.
fn stage_session(app: &mut App, session: ReviewSession) -> SessionSummary {
    let store = crate::review_store::ReviewStore::new();
    let session_ref = store.save_review(&session).expect("persist session");
    let summary = SessionSummary {
        session_ref,
        slug: "test@main/session".to_string(),
        kind: SessionKind::Local,
        updated_at: Utc::now(),
        comment_count: 1,
        reviewed_count: 0,
        has_review_marks: false,
        file_count: 1,
        anchor: "main".to_string(),
        active: false,
    };
    app.sessions_tab.apply_load(Ok(vec![summary.clone()]));
    summary
}

fn range_session(commit_ids: &[&str], branch: Option<&str>) -> ReviewSession {
    let mut session = ReviewSession::new(
        PathBuf::from("/tmp"),
        commit_ids.last().expect("non-empty range").to_string(),
        branch.map(str::to_string),
        SessionDiffSource::CommitRange,
    );
    session.commit_range = Some(commit_ids.iter().map(|id| id.to_string()).collect());
    session
}

#[test]
fn should_pass_stored_commit_order_through_unchanged_when_resuming() {
    // a range persisted oldest-first, as confirm_commit_selection_inner
    // writes it
    let _reviews = TestReviewsDir::new();
    let (mut app, calls) = build_app(vec![commit("ccc"), commit("bbb"), commit("aaa")]);
    stage_session(
        &mut app,
        range_session(&["aaa", "bbb", "ccc"], Some("main")),
    );

    // resumed through the production entry point
    app.sessions_tab_select().expect("resume should succeed");

    // the VCS sees oldest-first, so [0] is the base and last() the head.
    // Reversed, the diff renders additions as deletions.
    assert_eq!(
        calls.lock().unwrap().range_ids.clone(),
        Some(vec![
            "aaa".to_string(),
            "bbb".to_string(),
            "ccc".to_string()
        ]),
        "resume must not reverse the stored range"
    );
}

#[test]
fn should_restore_saved_draft_files_when_resuming_a_range_session() {
    // given a saved `-r … --file` review whose draft is still on disk
    let _reviews = TestReviewsDir::new();
    let (mut app, calls) = build_app_with_drafts(
        vec![commit("ccc"), commit("bbb"), commit("aaa")],
        vec![draft_file("notes-draft.txt")],
    );
    let mut saved = range_session(&["aaa", "bbb", "ccc"], Some("main"));
    saved.revision_draft_paths = vec![PathBuf::from("notes-draft.txt")];
    stage_session(&mut app, saved);

    // when resumed through the production entry point
    app.sessions_tab_select().expect("resume should succeed");

    // then the draft file and its path are back alongside the committed diff
    let paths: Vec<PathBuf> = app
        .diff_files
        .iter()
        .map(|file| file.display_path().clone())
        .collect();
    assert_eq!(
        paths,
        vec![PathBuf::from("ranged.py"), PathBuf::from("notes-draft.txt")]
    );
    assert_eq!(
        app.revision_draft_paths(),
        [PathBuf::from("notes-draft.txt")]
    );
    assert_eq!(
        app.session.revision_draft_paths,
        [PathBuf::from("notes-draft.txt")]
    );
    assert_eq!(
        calls.lock().unwrap().draft_loads,
        vec![vec![PathBuf::from("notes-draft.txt")]]
    );
    // Comments on a restored draft stay unscoped across commit selections.
    app.commit_selection_range = Some((1, 1));
    assert_eq!(
        app.commit_id_for_new_comment_on(Path::new("notes-draft.txt")),
        None
    );
}

#[test]
fn should_keep_other_drafts_and_warn_when_a_saved_draft_is_gone() {
    // given a saved review with one draft that vanished (and had a comment)
    // and one still present
    let _reviews = TestReviewsDir::new();
    let (mut app, _calls) = build_app_with_drafts(
        vec![commit("ccc"), commit("bbb"), commit("aaa")],
        vec![draft_file("notes-draft.txt")],
    );
    let mut saved = range_session(&["aaa", "bbb", "ccc"], Some("main"));
    saved.revision_draft_paths = vec![
        PathBuf::from("gone-draft.txt"),
        PathBuf::from("notes-draft.txt"),
    ];
    saved.add_diff_file(&draft_file("gone-draft.txt"));
    saved
        .get_file_mut(&PathBuf::from("gone-draft.txt"))
        .expect("gone draft registered")
        .add_file_comment(crate::model::Comment::new(
            "Gone draft comment".to_string(),
            crate::model::CommentType::default(),
            None,
        ));
    stage_session(&mut app, saved);

    // when resumed
    app.sessions_tab_select().expect("resume should succeed");

    // then only the valid draft is active, the missing path stays saved with
    // its stored comment, and the warning explains that comments are kept
    let paths: Vec<PathBuf> = app
        .diff_files
        .iter()
        .map(|file| file.display_path().clone())
        .collect();
    assert_eq!(
        paths,
        vec![PathBuf::from("ranged.py"), PathBuf::from("notes-draft.txt")]
    );
    assert_eq!(
        app.revision_draft_paths(),
        [PathBuf::from("notes-draft.txt")]
    );
    assert_eq!(
        app.session.revision_draft_paths,
        [
            PathBuf::from("gone-draft.txt"),
            PathBuf::from("notes-draft.txt")
        ]
    );
    assert_eq!(
        app.session.files[Path::new("gone-draft.txt")].comment_count(),
        1
    );
    let message = app
        .message
        .as_ref()
        .expect("expected a missing-draft warning");
    assert_eq!(message.message_type, MessageType::Warning);
    assert!(
        message.content.contains("Skipped saved draft")
            && message.content.contains("gone-draft.txt")
            && message.content.contains("saved comments kept"),
        "unexpected warning: {:?}",
        message.content
    );
}

#[test]
fn should_keep_skipped_saved_draft_on_save_and_restore_it_when_available() {
    // given a saved review whose missing draft was resumed, warned and saved
    let _reviews = TestReviewsDir::new();
    let (mut app, _calls) = build_app_with_drafts(
        vec![commit("ccc"), commit("bbb"), commit("aaa")],
        vec![draft_file("notes-draft.txt")],
    );
    let mut saved = range_session(&["aaa", "bbb", "ccc"], Some("main"));
    saved.revision_draft_paths = vec![
        PathBuf::from("gone-draft.txt"),
        PathBuf::from("notes-draft.txt"),
    ];
    saved.add_diff_file(&draft_file("gone-draft.txt"));
    saved
        .get_file_mut(&PathBuf::from("gone-draft.txt"))
        .expect("gone draft registered")
        .add_file_comment(crate::model::Comment::new(
            "Gone draft comment".to_string(),
            crate::model::CommentType::default(),
            None,
        ));
    stage_session(&mut app, saved);
    app.sessions_tab_select().expect("resume should succeed");
    app.save_current_session_merging_external()
        .expect("save skipped review");

    let scene_path = app.session_path.clone().expect("session path");
    let disk = crate::persistence::storage::load_session(&scene_path).expect("load saved");
    assert_eq!(
        disk.revision_draft_paths,
        [
            PathBuf::from("gone-draft.txt"),
            PathBuf::from("notes-draft.txt")
        ]
    );
    assert_eq!(disk.files[Path::new("gone-draft.txt")].comment_count(), 1);

    // when the skipped draft is back on disk and the review is resumed again
    let (mut restored, _calls) = build_app_with_drafts(
        vec![commit("ccc"), commit("bbb"), commit("aaa")],
        vec![draft_file("gone-draft.txt"), draft_file("notes-draft.txt")],
    );
    stage_session(&mut restored, disk);
    restored.sessions_tab_select().expect("resume restored");

    // then every saved draft loads again with its comment and no warning
    let paths: Vec<PathBuf> = restored
        .diff_files
        .iter()
        .map(|file| file.display_path().clone())
        .collect();
    assert_eq!(
        paths,
        vec![
            PathBuf::from("ranged.py"),
            PathBuf::from("gone-draft.txt"),
            PathBuf::from("notes-draft.txt")
        ]
    );
    assert_eq!(
        restored.session.revision_draft_paths,
        [
            PathBuf::from("gone-draft.txt"),
            PathBuf::from("notes-draft.txt")
        ]
    );
    assert_eq!(
        restored.session.files[Path::new("gone-draft.txt")].comment_count(),
        1
    );
    assert!(
        restored
            .message
            .as_ref()
            .is_none_or(|message| message.message_type != MessageType::Warning),
        "unexpected warning once the draft was back: {:?}",
        restored.message
    );
}

#[test]
fn should_keep_live_explicit_drafts_when_confirming_the_same_range() {
    // given a range review saved with alpha.txt whose live view names beta.txt
    // (as reopening `-r … --file beta.txt` does) before the session is saved
    let _reviews = TestReviewsDir::new();
    let (mut app, calls) = build_app_with_drafts(
        vec![commit("ccc"), commit("bbb"), commit("aaa")],
        vec![draft_file("alpha.txt"), draft_file("beta.txt")],
    );
    let mut saved = range_session(&["aaa", "bbb", "ccc"], Some("main"));
    saved.revision_draft_paths = vec![PathBuf::from("alpha.txt")];
    saved.add_diff_file(&draft_file("alpha.txt"));
    saved
        .get_file_mut(&PathBuf::from("alpha.txt"))
        .expect("alpha draft registered")
        .add_file_comment(crate::model::Comment::new(
            "Alpha comment".to_string(),
            crate::model::CommentType::default(),
            None,
        ));
    stage_session(&mut app, saved);
    app.sessions_tab_select().expect("resume range");
    let session_path = app.session_path.clone().expect("session path");

    app.session.revision_draft_paths = vec![PathBuf::from("beta.txt")];
    app.session.revision_replaced_draft_paths = vec![PathBuf::from("alpha.txt")];
    app.revision_review = Some(RevisionReview {
        range: ResolvedRevisionRange::from_owned_commit_ids(
            vec!["aaa".to_string(), "bbb".to_string(), "ccc".to_string()],
            RevisionDiffTarget::CommitList,
        ),
        draft_paths: vec![PathBuf::from("beta.txt")],
        spec: None,
    });
    assert_eq!(
        crate::persistence::storage::load_session(&session_path)
            .expect("load stale session")
            .revision_draft_paths,
        [PathBuf::from("alpha.txt")]
    );

    // when the same commits are confirmed from the Local commit selector
    app.commit_list = vec![commit("ccc"), commit("bbb"), commit("aaa")];
    app.commit_list_cursor = 0;
    app.commit_selection_range = Some((0, 2));
    app.confirm_commit_selection().expect("confirm range");

    // then the live explicit draft stays active and the session file catches up
    let paths: Vec<PathBuf> = app
        .diff_files
        .iter()
        .map(|file| file.display_path().clone())
        .collect();
    assert_eq!(
        paths,
        vec![PathBuf::from("ranged.py"), PathBuf::from("beta.txt")]
    );
    assert_eq!(app.revision_draft_paths(), [PathBuf::from("beta.txt")]);
    assert_eq!(
        app.session.revision_draft_paths,
        [PathBuf::from("beta.txt")]
    );
    assert_eq!(
        app.session.revision_replaced_draft_paths,
        [PathBuf::from("alpha.txt")]
    );
    assert_eq!(
        app.session.files[Path::new("alpha.txt")].comment_count(),
        1,
        "the replaced draft's saved comment stays in the session"
    );
    let saved =
        crate::persistence::storage::load_session(&session_path).expect("load saved session");
    assert_eq!(saved.revision_draft_paths, [PathBuf::from("beta.txt")]);
    assert_eq!(
        saved.revision_replaced_draft_paths,
        [PathBuf::from("alpha.txt")]
    );
    assert_eq!(saved.files[Path::new("alpha.txt")].comment_count(), 1);
    let message = app
        .message
        .as_ref()
        .expect("expected a replaced-draft warning");
    assert_eq!(message.message_type, MessageType::Warning);
    assert!(
        message.content.contains("Replaced saved draft 'alpha.txt'")
            && message
                .content
                .contains("saved comments remain in the session and export"),
        "unexpected warning: {:?}",
        message.content
    );
    assert_eq!(
        calls.lock().unwrap().draft_loads.last(),
        Some(&vec![PathBuf::from("beta.txt")])
    );
}

#[test]
fn should_warn_about_replaced_drafts_when_resuming_and_keep_their_comments() {
    // given a saved range review whose explicit `--file` list replaced alpha.txt
    let _reviews = TestReviewsDir::new();
    let (mut app, _calls) = build_app_with_drafts(
        vec![commit("ccc"), commit("bbb"), commit("aaa")],
        vec![draft_file("beta.txt")],
    );
    let mut saved = range_session(&["aaa", "bbb", "ccc"], Some("main"));
    saved.revision_draft_paths = vec![PathBuf::from("beta.txt")];
    saved.revision_replaced_draft_paths = vec![PathBuf::from("alpha.txt")];
    saved.add_diff_file(&draft_file("alpha.txt"));
    saved
        .get_file_mut(&PathBuf::from("alpha.txt"))
        .expect("replaced draft registered")
        .add_file_comment(crate::model::Comment::new(
            "Alpha comment".to_string(),
            crate::model::CommentType::default(),
            None,
        ));
    stage_session(&mut app, saved);

    // when resumed through the Sessions tab
    app.sessions_tab_select().expect("resume should succeed");

    // then only the live draft is shown, the replaced draft's comment stays
    // stored, and the warning explains that it remains in the session/export
    let paths: Vec<PathBuf> = app
        .diff_files
        .iter()
        .map(|file| file.display_path().clone())
        .collect();
    assert_eq!(
        paths,
        vec![PathBuf::from("ranged.py"), PathBuf::from("beta.txt")]
    );
    assert_eq!(
        app.session.revision_draft_paths,
        [PathBuf::from("beta.txt")]
    );
    assert_eq!(
        app.session.revision_replaced_draft_paths,
        [PathBuf::from("alpha.txt")]
    );
    assert_eq!(app.session.files[Path::new("alpha.txt")].comment_count(), 1);
    let message = app
        .message
        .as_ref()
        .expect("expected a replaced-draft warning");
    assert_eq!(message.message_type, MessageType::Warning);
    assert!(
        message.content.contains("Replaced saved draft 'alpha.txt'")
            && message
                .content
                .contains("saved comments remain in the session and export"),
        "unexpected warning: {:?}",
        message.content
    );
}

#[test]
fn should_resume_working_tree_session_through_the_working_tree_loader() {
    // a `-w` review whose changes are all staged, so the unstaged-only
    // diff is empty while the working-tree diff is not
    let _reviews = TestReviewsDir::new();
    let (mut app, calls) = build_app(vec![commit("ccc")]);
    stage_session(
        &mut app,
        ReviewSession::new(
            PathBuf::from("/tmp"),
            "ccc".to_string(),
            Some("main".to_string()),
            SessionDiffSource::WorkingTree,
        ),
    );

    app.sessions_tab_select().expect("resume should succeed");

    // the working-tree diff loaded, not the unstaged one
    let calls = calls.lock().unwrap();
    // The stage marks also read the unstaged diff, so check what loaded.
    assert_eq!(calls.working_tree, 1, "expected the working-tree diff");
    assert_eq!(app.diff_files.len(), 1);
    assert_eq!(
        app.diff_files[0].display_path(),
        &PathBuf::from("worktree.py"),
        "unstaged-only diff is the wrong source"
    );
    assert!(
        matches!(app.session.diff_source, SessionDiffSource::WorkingTree),
        "session source must survive resume or a different session is written"
    );
    assert_eq!(
        app.message, None,
        "a resumable review must not report an empty diff"
    );
}

#[test]
fn should_install_the_selected_session_not_one_matching_current_head() {
    // a review saved on another branch. The loaders resolve a session
    // from the *current* branch and HEAD, so resume must override their choice.
    let _reviews = TestReviewsDir::new();
    let (mut app, _) = build_app(vec![commit("ccc"), commit("bbb"), commit("aaa")]);
    let mut saved = range_session(&["aaa", "bbb", "ccc"], Some("feature/old"));
    saved.session_notes = Some("notes from the saved review".to_string());
    let summary = stage_session(&mut app, saved);

    app.sessions_tab_select().expect("resume should succeed");

    // the app holds the row that was picked, not a fresh session under
    // the current anchor
    assert_eq!(
        app.session.branch_name.as_deref(),
        Some("feature/old"),
        "resume installed a different session than the selected row"
    );
    assert_eq!(
        app.session.session_notes.as_deref(),
        Some("notes from the saved review"),
        "the selected session's saved state must survive resume"
    );
    assert_eq!(
        app.session_path.as_deref(),
        Some(summary.session_ref.path()),
        "further edits must write back to the selected session file"
    );
}

#[test]
fn should_report_a_range_whose_commits_are_gone() {
    // a session referencing a commit that no longer resolves, which is
    // what an amend or rebase leaves behind
    let _reviews = TestReviewsDir::new();
    let (mut app, calls) = build_app(vec![commit("ccc"), commit("bbb")]);
    stage_session(
        &mut app,
        range_session(&["aaa", "bbb", "ccc"], Some("main")),
    );

    app.sessions_tab_select().expect("resume should not error");

    // refused with a message, and no partial range loaded
    let message = app
        .message
        .as_ref()
        .expect("expected a user-facing refusal");
    assert_eq!(message.message_type, MessageType::Error);
    assert!(
        message.content.contains("aren't in the current history"),
        "unexpected refusal text: {:?}",
        message.content
    );
    assert!(
        calls.lock().unwrap().range_ids.is_none(),
        "a partially resolvable range must not reach the VCS"
    );
}

#[test]
fn should_resolve_commits_outside_the_recent_history_page() {
    // a range older than any page of recent commits. Direct id lookup
    // must find it; a paged history walk would report it as pruned.
    let _reviews = TestReviewsDir::new();
    let mut history: Vec<CommitInfo> = (0..40).map(|i| commit(&format!("c{i:02}"))).collect();
    history.push(commit("ancient"));
    let (mut app, calls) = build_app(history);
    stage_session(&mut app, range_session(&["ancient"], Some("main")));

    app.sessions_tab_select().expect("resume should succeed");

    assert_eq!(
        calls.lock().unwrap().range_ids.clone(),
        Some(vec!["ancient".to_string()]),
        "a commit outside the recent page must still resume"
    );
    assert!(app.message.is_none(), "{:?}", app.message);
}

#[test]
fn should_resume_a_pr_session_through_the_forge_open_path() {
    // A PR diff is fetched, not read from the checkout, so resume must reuse
    // the Pull Requests tab's open path rather than refusing.
    let _reviews = TestReviewsDir::new();
    let (mut app, calls) = build_app(vec![commit("ccc")]);
    let repository = crate::forge::traits::ForgeRepository::github("github.com", "owner", "repo");
    let mut session = ReviewSession::new(
        PathBuf::from("/tmp"),
        "deadbee".to_string(),
        None,
        SessionDiffSource::PullRequest,
    );
    session.pr_session_key = Some(crate::forge::traits::PrSessionKey::new(
        repository.clone(),
        7,
        "deadbee",
    ));
    let store = crate::review_store::ReviewStore::new();
    let session_ref = store.save_review(&session).expect("persist PR session");
    app.sessions_tab.apply_load(Ok(vec![SessionSummary {
        session_ref,
        slug: "gh:owner/repo/pr/7".to_string(),
        kind: SessionKind::Pr,
        updated_at: Utc::now(),
        comment_count: 1,
        reviewed_count: 0,
        has_review_marks: false,
        file_count: 1,
        anchor: "pr/7".to_string(),
        active: false,
    }]));

    app.sessions_tab_select().expect("resume should not error");

    // The forge fetch is in flight for the right PR, and no local diff was read.
    let request = app
        .pr_open_state
        .as_ref()
        .expect("expected a PR open to start");
    assert_eq!(request.pr_number, 7);
    assert_eq!(request.repository, repository);
    let calls = calls.lock().unwrap();
    assert_eq!(
        (calls.working_tree, calls.staged, calls.unstaged),
        (0, 0, 0)
    );
    assert!(calls.range_ids.is_none());
}

#[test]
fn should_report_a_pr_session_with_no_saved_pull_request() {
    let _reviews = TestReviewsDir::new();
    let (mut app, _) = build_app(vec![commit("ccc")]);
    app.sessions_tab.apply_load(Ok(vec![SessionSummary {
        session_ref: crate::review_store::SessionRef::from_path("/tmp/missing-pr.json"),
        slug: "gh:owner/repo/pr/9".to_string(),
        kind: SessionKind::Pr,
        updated_at: Utc::now(),
        comment_count: 1,
        reviewed_count: 0,
        has_review_marks: false,
        file_count: 1,
        anchor: "pr/9".to_string(),
        active: false,
    }]));

    app.sessions_tab_select().expect("select should not error");

    // A session file that cannot be read is reported, not silently ignored.
    assert!(app.message.is_some(), "expected a user-facing message");
    assert!(app.pr_open_state.is_none());
}

#[test]
fn should_point_pristine_sessions_at_the_flag_that_opens_them() {
    let _reviews = TestReviewsDir::new();
    let (mut app, calls) = build_app(vec![commit("ccc")]);
    stage_session(
        &mut app,
        ReviewSession::new(
            PathBuf::from("/tmp"),
            "pristine:ccc".to_string(),
            Some("main".to_string()),
            SessionDiffSource::Pristine,
        ),
    );

    app.sessions_tab_select().expect("select should not error");

    assert!(
        app.message
            .as_ref()
            .is_some_and(|m| m.content.contains("--all-files")),
        "expected guidance naming the flag, got {:?}",
        app.message
    );
    let calls = calls.lock().unwrap();
    assert_eq!(
        (calls.working_tree, calls.staged, calls.unstaged),
        (0, 0, 0)
    );
}

#[test]
fn should_point_file_sessions_at_the_flag_without_replacing_the_current_review() {
    let _reviews = TestReviewsDir::new();
    let (mut app, calls) = build_app(vec![commit("ccc")]);
    let current_session = serde_json::to_value(&app.session).unwrap();
    stage_session(
        &mut app,
        ReviewSession::new(
            PathBuf::from("/tmp"),
            "abcdef0123456789".to_string(),
            None,
            SessionDiffSource::File,
        ),
    );
    assert!(app.message.is_none());
    assert_eq!(app.session.diff_source, SessionDiffSource::WorkingTree);
    assert!(app.diff_files.is_empty());

    app.sessions_tab_select().expect("select should not error");

    assert!(
        app.message
            .as_ref()
            .is_some_and(|m| m.content.contains("--file <path>")),
        "expected file reopening guidance, got {:?}",
        app.message
    );
    assert_eq!(serde_json::to_value(&app.session).unwrap(), current_session);
    assert!(app.diff_files.is_empty());
    assert!(matches!(app.diff_source, DiffSource::WorkingTree));
    let calls = calls.lock().unwrap();
    assert_eq!(
        (calls.working_tree, calls.staged, calls.unstaged),
        (0, 0, 0)
    );
    assert!(calls.range_ids.is_none());
}

#[test]
fn should_hide_sessions_with_no_review_progress() {
    // an empty session, as a crashed TUI leaves behind, beside one
    // holding comments and one holding reviewed state
    let empty = SessionSummary {
        session_ref: crate::review_store::SessionRef::from_path("/tmp/empty.json"),
        slug: "repo@main/worktree/ccc".to_string(),
        kind: SessionKind::Local,
        updated_at: Utc::now(),
        comment_count: 0,
        reviewed_count: 0,
        has_review_marks: false,
        file_count: 1,
        anchor: "main".to_string(),
        active: false,
    };
    let commented = SessionSummary {
        comment_count: 7,
        slug: "repo@main/commits/aaa..ccc".to_string(),
        ..empty.clone()
    };
    let reviewed = SessionSummary {
        reviewed_count: 2,
        slug: "repo@main/worktree/bbb".to_string(),
        ..empty.clone()
    };
    // #1028 review: files reviewed on single commits only, none in total
    let reviewed_by_commit = SessionSummary {
        has_review_marks: true,
        slug: "repo@main/commits/ddd..eee".to_string(),
        ..empty.clone()
    };

    // the production predicate decides
    let kept: Vec<&str> = [&empty, &commented, &reviewed, &reviewed_by_commit]
        .into_iter()
        .filter(|s| App::is_resumable(s))
        .map(|s| s.slug.as_str())
        .collect();

    assert_eq!(
        kept,
        vec![
            "repo@main/commits/aaa..ccc",
            "repo@main/worktree/bbb",
            "repo@main/commits/ddd..eee"
        ],
        "a session with no comments and no reviewed files holds no progress"
    );
}

#[test]
fn should_delete_the_selected_session_file_and_row() {
    // given — one persisted session, listed on the tab
    let _reviews = TestReviewsDir::new();
    let (mut app, _calls) = build_app(vec![commit("aaa")]);
    let summary = stage_session(&mut app, range_session(&["aaa"], Some("main")));
    let path = summary.session_ref.path().to_path_buf();
    assert!(
        path.exists(),
        "fixture should have persisted a session file"
    );

    // when
    app.sessions_tab_delete_selected();

    // then — gone from disk and from the listing, no reload needed
    assert!(!path.exists(), "delete should remove the session file");
    assert!(app.sessions_tab.is_empty());
    assert!(
        crate::review_store::ReviewStore::new()
            .list_all_sessions()
            .expect("list")
            .is_empty(),
        "delete should prune the manifest entry too"
    );
}

#[test]
fn should_refuse_to_delete_a_session_open_in_another_tuicr() {
    // given — a running tuicr registers the session as open *after* the
    // tab listed it, so the row's cached `active` flag is still false
    let _reviews = TestReviewsDir::new();
    let (mut app, _calls) = build_app(vec![commit("aaa")]);
    let session = range_session(&["aaa"], Some("main"));
    let summary = stage_session(&mut app, session.clone());
    assert!(!summary.active);
    let path = summary.session_ref.path().to_path_buf();
    // pid 1 stands in for the other live tuicr: this process's own
    // registration is deliberately deletable from its Sessions tab.
    crate::persistence::storage::mark_session_active_for_pid_in_dir(
        &session,
        &path,
        &crate::persistence::storage::get_reviews_dir().expect("reviews dir"),
        1,
    )
    .expect("mark active");

    // when
    app.sessions_tab_delete_selected();

    // then — the owning process would just write it back, so refuse
    assert!(path.exists(), "an open session must survive");
    assert_eq!(app.sessions_tab.rows().len(), 1);
    assert!(
        app.message
            .as_ref()
            .is_some_and(|m| m.content.contains("close it first")),
        "expected guidance, got {:?}",
        app.message
    );
}

#[test]
fn should_drop_a_stale_row_for_good_when_its_file_is_already_gone() {
    // given — the session file vanished after the tab listed it
    let _reviews = TestReviewsDir::new();
    let (mut app, _calls) = build_app(vec![commit("aaa")]);
    let summary = stage_session(&mut app, range_session(&["aaa"], Some("main")));
    std::fs::remove_file(summary.session_ref.path()).expect("remove file");

    // when
    app.sessions_tab_delete_selected();

    // then — the row goes, and the manifest no longer lists it either, so
    // a reload (`a`, or reopening the tab) cannot bring it back
    assert!(app.sessions_tab.is_empty());
    assert!(
        crate::review_store::ReviewStore::new()
            .list_all_sessions()
            .expect("list")
            .is_empty()
    );
}

#[test]
fn should_confirm_before_deleting_and_return_to_the_selector() {
    // given — the cursor is on a session
    let _reviews = TestReviewsDir::new();
    let (mut app, _calls) = build_app(vec![commit("aaa")]);
    let summary = stage_session(&mut app, range_session(&["aaa"], Some("main")));
    let path = summary.session_ref.path().to_path_buf();
    app.target_tab = TargetTab::Sessions;

    // when — dd raises the prompt rather than deleting outright
    crate::handler::handle_commit_select_action(&mut app, Action::SessionsTabDelete);
    assert_eq!(app.input_mode, InputMode::Confirm);
    assert_eq!(app.pending_confirm, Some(ConfirmAction::DeleteSession));
    assert!(path.exists(), "the prompt must not delete anything yet");

    // and — declining keeps the session and stays in the selector
    crate::handler::handle_confirm_action(&mut app, Action::ConfirmNo);
    assert!(path.exists());
    assert_eq!(app.input_mode, InputMode::CommitSelect);
    assert!(!app.should_quit, "a delete prompt must not quit tuicr");

    // and — confirming deletes, still without quitting
    crate::handler::handle_commit_select_action(&mut app, Action::SessionsTabDelete);
    crate::handler::handle_confirm_action(&mut app, Action::ConfirmYes);
    assert!(!path.exists());
    assert_eq!(app.input_mode, InputMode::CommitSelect);
    assert!(!app.should_quit);
}

#[test]
fn should_keep_quit_prompts_quitting() {
    // given — the clipboard prompt, which shares the confirm plumbing
    let (mut app, _calls) = build_app(vec![commit("aaa")]);
    app.enter_confirm_mode(ConfirmAction::CopyAndQuit);

    // when
    crate::handler::handle_confirm_action(&mut app, Action::ConfirmNo);

    // then — routing delete through Confirm must not have broken this
    assert!(app.should_quit);
    assert_eq!(app.input_mode, InputMode::Normal);
}

#[test]
fn export_and_quit_stays_open_when_export_fails() {
    let (mut app, _calls) = build_app(vec![commit("aaa")]);

    handle_export_and_quit(&mut app);

    assert!(!app.should_quit);
    assert_eq!(
        app.message.as_ref().map(|message| message.content.as_str()),
        Some("No comments to export - skipping copy")
    );
}

#[test]
fn confirming_copy_and_quit_stays_open_when_export_fails() {
    let (mut app, _calls) = build_app(vec![commit("aaa")]);
    app.enter_confirm_mode(ConfirmAction::CopyAndQuit);

    crate::handler::handle_confirm_action(&mut app, Action::ConfirmYes);

    assert!(!app.should_quit);
    assert_eq!(app.input_mode, InputMode::Normal);
    assert_eq!(
        app.message.as_ref().map(|message| message.content.as_str()),
        Some("No comments to export - skipping copy")
    );
}

fn app_with_review_comment() -> App {
    let (mut app, _calls) = build_app(vec![commit("aaa")]);
    app.session.review_comments.push(crate::model::Comment::new(
        "looks off".to_string(),
        crate::model::CommentType::default(),
        None,
    ));
    app
}

#[test]
fn should_prompt_on_write_quit_when_copy_on_quit_is_ask() {
    // given
    let mut app = app_with_review_comment();
    app.copy_on_quit = CopyOnQuit::Ask;

    // when
    let after = finish_write_quit(&mut app, WriteQuitKey::Command);

    // then
    assert_eq!(after, CommandAfterDispatch::KeepMode);
    assert_eq!(app.input_mode, InputMode::Confirm);
    assert_eq!(app.pending_confirm, Some(ConfirmAction::CopyAndQuit));
    assert!(!app.should_quit);
}

#[test]
fn should_quit_without_prompt_when_copy_on_quit_is_never() {
    // given
    let mut app = app_with_review_comment();
    app.copy_on_quit = CopyOnQuit::Never;

    for key in [WriteQuitKey::Command, WriteQuitKey::ZZ] {
        app.should_quit = false;

        // when
        let after = finish_write_quit(&mut app, key);

        // then
        assert_eq!(after, CommandAfterDispatch::ExitCommandMode);
        assert!(app.should_quit);
        assert_ne!(app.input_mode, InputMode::Confirm);
        assert_eq!(app.pending_confirm, None);
    }
}

#[test]
fn should_quit_without_prompt_when_there_are_no_comments() {
    // given — an empty review never needs the clipboard, whatever the policy
    let (mut app, _calls) = build_app(vec![commit("aaa")]);
    app.copy_on_quit = CopyOnQuit::Ask;

    // when
    let after = finish_write_quit(&mut app, WriteQuitKey::Command);

    // then
    assert_eq!(after, CommandAfterDispatch::ExitCommandMode);
    assert!(app.should_quit);
    assert_ne!(app.input_mode, InputMode::Confirm);
}

#[test]
fn should_quit_without_prompt_when_every_comment_is_excluded_from_export() {
    // given
    let mut app = app_with_review_comment();
    app.copy_on_quit = CopyOnQuit::Ask;
    app.export.exclude_types = Some(vec![crate::model::CommentType::NONE_ID.to_string()]);

    // when
    let after = finish_write_quit(&mut app, WriteQuitKey::Command);

    // then
    assert_eq!(after, CommandAfterDispatch::ExitCommandMode);
    assert!(app.should_quit);
    assert_ne!(app.input_mode, InputMode::Confirm);
}

#[test]
fn should_export_to_stdout_on_write_quit_whatever_copy_on_quit_says() {
    for policy in [CopyOnQuit::Ask, CopyOnQuit::Always, CopyOnQuit::Never] {
        for key in [WriteQuitKey::Command, WriteQuitKey::ZZ] {
            // given — `--stdout` is an explicit request for the export
            let mut app = app_with_review_comment();
            app.output_to_stdout = true;
            app.copy_on_quit = policy;

            // when
            let after = finish_write_quit(&mut app, key);

            // then
            assert_eq!(after, CommandAfterDispatch::ExitCommandMode);
            assert!(app.pending_stdout_output.is_some(), "{policy:?} {key:?}");
            assert!(app.should_quit, "{policy:?} {key:?}");
            assert_eq!(app.pending_confirm, None);
        }
    }
}

#[test]
fn should_reveal_empty_sessions_only_when_toggled_on() {
    // given — one session with no comments and no reviewed files
    let _reviews = TestReviewsDir::new();
    let (mut app, _calls) = build_app(vec![commit("aaa")]);
    let store = crate::review_store::ReviewStore::new();
    store
        .save_review(&range_session(&["aaa"], Some("main")))
        .expect("persist session");

    // when — the default listing
    app.load_sessions_tab();

    // then — hidden, since there is no progress to resume
    assert!(app.sessions_tab.is_empty());
    assert!(!app.sessions_tab.show_empty());

    // when — `a` unhides so it can be cleaned up
    app.sessions_tab_toggle_show_empty();

    // then
    assert!(app.sessions_tab.show_empty());
    assert_eq!(app.sessions_tab.rows().len(), 1);

    // and — toggling back re-hides it
    app.sessions_tab_toggle_show_empty();
    assert!(app.sessions_tab.is_empty());
}

fn working_tree_session(source: SessionDiffSource) -> ReviewSession {
    ReviewSession::new(
        PathBuf::from("/tmp"),
        "ccc".to_string(),
        Some("main".to_string()),
        source,
    )
}

#[test]
fn should_drop_the_commit_pane_when_resuming_a_staged_review_after_a_range() {
    // given — a commit-range review with its inline pane
    let _reviews = TestReviewsDir::new();
    let (mut app, _) = build_app(vec![commit("ccc"), commit("bbb"), commit("aaa")]);
    stage_session(
        &mut app,
        range_session(&["aaa", "bbb", "ccc"], Some("main")),
    );
    app.sessions_tab_select().expect("resume range");
    assert_eq!(app.review_commits.len(), 3);

    // when — the staged review is opened next
    stage_session(&mut app, working_tree_session(SessionDiffSource::Staged));
    app.sessions_tab_select().expect("resume staged");

    // then — nothing of the old pane is left to stamp comments or drive `)`
    assert!(matches!(app.diff_source, DiffSource::Staged));
    assert!(app.review_commits.is_empty());
    assert_eq!(app.commit_selection_range, None);
    assert!(!app.show_commit_selector);
    assert!(app.range_diff_files.is_none());
    assert!(!app.has_review_commits());
    assert_eq!(app.commit_id_for_new_comment(), None);
}

#[test]
fn should_keep_the_open_review_when_the_resumed_session_has_nothing_to_load() {
    // given — a staged review is open and a saved Unstaged session is
    // selected while the unstaged diff is empty
    let _reviews = TestReviewsDir::new();
    let (mut app, _) = build_app(vec![commit("ccc")]);
    stage_session(&mut app, working_tree_session(SessionDiffSource::Staged));
    app.sessions_tab_select().expect("resume staged");
    let open_path = app.session_path.clone();

    // when
    stage_session(&mut app, working_tree_session(SessionDiffSource::Unstaged));
    app.sessions_tab_select().expect("resume unstaged");

    // then — the failed resume must not replace the active session
    assert!(matches!(app.session.diff_source, SessionDiffSource::Staged));
    assert_eq!(app.session_path, open_path);
    assert_eq!(
        app.message.as_ref().map(|m| m.content.as_str()),
        Some("No unstaged changes")
    );
}

#[test]
fn should_save_the_outgoing_session_when_switching_local_targets() {
    // given — a staged review with an unsaved reviewed mark
    let _reviews = TestReviewsDir::new();
    let (mut app, _) = build_app(vec![commit("ccc")]);
    stage_session(&mut app, working_tree_session(SessionDiffSource::Staged));
    app.sessions_tab_select().expect("resume staged");
    let outgoing_path = app.session_path.clone().expect("session path");
    mark_first_file_without_saving(&mut app);
    assert!(app.dirty);

    // when — another local target is opened
    stage_session(
        &mut app,
        working_tree_session(SessionDiffSource::WorkingTree),
    );
    app.sessions_tab_select().expect("resume working tree");

    // then — the mark reached disk and the new review starts clean
    let saved = crate::persistence::storage::load_session(&outgoing_path).expect("load");
    assert!(saved.files.values().any(|f| f.reviewed));
    assert!(!app.dirty);
}

#[test]
fn should_not_carry_dirty_into_the_session_that_replaces_it() {
    let _reviews = TestReviewsDir::new();
    let (mut app, _) = build_app(vec![commit("ccc")]);
    // an existing saved session, so tracking it saves nothing that would
    // clear the flag on its own
    crate::review_store::ReviewStore::new()
        .save_review(&app.session)
        .expect("persist session");
    app.dirty = true;

    app.reset_persisted_session_tracking().expect("reset");

    assert!(!app.dirty);
}

#[test]
fn should_restore_the_working_tree_rows_when_resuming_a_range_with_working_tree() {
    // given — a saved `-r -w` review; the range holds only real commits
    let _reviews = TestReviewsDir::new();
    let (mut app, _) = build_app(vec![commit("bbb"), commit("aaa")]);
    let mut saved = range_session(&["aaa", "bbb"], Some("main"));
    saved.diff_source = SessionDiffSource::StagedUnstagedAndCommits;
    stage_session(&mut app, saved);

    // when
    app.sessions_tab_select().expect("resume");

    // then — both Git rows sit above the commits, newest first
    let ids: Vec<&str> = app.review_commits.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(app.review_commits.len(), 4);
    assert!(App::is_unstaged_commit(&app.review_commits[0]), "{ids:?}");
    assert!(App::is_staged_commit(&app.review_commits[1]), "{ids:?}");
    assert_eq!(&ids[2..], ["bbb", "aaa"]);
    assert!(app.show_commit_selector);
    // and the stored range keeps real ids only
    assert_eq!(
        app.session.commit_range,
        Some(vec!["aaa".to_string(), "bbb".to_string()])
    );
}

#[test]
fn should_restore_the_unstaged_row_when_resuming_a_range_with_working_tree() {
    // given — a saved `-r -w` review while the tree has unstaged changes
    let _reviews = TestReviewsDir::new();
    let (mut app, calls) = build_app(vec![commit("bbb"), commit("aaa")]);
    calls.lock().unwrap().unstaged_changes = true;
    let mut saved = range_session(&["aaa", "bbb"], Some("main"));
    saved.diff_source = SessionDiffSource::StagedUnstagedAndCommits;
    stage_session(&mut app, saved);

    // when
    app.sessions_tab_select().expect("resume");

    // then — both working-tree rows sit above the commits
    assert_eq!(app.review_commits.len(), 4);
    assert!(App::is_unstaged_commit(&app.review_commits[0]));
    assert!(App::is_staged_commit(&app.review_commits[1]));
}

#[test]
fn should_keep_the_dirty_review_open_when_the_outgoing_save_fails() {
    // given — a dirty staged review whose session file became unreadable
    let _reviews = TestReviewsDir::new();
    let (mut app, _) = build_app(vec![commit("ccc")]);
    stage_session(&mut app, working_tree_session(SessionDiffSource::Staged));
    app.sessions_tab_select().expect("resume staged");
    let path = app.session_path.clone().expect("session path");
    mark_first_file_without_saving(&mut app);
    std::fs::write(&path, "not JSON").expect("corrupt");

    // when — another local target is confirmed
    app.commit_list = vec![commit("ccc")];
    app.commit_list_cursor = 0;
    app.commit_selection_range = None;
    let result = app.confirm_commit_selection();

    // then — the switch aborts and the unsaved mark stays in memory
    assert!(result.is_err());
    assert!(app.dirty);
    assert!(matches!(app.diff_source, DiffSource::Staged));
    assert!(app.session.files[Path::new("staged.py")].reviewed);
}

#[test]
fn should_keep_the_outgoing_mark_when_resuming_the_open_session() {
    // given — the open staged review has an unsaved reviewed mark
    let _reviews = TestReviewsDir::new();
    let (mut app, _) = build_app(vec![commit("ccc")]);
    stage_session(&mut app, working_tree_session(SessionDiffSource::Staged));
    app.sessions_tab_select().expect("resume staged");
    let path = app.session_path.clone().expect("session path");
    mark_first_file_without_saving(&mut app);

    // when — the Sessions row for that same review is selected
    app.sessions_tab_select().expect("resume same");
    app.save_current_session_merging_external().expect("save");

    // then — the mark survives in memory and on disk
    assert!(app.session.files[Path::new("staged.py")].reviewed);
    let disk = crate::persistence::storage::load_session(&path).expect("load");
    assert!(disk.files[Path::new("staged.py")].reviewed);
}

#[test]
fn should_return_focus_to_the_diff_when_a_local_switch_hides_the_focused_pane() {
    // given — a range review with keyboard focus on its inline pane
    let _reviews = TestReviewsDir::new();
    let (mut app, _) = build_app(vec![commit("ccc"), commit("bbb"), commit("aaa")]);
    stage_session(
        &mut app,
        range_session(&["aaa", "bbb", "ccc"], Some("main")),
    );
    app.sessions_tab_select().expect("resume range");
    app.focused_panel = FocusedPanel::CommitSelector;

    // when — the staged target replaces it
    app.enter_target_selector(TargetTab::Local)
        .expect("selector");
    assert!(App::is_staged_commit(
        &app.commit_list[app.commit_list_cursor]
    ));
    app.confirm_commit_selection().expect("confirm");

    // then — keys reach the diff, not the hidden empty selector
    assert!(!app.has_inline_commit_selector());
    assert_eq!(app.focused_panel, FocusedPanel::Diff);
}

/// Leaves the mark unsaved, as after a failed autosave.
fn mark_first_file_without_saving(app: &mut App) {
    let path = app.diff_files[0].display_path().clone();
    app.session.get_file_mut(&path).unwrap().mark_reviewed();
    app.dirty = true;
}

/// A dirty staged review (unsaved reviewed mark) with commits `bbb`, `aaa`
/// available for the next resume; returns its session file path.
fn dirty_staged_app() -> (App, PathBuf) {
    let (mut app, _) = build_app(vec![commit("bbb"), commit("aaa")]);
    stage_session(&mut app, working_tree_session(SessionDiffSource::Staged));
    app.sessions_tab_select().expect("resume staged");
    let path = app.session_path.clone().expect("session path");
    mark_first_file_without_saving(&mut app);
    assert!(app.dirty);
    (app, path)
}

fn target_sessions() -> Vec<(&'static str, ReviewSession)> {
    let mut with_working_tree = range_session(&["aaa", "bbb"], Some("main"));
    with_working_tree.diff_source = SessionDiffSource::StagedUnstagedAndCommits;
    vec![
        (
            "local",
            working_tree_session(SessionDiffSource::WorkingTree),
        ),
        ("range", range_session(&["aaa", "bbb"], Some("main"))),
        ("range+working tree", with_working_tree),
    ]
}

#[test]
fn should_save_the_outgoing_session_through_every_loader_once_the_switch_succeeds() {
    for (name, target) in target_sessions() {
        // given
        let _reviews = TestReviewsDir::new();
        let (mut app, outgoing_path) = dirty_staged_app();

        // when
        stage_session(&mut app, target);
        app.sessions_tab_select().expect("resume");

        // then
        let saved = crate::persistence::storage::load_session(&outgoing_path).expect("load");
        assert!(saved.files.values().any(|f| f.reviewed), "{name}");
        assert!(!app.dirty, "{name}");
    }
}

#[test]
fn should_not_save_the_outgoing_session_when_the_resume_finds_nothing_to_load() {
    // given — Unstaged resume hits NoChanges
    let _reviews = TestReviewsDir::new();
    let (mut app, outgoing_path) = dirty_staged_app();

    // when
    stage_session(&mut app, working_tree_session(SessionDiffSource::Unstaged));
    app.sessions_tab_select().expect("resume unstaged");

    // then — nothing was written and the unsaved mark is still pending
    let disk = crate::persistence::storage::load_session(&outgoing_path).expect("load");
    assert!(!disk.files.values().any(|f| f.reviewed));
    assert!(app.dirty);
    assert!(app.session.files[Path::new("staged.py")].reviewed);
}

#[test]
fn should_not_save_the_outgoing_session_when_a_resume_cannot_open_the_target() {
    // given — a range whose commits are gone, and a pristine session
    let _reviews = TestReviewsDir::new();
    let (mut app, outgoing_path) = dirty_staged_app();

    for target in [
        range_session(&["gone1", "gone2"], Some("main")),
        working_tree_session(SessionDiffSource::Pristine),
    ] {
        // when
        stage_session(&mut app, target);
        app.sessions_tab_select().expect("resume");

        // then
        let disk = crate::persistence::storage::load_session(&outgoing_path).expect("load");
        assert!(!disk.files.values().any(|f| f.reviewed));
        assert!(app.dirty);
    }
}

#[test]
fn should_keep_the_dirty_review_open_when_the_outgoing_save_fails_for_each_loader() {
    for (name, target) in target_sessions() {
        // given — the open session file became unreadable
        let _reviews = TestReviewsDir::new();
        let (mut app, path) = dirty_staged_app();
        stage_session(&mut app, target);
        std::fs::write(&path, "not JSON").expect("corrupt");

        // when
        let result = app.sessions_tab_select();

        // then — the switch aborts and the unsaved mark stays in memory
        assert!(result.is_err(), "{name}");
        assert!(app.dirty, "{name}");
        assert!(matches!(app.diff_source, DiffSource::Staged), "{name}");
    }
}

#[test]
fn should_move_focus_off_the_commit_pane_whenever_installing_a_single_commit_hides_it() {
    // given — the pane of a multi-commit review has focus
    let _reviews = TestReviewsDir::new();
    let (mut app, _) = build_app(vec![commit("bbb"), commit("aaa")]);
    app.focused_panel = FocusedPanel::CommitSelector;

    // when — a one-commit review is installed
    app.install_review_commits(vec![commit("aaa")], CommitSelectionStart::All)
        .expect("install");

    // then
    assert!(!app.show_commit_selector);
    assert_eq!(app.focused_panel, FocusedPanel::Diff);
}

#[test]
fn should_report_a_range_whose_changes_are_all_ignored_without_replacing_the_review() {
    // given — a loaded staged review and a range whose diff is empty
    let _reviews = TestReviewsDir::new();
    let (mut app, _) = build_app(vec![commit("ccc")]);
    stage_session(&mut app, working_tree_session(SessionDiffSource::Staged));
    app.sessions_tab_select().expect("resume staged");

    app.commit_list = vec![commit("ccc")];
    app.commit_selection_range = Some((0, 0));
    app.vcs = Box::new(NoChangesRangeVcs(app.vcs_info.clone()));

    // when
    let result = app.confirm_commit_selection();

    // then — a message, not a "Failed to load commits" error
    assert!(result.is_ok(), "{result:?}");
    assert_eq!(
        app.message.as_ref().map(|m| m.content.as_str()),
        Some("No changes in selected commits")
    );
    assert!(matches!(app.diff_source, DiffSource::Staged));
}

struct NoChangesRangeVcs(VcsInfo);

impl VcsBackend for NoChangesRangeVcs {
    fn info(&self) -> &VcsInfo {
        &self.0
    }
    fn get_working_tree_diff(&self, _: &SyntaxHighlighter) -> Result<Vec<DiffFile>> {
        Err(TuicrError::NoChanges)
    }
    fn get_commit_range_diff(
        &self,
        _: &ResolvedRevisionRange<'_>,
        _: &SyntaxHighlighter,
    ) -> Result<Vec<DiffFile>> {
        Err(TuicrError::NoChanges)
    }
    fn fetch_context_lines(
        &self,
        _: &Path,
        _: FileStatus,
        _: Option<&str>,
        _: u32,
        _: u32,
    ) -> Result<Vec<DiffLine>> {
        Ok(Vec::new())
    }
    fn file_line_count(&self, _: &Path, _: FileStatus, _: Option<&str>) -> Result<u32> {
        Ok(0)
    }
}

#[test]
fn should_keep_wrap_preference_when_confirming_a_commit_range() {
    let _reviews = TestReviewsDir::new();
    let (mut app, _calls) = build_app(vec![commit("bbb"), commit("aaa")]);
    app.diff_state.wrap_lines = true;
    app.commit_selection_range = Some((0, 1));

    app.confirm_commit_selection().expect("confirm range");

    assert!(matches!(app.diff_source, DiffSource::CommitRange(_)));
    assert!(app.diff_state.wrap_lines, "commit-range load reset wrap");
}

#[test]
fn should_keep_wrap_preference_when_loading_a_local_selection() {
    let _reviews = TestReviewsDir::new();
    let (mut app, _calls) = build_app(vec![commit("aaa")]);
    app.diff_state.wrap_lines = true;

    assert!(app.load_working_tree_selection().expect("load worktree"));

    assert!(app.diff_state.wrap_lines, "local selection reset wrap");
}

#[test]
fn should_keep_wrap_preference_when_loading_staged_unstaged_and_commits() {
    let _reviews = TestReviewsDir::new();
    let (mut app, _calls) = build_app(vec![commit("aaa")]);
    app.diff_state.wrap_lines = true;

    let loaded = app
        .load_staged_unstaged_and_commits_selection(vec!["aaa".to_string()], vec![commit("aaa")])
        .expect("load -r -w");

    assert!(loaded);
    assert!(
        matches!(app.diff_source, DiffSource::StagedUnstagedAndCommits(_)),
        "wrong source"
    );
    assert!(app.diff_state.wrap_lines, "-r -w load reset wrap");
}
