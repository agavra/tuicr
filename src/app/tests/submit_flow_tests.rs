//! Tests for the `:submit*` preflight / resolver / confirmation
//! orchestration. Driven through the App methods rather than the key
//! handlers so we exercise the state machine directly.
use crate::app::*;
use crate::forge::submit::{ResolverAction, SubmitEvent, UnmappableReason};
use crate::forge::traits::{
    ForgeRepository, PrSessionKey, PullRequestDetails, PullRequestInfo, PullRequestIssueComment,
    SubmitReceipts,
};
use crate::model::comment::{Comment, CommentLifecycleState, CommentType, LineContext};
use crate::model::diff_types::{DiffHunk, DiffLine, FileStatus, LineOrigin};
use crate::vcs::traits::{VcsChangeStatus, VcsType};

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

struct DummyVcs {
    info: VcsInfo,
}

impl VcsBackend for DummyVcs {
    fn info(&self) -> &VcsInfo {
        &self.info
    }
    fn get_working_tree_diff(&self, _h: &SyntaxHighlighter) -> Result<Vec<DiffFile>> {
        Err(TuicrError::NoChanges)
    }
    fn fetch_context_lines(
        &self,
        _p: &Path,
        _s: FileStatus,
        _ref_commit: Option<&str>,
        _start: u32,
        _end: u32,
    ) -> Result<Vec<DiffLine>> {
        Ok(Vec::new())
    }
    fn get_change_status(&self) -> Result<VcsChangeStatus> {
        Ok(VcsChangeStatus {
            staged: false,
            unstaged: false,
        })
    }
    fn file_line_count(&self, _p: &Path, _s: FileStatus, _ref_commit: Option<&str>) -> Result<u32> {
        Ok(0)
    }
}

fn make_pr_app_with_single_modified_file(file_path: &str) -> App {
    let vcs_info = VcsInfo {
        root_path: PathBuf::from("/tmp/repo"),
        head_commit: "abcdef0123".to_string(),
        branch_name: Some("feat".to_string()),
        vcs_type: VcsType::File,
    };
    let session = ReviewSession::new(
        vcs_info.root_path.clone(),
        vcs_info.head_commit.clone(),
        vcs_info.branch_name.clone(),
        SessionDiffSource::PullRequest,
    );
    let diff_file = DiffFile {
        old_path: Some(PathBuf::from(file_path)),
        new_path: Some(PathBuf::from(file_path)),
        status: FileStatus::Modified,
        hunks: vec![DiffHunk {
            header: "@@".to_string(),
            old_start: 1,
            old_count: 0,
            new_start: 1,
            new_count: 0,
            lines: vec![
                DiffLine {
                    origin: LineOrigin::Context,
                    content: "a".to_string(),
                    old_lineno: Some(10),
                    new_lineno: Some(10),
                    raw_content: None,
                    highlighted_spans: None,
                    stage: None,
                },
                DiffLine {
                    origin: LineOrigin::Addition,
                    content: "b".to_string(),
                    old_lineno: None,
                    new_lineno: Some(11),
                    raw_content: None,
                    highlighted_spans: None,
                    stage: None,
                },
            ],
        }],
        is_binary: false,
        is_too_large: false,
        is_commit_message: false,
        content_hash: 0,
    };
    let pr_source = PullRequestDiffSource {
        key: PrSessionKey::new(
            ForgeRepository::github("github.com", "agavra", "tuicr"),
            125,
            "abcdef0123".to_string(),
        ),
        base_sha: "0000".to_string(),
        title: "test pr".to_string(),
        url: "https://github.com/agavra/tuicr/pull/125".to_string(),
        head_ref_name: "feat".to_string(),
        base_ref_name: "main".to_string(),
        state: "OPEN".to_string(),
        closed: false,
        merged: false,
    };
    let mut app = App::build(
        Box::new(DummyVcs {
            info: vcs_info.clone(),
        }),
        vcs_info,
        Theme::dark(),
        None,
        false,
        vec![diff_file],
        session,
        DiffSource::PullRequest(Box::new(pr_source)),
        InputMode::Normal,
        Vec::new(),
        None,
        None,
    )
    .expect("build app");
    app.current_pr_head = Some("abcdef0123".to_string());
    app
}

fn line_comment(side: LineSide, new: Option<u32>, old: Option<u32>) -> Comment {
    let mut c = Comment::new(
        "body".to_string(),
        CommentType::from_id("issue"),
        Some(side),
    );
    c.line_context = Some(LineContext {
        new_line: new,
        old_line: old,
        content: String::new(),
    });
    c
}

fn add_line_comment(app: &mut App, path: &str, line: u32, comment: Comment) {
    let pb = PathBuf::from(path);
    let review = app.session.get_file_mut(&pb).expect("file in session");
    review.line_comments.entry(line).or_default().push(comment);
}

fn register_commit_message_file(app: &mut App, short_id: &str) -> DiffFile {
    let file = DiffFile {
        old_path: None,
        new_path: Some(DiffFile::commit_message_path(short_id)),
        status: FileStatus::Added,
        hunks: vec![DiffHunk {
            header: String::new(),
            old_start: 0,
            old_count: 0,
            new_start: 1,
            new_count: 3,
            lines: ["Subject", "", "Body"]
                .into_iter()
                .enumerate()
                .map(|(index, content)| DiffLine {
                    origin: LineOrigin::Context,
                    content: content.to_string(),
                    old_lineno: None,
                    new_lineno: Some(index as u32 + 1),
                    raw_content: None,
                    highlighted_spans: None,
                    stage: None,
                })
                .collect(),
        }],
        is_binary: false,
        is_too_large: false,
        is_commit_message: true,
        content_hash: 0,
    };
    app.session.add_diff_file(&file);
    file
}

fn deliver_matching_pr_threads_event(
    app: &mut App,
    threads: std::result::Result<Vec<crate::forge::remote_comments::RemoteReviewThread>, String>,
    summaries: std::result::Result<Vec<crate::forge::remote_comments::RemoteReviewSummary>, String>,
) {
    let (tx, rx) = std::sync::mpsc::channel();
    app.pr_threads_rx = Some(rx);
    app.forge_review_threads_loading = true;
    let pr_key = match &app.diff_source {
        DiffSource::PullRequest(pr) => pr.key.clone(),
        _ => panic!("expected PR mode"),
    };
    tx.send(PrThreadsEvent::Done {
        repository: pr_key.repository,
        pr_number: pr_key.number,
        head_sha: pr_key.head_sha,
        threads,
        summaries,
    })
    .unwrap();
}

#[test]
fn should_use_subset_head_sha_as_commit_id_when_inline_selector_is_strict_subset() {
    // Regression for HTTP 422 when reviewing a subset of commits: the
    // payload's `commit_id` must match the SHA the displayed diff was
    // computed against — using the cumulative PR head causes GitHub to
    // reject inline comments whose lines aren't in that diff.
    use crate::forge::traits::PullRequestCommit;

    let mut app = make_pr_app_with_single_modified_file("src/lib.rs");
    // Newest-first: [C3, C2, C1]. PR head SHA is C3 ("abcdef0123").
    app.pr_commits = vec![
        PullRequestCommit {
            oid: "abcdef0123".to_string(),
            short_oid: "abcdef0".to_string(),
            summary: "C3".to_string(),
            body: None,
            author: "me".to_string(),
            timestamp: None,
        },
        PullRequestCommit {
            oid: "deadbeef02".to_string(),
            short_oid: "deadbee".to_string(),
            summary: "C2".to_string(),
            body: None,
            author: "me".to_string(),
            timestamp: None,
        },
        PullRequestCommit {
            oid: "facecafe01".to_string(),
            short_oid: "facecaf".to_string(),
            summary: "C1".to_string(),
            body: None,
            author: "me".to_string(),
            timestamp: None,
        },
    ];
    // Strict subset: only middle commit C2 selected (start=1, end=1).
    app.commit_selection_range = Some((1, 1));
    app.applied_pr_context = app.pr_range_sha_pair();
    add_line_comment(
        &mut app,
        "src/lib.rs",
        11,
        Comment::new(
            "comment on C2".to_string(),
            CommentType::from_id("issue"),
            Some(LineSide::New),
        ),
    );

    app.start_submit(SubmitEvent::Comment);

    let state = app.submit_state.as_ref().expect("submit state");
    assert_eq!(
        state.commit_id, "deadbeef02",
        "subset → commit_id should be the newest selected commit (start_idx), not the PR head",
    );
    assert_eq!(
        state.base_commit_id.as_deref(),
        Some("facecafe01"),
        "subset → the old side is the parent of the oldest selected commit",
    );
}

#[test]
fn should_use_pr_head_sha_as_commit_id_when_full_commit_range_selected() {
    // Counterpart to the subset regression: full-range selection should
    // continue to use the cumulative PR head SHA.
    use crate::forge::traits::PullRequestCommit;

    let mut app = make_pr_app_with_single_modified_file("src/lib.rs");
    app.pr_commits = vec![
        PullRequestCommit {
            oid: "abcdef0123".to_string(),
            short_oid: "abcdef0".to_string(),
            summary: "C2".to_string(),
            body: None,
            author: "me".to_string(),
            timestamp: None,
        },
        PullRequestCommit {
            oid: "facecafe01".to_string(),
            short_oid: "facecaf".to_string(),
            summary: "C1".to_string(),
            body: None,
            author: "me".to_string(),
            timestamp: None,
        },
    ];
    app.commit_selection_range = Some((0, 1));
    add_line_comment(
        &mut app,
        "src/lib.rs",
        11,
        Comment::new(
            "comment".to_string(),
            CommentType::from_id("issue"),
            Some(LineSide::New),
        ),
    );

    app.start_submit(SubmitEvent::Comment);

    let state = app.submit_state.as_ref().expect("submit state");
    assert_eq!(state.commit_id, "abcdef0123");
    assert_eq!(
        state.base_commit_id, None,
        "full range → merge-base old side"
    );
}

#[test]
fn should_use_pr_base_as_old_side_when_subset_includes_the_oldest_commit() {
    use crate::forge::traits::PullRequestCommit;

    let mut app = make_pr_app_with_single_modified_file("src/lib.rs");
    let commit = |oid: &str| PullRequestCommit {
        oid: oid.to_string(),
        short_oid: oid[..7].to_string(),
        summary: oid.to_string(),
        body: None,
        author: "me".to_string(),
        timestamp: None,
    };
    app.pr_commits = vec![
        commit("abcdef0123"),
        commit("deadbeef02"),
        commit("facecafe01"),
    ];
    app.commit_selection_range = Some((1, 2));
    app.applied_pr_context = app.pr_range_sha_pair();
    let base_sha = match &app.diff_source {
        DiffSource::PullRequest(pr) => pr.base_sha.clone(),
        _ => unreachable!(),
    };
    add_line_comment(
        &mut app,
        "src/lib.rs",
        11,
        Comment::new(
            "comment".to_string(),
            CommentType::from_id("issue"),
            Some(LineSide::New),
        ),
    );

    app.start_submit(SubmitEvent::Comment);

    let state = app.submit_state.as_ref().expect("submit state");
    assert_eq!(state.base_commit_id.as_deref(), Some(base_sha.as_str()));
}

#[test]
fn should_anchor_line_comments_via_hashmap_key_when_line_context_missing() {
    // Regression: in production, comments are created via Comment::new
    // which does NOT populate line_context — the line lives only in the
    // line_comments HashMap key. Before the CommentAnchor refactor, the
    // mapper treated these as file-level and posted everything with
    // position 1 plus the "File-level:" body prefix.
    use crate::forge::submit::GhSide;

    let mut app = make_pr_app_with_single_modified_file("src/lib.rs");
    let bare = Comment::new(
        "real line comment".to_string(),
        CommentType::from_id("issue"),
        Some(LineSide::New),
    );
    assert!(bare.line_context.is_none(), "fixture contract");
    add_line_comment(&mut app, "src/lib.rs", 11, bare);

    app.start_submit(SubmitEvent::Comment);

    assert_eq!(app.input_mode, InputMode::SubmitConfirm);
    let state = app.submit_state.as_ref().expect("submit state");
    assert_eq!(state.mappable.len(), 1);
    let inline = &state.mappable[0];
    assert_eq!(inline.line, 11);
    assert_eq!(inline.side, GhSide::Right);
    assert!(
        !inline.body.contains("File-level:"),
        "regression: body should not be prefixed File-level (got: {})",
        inline.body
    );
}

#[test]
fn should_open_confirm_directly_when_all_comments_map() {
    // given a PR session with one mappable line comment
    let mut app = make_pr_app_with_single_modified_file("src/lib.rs");
    add_line_comment(
        &mut app,
        "src/lib.rs",
        11,
        line_comment(LineSide::New, Some(11), None),
    );
    // when
    app.start_submit(SubmitEvent::Comment);
    // then — went straight to confirmation, no resolver
    assert_eq!(app.input_mode, InputMode::SubmitConfirm);
    let state = app.submit_state.as_ref().expect("submit state");
    assert_eq!(state.mappable.len(), 1);
    assert!(state.unmappable.is_empty());
    assert_eq!(state.commit_id, "abcdef0123");
    assert_eq!(state.event, SubmitEvent::Comment);
}

#[test]
fn should_open_resolver_when_any_comment_is_unmappable() {
    // given a PR session with one mappable + one file-level on a
    // binary file (unmappable).
    let mut app = make_pr_app_with_single_modified_file("img.png");
    // mark file binary in diff_files
    app.diff_files[0].is_binary = true;
    // file-level comment in session
    let pb = PathBuf::from("img.png");
    let review = app.session.get_file_mut(&pb).expect("file in session");
    review.file_comments.push(Comment::new(
        "oof".to_string(),
        CommentType::from_id("note"),
        None,
    ));
    // when
    app.start_submit(SubmitEvent::Comment);
    // then — resolver entered with one unmappable
    assert_eq!(app.input_mode, InputMode::SubmitResolver);
    let state = app.submit_state.as_ref().expect("submit state");
    assert_eq!(state.unmappable.len(), 1);
    assert_eq!(state.unmappable[0].reason, UnmappableReason::BinaryFile);
    assert_eq!(state.resolver_choices.len(), 1);
    // Default action is MoveToSummary per spec
    assert_eq!(state.resolver_choices[0], ResolverAction::MoveToSummary);
}

#[test]
fn should_map_a_comment_on_a_file_only_in_the_selected_commit() {
    use crate::forge::submit::GhSide;

    // given a narrowed multi-commit PR whose displayed diff has a file the
    // cumulative cache lacks (the cache is stale or differs)
    let mut app = make_pr_app_with_single_modified_file("src/lib.rs");
    app.pr_commits = vec![
        pr_commit("abcdef0123"),
        pr_commit("deadbeef02"),
        pr_commit("facecafe01"),
    ];
    app.review_commits = app
        .pr_commits
        .iter()
        .map(pr_commit_to_commit_info)
        .collect();
    app.commit_selection_range = Some((1, 1));
    app.applied_pr_context = app.pr_range_sha_pair();
    app.range_diff_files = Some(app.diff_files.clone());
    let mut only = app.diff_files[0].clone();
    only.old_path = Some(PathBuf::from("src/only.rs"));
    only.new_path = Some(PathBuf::from("src/only.rs"));
    app.session.add_diff_file(&only);
    app.diff_files = vec![only];
    add_line_comment(
        &mut app,
        "src/only.rs",
        11,
        line_comment(LineSide::New, Some(11), None),
    );

    // when
    app.start_submit(SubmitEvent::Comment);

    // then the comment maps to the displayed file, at the subset's head
    let state = app.submit_state.as_ref().expect("submit state");
    assert!(state.unmappable.is_empty());
    assert_eq!(state.mappable.len(), 1);
    let inline = &state.mappable[0];
    assert_eq!(inline.path, PathBuf::from("src/only.rs"));
    assert_eq!(inline.line, 11);
    assert_eq!(inline.side, GhSide::Right);
    assert_eq!(state.commit_id, "deadbeef02");
}

/// A reload can land while the confirmation is open. Selection and diff then
/// agree again, but the anchors belong to the diff it replaced.
#[test]
fn should_not_submit_anchors_of_a_diff_replaced_while_confirming() {
    type Change = fn(&mut App);
    let cases: [(&str, bool, Change); 6] = [
        ("nothing changed", true, |_| {}),
        ("reset to the whole PR", false, |app| {
            app.commit_selection_range = Some((0, 2));
            app.applied_pr_context = None;
        }),
        ("another range", false, |app| {
            app.commit_selection_range = Some((2, 2));
            app.applied_pr_context = app.pr_range_sha_pair();
        }),
        ("selection without its diff", false, |app| {
            app.commit_selection_range = Some((0, 0));
        }),
        ("same revisions, other lines", false, |app| {
            app.diff_files[0].hunks[0].new_start += 1;
        }),
        ("reviewed marks only", true, |app| {
            app.session
                .get_file_mut(&PathBuf::from("src/lib.rs"))
                .unwrap()
                .reviewed = true;
        }),
    ];
    for (case, submits, change) in cases {
        let mut app = make_pr_app_with_single_modified_file("src/lib.rs");
        app.pr_commits = vec![
            pr_commit("abcdef0123"),
            pr_commit("deadbeef02"),
            pr_commit("facecafe01"),
        ];
        app.commit_selection_range = Some((1, 1));
        app.applied_pr_context = app.pr_range_sha_pair();
        add_line_comment(
            &mut app,
            "src/lib.rs",
            11,
            line_comment(LineSide::New, Some(11), None),
        );
        app.start_submit(SubmitEvent::Comment);
        assert_eq!(app.input_mode, InputMode::SubmitConfirm, "{case}");

        change(&mut app);
        app.confirm_submit();

        assert_eq!(app.pr_submit_state.is_some(), submits, "{case}");
        assert!(app.submit_state.is_none(), "{case}");
        assert_eq!(app.input_mode, InputMode::Normal, "{case}");
        let warned = app
            .message
            .as_ref()
            .is_some_and(|m| m.content.contains("the diff changed"));
        assert_eq!(warned, !submits, "{case}");
    }
}

/// The forge has the review, but a session reopened from disk would offer the
/// same comments again, so the failed save must not pass as plain success.
#[test]
fn should_warn_when_the_submit_receipt_cannot_be_saved() {
    let reviews = TestReviewsDir::new();
    let mut app = make_pr_app_with_single_modified_file("src/lib.rs");
    let not_a_dir = reviews._dir.path().join("file");
    std::fs::write(&not_a_dir, "").unwrap();
    crate::persistence::storage::set_test_reviews_dir(Some(not_a_dir));

    app.finish_pr_submit(
        make_in_flight(SubmitEvent::Comment, &["c1"], "abcdef0123", 0),
        Ok(make_response(9, "", "COMMENTED")),
    );

    let message = app.message.as_ref().expect("a message");
    assert_eq!(message.message_type, MessageType::Warning);
    assert!(message.content.contains("review #9"), "{}", message.content);
    assert!(
        message.content.contains("could not be saved locally"),
        "{}",
        message.content
    );
    assert!(app.dirty, "quitting must still offer to save");
}

#[test]
fn should_report_when_a_partial_receipt_cannot_be_saved() {
    let reviews = TestReviewsDir::new();
    let mut app = make_pr_app_with_single_modified_file("src/lib.rs");
    let posted = line_comment(LineSide::New, Some(11), None);
    let posted_id = posted.id.clone();
    add_line_comment(&mut app, "src/lib.rs", 11, posted);
    let not_a_dir = reviews._dir.path().join("file");
    std::fs::write(&not_a_dir, "").unwrap();
    crate::persistence::storage::set_test_reviews_dir(Some(not_a_dir));

    fail_submit_with(
        &mut app,
        make_in_flight(SubmitEvent::Comment, &[posted_id.as_str()], "abcdef0123", 0),
        SubmitReceipts {
            body_posted: false,
            comment_ids: vec![posted_id.clone()],
        },
    );

    let message = app.message.as_ref().expect("a message");
    assert_eq!(message.message_type, MessageType::Error);
    assert!(message.content.contains("HTTP 500"), "{}", message.content);
    assert!(
        message.content.contains("could not be saved locally"),
        "{}",
        message.content
    );
    assert!(app.dirty, "quitting must still offer to save");
}

/// The receipt of a PR that is no longer open goes to that PR's own session.
#[test]
fn should_report_when_a_late_receipt_cannot_be_saved_to_its_own_session() {
    for partial in [false, true] {
        let reviews = TestReviewsDir::new();
        let mut app = make_pr_app_with_single_modified_file("src/lib.rs");
        let mut in_flight = make_in_flight(SubmitEvent::Comment, &["c1"], "OLD_HEAD", 0);
        in_flight.pr_head_sha = "OLD_HEAD".to_string();
        let not_a_dir = reviews._dir.path().join("file");
        std::fs::write(&not_a_dir, "").unwrap();
        crate::persistence::storage::set_test_reviews_dir(Some(not_a_dir));

        if partial {
            let receipts = SubmitReceipts {
                body_posted: false,
                comment_ids: vec!["c1".to_string()],
            };
            fail_submit_with(&mut app, in_flight, receipts);
        } else {
            deliver_submit_result(&mut app, in_flight, 42);
        }

        let message = app.message.as_ref().expect("a message");
        assert_eq!(
            message.message_type,
            MessageType::Error,
            "partial={partial}"
        );
        assert!(
            message.content.contains("agavra/tuicr#125")
                && message.content.contains("could not be saved"),
            "{}",
            message.content
        );
    }
}

/// The previous diff stays on screen while a range loads, after its fetch
/// failed, and once every commit was deselected. Its comments must not be
/// anchored to the commits selected now.
#[test]
fn should_refuse_to_submit_unless_the_selected_commits_diff_is_displayed() {
    let narrowed = Some(("facecafe01".to_string(), "deadbeef02".to_string()));
    for (selection, applied, displayed) in [
        (Some((1, 1)), None, false),
        (Some((0, 0)), narrowed.clone(), false),
        (Some((0, 2)), narrowed.clone(), false),
        (None, narrowed.clone(), false),
        (Some((1, 1)), narrowed, true),
        (Some((0, 2)), None, true),
        (None, None, true),
    ] {
        let mut app = make_pr_app_with_single_modified_file("src/lib.rs");
        app.pr_commits = vec![
            pr_commit("abcdef0123"),
            pr_commit("deadbeef02"),
            pr_commit("facecafe01"),
        ];
        app.commit_selection_range = selection;
        app.applied_pr_context = applied.clone();
        add_line_comment(
            &mut app,
            "src/lib.rs",
            11,
            line_comment(LineSide::New, Some(11), None),
        );

        app.start_submit(SubmitEvent::Comment);

        let case = format!("selection {selection:?}, displayed {applied:?}");
        assert_eq!(app.submit_state.is_some(), displayed, "{case}");
        let warned = app
            .message
            .as_ref()
            .is_some_and(|m| m.content.contains("Select the commits again"));
        assert_eq!(warned, !displayed, "{case}");
    }
}

#[test]
fn should_resolve_commit_message_comments_missing_from_cumulative_pr_diff() {
    // given a single-commit view of a multi-commit PR
    let mut app = make_pr_app_with_single_modified_file("src/lib.rs");
    app.pr_commits = vec![pr_commit("abcdef0123"), pr_commit("deadbeef02")];
    app.review_commits = app
        .pr_commits
        .iter()
        .map(pr_commit_to_commit_info)
        .collect();
    app.commit_selection_range = Some((1, 1));
    app.applied_pr_context = app.pr_range_sha_pair();
    app.range_diff_files = Some(app.diff_files.clone());
    let file = register_commit_message_file(&mut app, "deadbee");
    let path = file.display_path().to_path_buf();
    app.diff_files.insert(0, file);
    let inline_comment = line_comment(LineSide::New, Some(11), None);
    let inline_id = inline_comment.id.clone();
    add_line_comment(&mut app, "src/lib.rs", 11, inline_comment);
    let mut comment = line_comment(LineSide::New, Some(1), None);
    comment.commit_id = Some("deadbeef02".to_string());
    add_line_comment(&mut app, path.to_str().unwrap(), 1, comment);

    // when
    app.start_submit(SubmitEvent::Comment);

    // then — the real inline anchor is unchanged; the message is not dropped
    assert_eq!(app.input_mode, InputMode::SubmitResolver);
    let state = app.submit_state.as_ref().expect("submit state");
    assert_eq!(state.mappable.len(), 1);
    assert_eq!(state.mappable[0].comment_id, inline_id);
    assert_eq!(state.unmappable.len(), 1);
    assert_eq!(state.unmappable[0].file, path);
    assert_eq!(state.unmappable[0].reason, UnmappableReason::CommitMessage);
}

#[test]
fn should_not_map_single_commit_pr_message_comments_inline() {
    // given a single-commit PR whose displayed diff contains the message
    let mut app = make_pr_app_with_single_modified_file("src/lib.rs");
    app.pr_commits = vec![pr_commit("abcdef0123")];
    let file = register_commit_message_file(&mut app, "abcdef0");
    let path = file.display_path().to_path_buf();
    app.diff_files.insert(0, file);
    add_line_comment(
        &mut app,
        path.to_str().unwrap(),
        1,
        line_comment(LineSide::New, Some(1), None),
    );

    // when
    app.start_submit(SubmitEvent::Comment);

    // then — the synthetic line never becomes a forge inline anchor
    assert!(app.range_diff_files.is_none());
    let state = app.submit_state.as_ref().expect("submit state");
    assert!(state.mappable.is_empty());
    assert_eq!(state.unmappable.len(), 1);
    assert_eq!(state.unmappable[0].file, path);
    assert_eq!(state.unmappable[0].reason, UnmappableReason::CommitMessage);
}

#[test]
fn should_order_commit_message_comments_oldest_first_then_by_anchor() {
    // given message comments saved out of line order on two PR commits
    let mut app = make_pr_app_with_single_modified_file("src/lib.rs");
    app.pr_commits = vec![pr_commit("abcdef0123"), pr_commit("deadbeef02")];
    for short_id in ["abcdef0", "deadbee"] {
        let file = register_commit_message_file(&mut app, short_id);
        let path = file.display_path();
        app.session
            .get_file_mut(path)
            .unwrap()
            .file_comments
            .push(Comment::new(
                "file".to_string(),
                CommentType::from_id("note"),
                None,
            ));
        for line in [3, 1] {
            add_line_comment(
                &mut app,
                path.to_str().unwrap(),
                line,
                Comment::new(
                    format!("line {line}"),
                    CommentType::from_id("note"),
                    Some(LineSide::New),
                ),
            );
        }
    }

    // when
    app.start_submit(SubmitEvent::Comment);

    // then
    let state = app.submit_state.as_ref().expect("submit state");
    let comments: Vec<_> = state
        .unmappable
        .iter()
        .map(|item| (item.file.to_str().unwrap(), item.comment.content.as_str()))
        .collect();
    assert_eq!(
        comments,
        vec![
            ("Commit Message (deadbee)", "file"),
            ("Commit Message (deadbee)", "line 1"),
            ("Commit Message (deadbee)", "line 3"),
            ("Commit Message (abcdef0)", "file"),
            ("Commit Message (abcdef0)", "line 1"),
            ("Commit Message (abcdef0)", "line 3"),
        ]
    );
}

#[test]
fn should_skip_locked_and_hidden_commit_message_comments() {
    // given only the older commit selected, plus a locked and a hidden draft
    let mut app = make_pr_app_with_single_modified_file("src/lib.rs");
    app.pr_commits = vec![pr_commit("abcdef0123"), pr_commit("deadbeef02")];
    app.review_commits = app
        .pr_commits
        .iter()
        .map(pr_commit_to_commit_info)
        .collect();
    app.commit_selection_range = Some((1, 1));
    app.applied_pr_context = app.pr_range_sha_pair();
    let hidden_file = register_commit_message_file(&mut app, "abcdef0");
    let mut hidden = line_comment(LineSide::New, Some(1), None);
    hidden.commit_id = Some("abcdef0123".to_string());
    add_line_comment(
        &mut app,
        hidden_file.display_path().to_str().unwrap(),
        1,
        hidden,
    );
    let file = register_commit_message_file(&mut app, "deadbee");
    let path = file.display_path();
    let mut locked = line_comment(LineSide::New, Some(1), None);
    locked.lifecycle_state = CommentLifecycleState::Submitted;
    add_line_comment(&mut app, path.to_str().unwrap(), 1, locked);
    let visible = line_comment(LineSide::New, Some(3), None);
    let visible_id = visible.id.clone();
    add_line_comment(&mut app, path.to_str().unwrap(), 3, visible);

    // when
    app.start_submit(SubmitEvent::Comment);

    // then — message comments use the same draft/visibility filter as files
    let state = app.submit_state.as_ref().expect("submit state");
    assert!(state.mappable.is_empty());
    assert_eq!(state.unmappable.len(), 1);
    assert_eq!(state.unmappable[0].comment.id, visible_id);
}

#[test]
fn should_skip_locked_comments_during_preflight() {
    // given a single locked comment
    let mut app = make_pr_app_with_single_modified_file("src/lib.rs");
    let mut c = line_comment(LineSide::New, Some(11), None);
    c.lifecycle_state = CommentLifecycleState::Submitted;
    add_line_comment(&mut app, "src/lib.rs", 11, c);
    // when
    app.start_submit(SubmitEvent::Comment);
    // then — preflight aborted with the "nothing to submit" warning
    assert_eq!(app.input_mode, InputMode::Normal);
    assert!(app.submit_state.is_none());
}

#[test]
fn should_warn_when_no_local_drafts_exist() {
    // given a PR session with zero comments
    let mut app = make_pr_app_with_single_modified_file("src/lib.rs");
    // when
    app.start_submit(SubmitEvent::Comment);
    // then
    assert_eq!(app.input_mode, InputMode::Normal);
    assert!(app.submit_state.is_none());
}

#[test]
fn should_allow_bare_approve_through_action_picker_with_no_comments() {
    // Regression: bare `:submit` → picker → cursor on Approve → Enter
    // should NOT warn "Nothing to submit". Approve is the one event
    // meaningful with no comments. Picker uses skip_confirm = true, so
    // the flow goes straight to network dispatch.
    let mut app = make_pr_app_with_single_modified_file("src/lib.rs");
    app.start_submit_action_picker();
    // Walk cursor to the Approve row (index 1).
    app.submit_picker_cursor_down();
    assert_eq!(app.submit_picker_cursor, 1);
    app.submit_picker_confirm();
    // No warning was emitted; the network call was dispatched.
    assert_eq!(app.input_mode, InputMode::Normal);
    assert!(app.submit_state.is_none());
    assert!(
        app.pr_submit_state.is_some(),
        "picker-confirm should dispatch when Approve is bare-allowed"
    );
}

#[test]
fn should_allow_bare_approve_without_any_comments() {
    // Approve is the one event meaningful with no comments (a plain
    // LGTM). Preflight should proceed; the user lands in the confirm
    // modal with zero mappable + zero unmappable.
    let mut app = make_pr_app_with_single_modified_file("src/lib.rs");
    app.start_submit(SubmitEvent::Approve);
    assert_eq!(app.input_mode, InputMode::SubmitConfirm);
    let state = app.submit_state.as_ref().expect("submit state");
    assert!(state.mappable.is_empty());
    assert!(state.unmappable.is_empty());
    assert_eq!(state.event, SubmitEvent::Approve);
}

#[test]
fn should_warn_when_submitting_without_pr_mode() {
    // given an app NOT in PR mode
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
    let mut app = App::build(
        Box::new(DummyVcs {
            info: vcs_info.clone(),
        }),
        vcs_info,
        Theme::dark(),
        None,
        false,
        Vec::new(),
        session,
        DiffSource::WorkingTree,
        InputMode::Normal,
        Vec::new(),
        None,
        None,
    )
    .expect("build app");
    // when
    app.start_submit(SubmitEvent::Comment);
    // then
    assert_eq!(app.input_mode, InputMode::Normal);
    assert!(app.submit_state.is_none());
}

#[test]
fn should_allow_only_comment_submit_when_pr_is_closed_or_merged() {
    for (closed, merged) in [(true, false), (true, true)] {
        for event in [
            SubmitEvent::Approve,
            SubmitEvent::RequestChanges,
            SubmitEvent::Draft,
        ] {
            // given a closed or merged PR with a comment
            let mut app = make_pr_app_with_single_modified_file("src/lib.rs");
            if let DiffSource::PullRequest(pr) = &mut app.diff_source {
                pr.closed = closed;
                pr.merged = merged;
            }
            add_line_comment(
                &mut app,
                "src/lib.rs",
                11,
                line_comment(LineSide::New, Some(11), None),
            );
            // when a vote or a pending review is submitted
            app.start_submit(event);
            // then it is refused
            assert_eq!(app.input_mode, InputMode::Normal, "{event:?}");
            assert!(app.submit_state.is_none(), "{event:?}");
            let msg = app.message.as_ref().expect("expected warning message");
            assert!(
                msg.content.contains("Cannot submit"),
                "got: {:?}",
                msg.content
            );
        }

        // given the same PR
        let mut app = make_pr_app_with_single_modified_file("src/lib.rs");
        if let DiffSource::PullRequest(pr) = &mut app.diff_source {
            pr.closed = closed;
            pr.merged = merged;
        }
        add_line_comment(
            &mut app,
            "src/lib.rs",
            11,
            line_comment(LineSide::New, Some(11), None),
        );
        // when a comment review is submitted
        app.start_submit(SubmitEvent::Comment);
        // then it reaches the confirm modal
        assert_eq!(app.input_mode, InputMode::SubmitConfirm);
        let state = app.submit_state.as_ref().expect("submit state");
        assert_eq!(state.mappable.len(), 1);
        assert_eq!(state.event, SubmitEvent::Comment);
    }
}

#[test]
fn should_cancel_submit_clears_state_and_returns_to_normal() {
    let mut app = make_pr_app_with_single_modified_file("src/lib.rs");
    add_line_comment(
        &mut app,
        "src/lib.rs",
        11,
        line_comment(LineSide::New, Some(11), None),
    );
    app.start_submit(SubmitEvent::Comment);
    // when
    app.cancel_submit();
    // then
    assert_eq!(app.input_mode, InputMode::Normal);
    assert!(app.submit_state.is_none());
}

#[test]
fn should_toggle_resolver_action_between_move_and_omit() {
    let mut app = make_pr_app_with_single_modified_file("img.png");
    app.diff_files[0].is_binary = true;
    let pb = PathBuf::from("img.png");
    let review = app.session.get_file_mut(&pb).expect("file in session");
    review.file_comments.push(Comment::new(
        "a".to_string(),
        CommentType::from_id("note"),
        None,
    ));
    review.file_comments.push(Comment::new(
        "b".to_string(),
        CommentType::from_id("note"),
        None,
    ));
    app.start_submit(SubmitEvent::Comment);
    // when — toggle row 0
    app.submit_resolver_toggle();
    // then
    let state = app.submit_state.as_ref().unwrap();
    assert_eq!(state.resolver_choices[0], ResolverAction::Omit);
    assert_eq!(state.resolver_choices[1], ResolverAction::MoveToSummary);
    // when toggle again
    app.submit_resolver_toggle();
    let state = app.submit_state.as_ref().unwrap();
    assert_eq!(state.resolver_choices[0], ResolverAction::MoveToSummary);
}

#[test]
fn should_advance_from_resolver_to_confirm() {
    let mut app = make_pr_app_with_single_modified_file("img.png");
    app.diff_files[0].is_binary = true;
    let pb = PathBuf::from("img.png");
    let review = app.session.get_file_mut(&pb).expect("file in session");
    review.file_comments.push(Comment::new(
        "a".to_string(),
        CommentType::from_id("note"),
        None,
    ));
    app.start_submit(SubmitEvent::Comment);
    assert_eq!(app.input_mode, InputMode::SubmitResolver);
    // when
    app.submit_resolver_advance();
    // then
    assert_eq!(app.input_mode, InputMode::SubmitConfirm);
}

#[test]
fn should_skip_confirm_modal_when_action_picker_dispatches_with_no_unmappable() {
    // Bare `:submit` → action picker → pick Comment → directly dispatch
    // the network call without SubmitConfirm. submit_state is cleared
    // and pr_submit_state populated, same end state as the explicit
    // `:submit comment` + [y] flow.
    let mut app = make_pr_app_with_single_modified_file("src/lib.rs");
    add_line_comment(
        &mut app,
        "src/lib.rs",
        11,
        line_comment(LineSide::New, Some(11), None),
    );

    app.start_submit_action_picker();
    assert_eq!(app.input_mode, InputMode::SubmitActionPicker);
    app.submit_picker_confirm();

    assert_eq!(app.input_mode, InputMode::Normal);
    assert!(app.submit_state.is_none());
    assert!(app.pr_submit_state.is_some());
}

#[test]
fn should_route_picker_through_resolver_then_skip_confirm() {
    // Bare `:submit` picker with one unmappable comment → resolver
    // appears → `s` advances and dispatches the network call directly,
    // bypassing SubmitConfirm. skip_confirm is the flag that makes
    // submit_resolver_advance bypass the confirm modal.
    let mut app = make_pr_app_with_single_modified_file("img.png");
    app.diff_files[0].is_binary = true;
    let pb = PathBuf::from("img.png");
    let review = app.session.get_file_mut(&pb).expect("file in session");
    review.file_comments.push(Comment::new(
        "binary art".to_string(),
        CommentType::from_id("note"),
        None,
    ));

    app.start_submit_action_picker();
    app.submit_picker_cursor = 0; // Comment
    app.submit_picker_confirm();

    // Picker dispatched → resolver visible because the comment is
    // unmappable, but the underlying skip_confirm flag is set.
    assert_eq!(app.input_mode, InputMode::SubmitResolver);
    let state = app.submit_state.as_ref().expect("submit state");
    assert!(state.skip_confirm);

    // Advance from resolver → goes straight to network call, no
    // SubmitConfirm.
    app.submit_resolver_advance();
    assert_eq!(app.input_mode, InputMode::Normal);
    assert!(app.submit_state.is_none());
    assert!(app.pr_submit_state.is_some());
}

#[test]
fn should_dispatch_async_submit_on_confirm_and_clear_modal_state() {
    // given a PR session with one mappable line comment
    let mut app = make_pr_app_with_single_modified_file("src/lib.rs");
    add_line_comment(
        &mut app,
        "src/lib.rs",
        11,
        line_comment(LineSide::New, Some(11), None),
    );
    app.start_submit(SubmitEvent::Comment);
    // when
    app.confirm_submit();
    // then — PR 6: confirmation modal disappears immediately; the
    // background thread is running with state captured on
    // pr_submit_state so the spinner has something to render.
    assert_eq!(app.input_mode, InputMode::Normal);
    assert!(app.submit_state.is_none());
    assert!(
        app.pr_submit_state.is_some(),
        "spawn_pr_submit should populate pr_submit_state"
    );
    assert!(app.pr_submit_rx.is_some(), "rx must be present in-flight");
}

#[test]
fn should_confirm_azure_draft_selected_in_picker_after_resolving_comments() {
    let mut app = make_pr_app_with_single_modified_file("img.png");
    let DiffSource::PullRequest(pr) = &mut app.diff_source else {
        panic!("expected a PR");
    };
    pr.key.repository = ForgeRepository::azure("dev.azure.com", "octo/project", "demo");
    app.diff_files[0].is_binary = true;
    app.session
        .get_file_mut(&PathBuf::from("img.png"))
        .unwrap()
        .file_comments
        .push(Comment::new(
            "binary art".to_string(),
            CommentType::from_id("note"),
            None,
        ));

    app.start_submit_action_picker();
    app.submit_picker_cursor_up();
    app.submit_picker_confirm();

    assert_eq!(app.input_mode, InputMode::SubmitResolver);
    let state = app.submit_state.as_ref().unwrap();
    assert_eq!(state.event, SubmitEvent::Draft);
    assert!(!state.skip_confirm);
    app.submit_resolver_advance();
    assert_eq!(app.input_mode, InputMode::SubmitConfirm);
    assert!(app.pr_submit_state.is_none());
}

fn make_in_flight(
    event: SubmitEvent,
    comment_ids: &[&str],
    head_sha: &str,
    moved_to_summary_count: usize,
) -> SubmitInFlightState {
    let mappable = comment_ids
        .iter()
        .enumerate()
        .map(|(i, id)| crate::forge::submit::InlineComment {
            path: PathBuf::from("src/lib.rs"),
            line: 11 + i as u32,
            side: crate::forge::submit::GhSide::Right,
            counterpart_line: None,
            start_line: None,
            start_side: None,
            range_anchors: None,
            old_path: None,
            body: "x".to_string(),
            comment_id: (*id).to_string(),
        })
        .collect();
    SubmitInFlightState {
        event,
        mappable,
        summary_comment_ids: Vec::new(),
        review_comment_ids: Vec::new(),
        moved_to_summary_count,
        head_sha_snapshot: head_sha.to_string(),
        pr_head_sha: "abcdef0123".to_string(),
        repository: ForgeRepository::github("github.com", "agavra", "tuicr"),
        pr_number: 125,
        started_at: Instant::now(),
    }
}

fn make_response(
    id: u64,
    html_url: &str,
    state: &str,
) -> crate::forge::traits::GhCreateReviewResponse {
    crate::forge::traits::GhCreateReviewResponse {
        id,
        html_url: html_url.to_string(),
        state: state.to_string(),
    }
}

fn pr_commit(oid: &str) -> crate::forge::traits::PullRequestCommit {
    crate::forge::traits::PullRequestCommit {
        oid: oid.to_string(),
        short_oid: oid.chars().take(7).collect(),
        summary: oid.to_string(),
        body: None,
        author: "me".to_string(),
        timestamp: None,
    }
}

#[test]
fn should_mark_reviewed_commits_after_successful_submit() {
    let mut app = make_pr_app_with_single_modified_file("src/lib.rs");
    app.pr_commits = vec![
        pr_commit("abcdef0123"),
        pr_commit("deadbeef02"),
        pr_commit("facecafe01"),
    ];
    app.review_commits = app
        .pr_commits
        .iter()
        .map(pr_commit_to_commit_info)
        .collect();
    let in_flight = make_in_flight(SubmitEvent::Comment, &[], "deadbeef02", 0);
    let response = make_response(123, "https://example.com/r", "COMMENTED");

    app.finish_pr_submit(in_flight, Ok(response));

    assert!(!app.is_commit_reviewed_by_viewer(0));
    assert!(app.is_commit_reviewed_by_viewer(1));
    assert!(app.is_commit_reviewed_by_viewer(2));
}

#[test]
fn should_not_mark_reviewed_commits_after_draft_submit() {
    let mut app = make_pr_app_with_single_modified_file("src/lib.rs");
    app.pr_commits = vec![pr_commit("abcdef0123"), pr_commit("deadbeef02")];
    app.review_commits = app
        .pr_commits
        .iter()
        .map(pr_commit_to_commit_info)
        .collect();
    let in_flight = make_in_flight(SubmitEvent::Draft, &[], "abcdef0123", 0);
    let response = make_response(123, "https://example.com/r", "PENDING");

    app.finish_pr_submit(in_flight, Ok(response));

    assert!(!app.is_commit_reviewed_by_viewer(0));
    assert!(!app.is_commit_reviewed_by_viewer(1));
}

#[test]
fn should_flip_comments_to_submitted_and_stamp_review_id_on_success() {
    // given an app with one line comment that we'll claim got submitted
    let mut app = make_pr_app_with_single_modified_file("src/lib.rs");
    let comment = line_comment(LineSide::New, Some(11), None);
    let comment_id = comment.id.clone();
    add_line_comment(&mut app, "src/lib.rs", 11, comment);
    let in_flight = make_in_flight(
        SubmitEvent::Comment,
        &[comment_id.as_str()],
        "abcdef0123",
        0,
    );
    let response = make_response(987654, "https://example.com/r", "COMMENTED");
    // when
    app.apply_submit_success(&in_flight, &response);
    // then — the comment stays visible but is locked; remote_review_id set
    let review = app.session.files.get(&PathBuf::from("src/lib.rs")).unwrap();
    let saved = &review.line_comments.get(&11).unwrap()[0];
    assert_eq!(saved.lifecycle_state, CommentLifecycleState::Submitted);
    assert_eq!(saved.remote_review_id.as_deref(), Some("987654"));
}

#[test]
fn should_flip_comments_to_pushed_draft_for_draft_submission() {
    // given
    let mut app = make_pr_app_with_single_modified_file("src/lib.rs");
    let comment = line_comment(LineSide::New, Some(11), None);
    let comment_id = comment.id.clone();
    add_line_comment(&mut app, "src/lib.rs", 11, comment);
    let in_flight = make_in_flight(SubmitEvent::Draft, &[comment_id.as_str()], "abcdef0123", 0);
    let response = make_response(42, "https://example.com/r", "PENDING");
    // when
    app.apply_submit_success(&in_flight, &response);
    // then
    let review = app.session.files.get(&PathBuf::from("src/lib.rs")).unwrap();
    let saved = &review.line_comments.get(&11).unwrap()[0];
    assert_eq!(saved.lifecycle_state, CommentLifecycleState::PushedDraft);
    assert_eq!(saved.remote_review_id.as_deref(), Some("42"));
}

#[test]
fn should_only_flip_comments_whose_ids_were_submitted() {
    // given — one matching id and one stray local-draft that wasn't in the submit
    let mut app = make_pr_app_with_single_modified_file("src/lib.rs");
    let comment = line_comment(LineSide::New, Some(11), None);
    let target_id = comment.id.clone();
    add_line_comment(&mut app, "src/lib.rs", 11, comment);
    let untouched = line_comment(LineSide::New, Some(11), None);
    let untouched_id = untouched.id.clone();
    add_line_comment(&mut app, "src/lib.rs", 11, untouched);
    let in_flight = make_in_flight(SubmitEvent::Comment, &[target_id.as_str()], "abcdef0123", 0);
    let response = make_response(1, "u", "COMMENTED");
    // when
    app.apply_submit_success(&in_flight, &response);
    // then — only the target id moved to Submitted; the other stays a LocalDraft
    let review = app.session.files.get(&PathBuf::from("src/lib.rs")).unwrap();
    let comments = review.line_comments.get(&11).unwrap();
    let target = comments.iter().find(|c| c.id == target_id).unwrap();
    let other = comments.iter().find(|c| c.id == untouched_id).unwrap();
    assert_eq!(target.lifecycle_state, CommentLifecycleState::Submitted);
    assert_eq!(other.lifecycle_state, CommentLifecycleState::LocalDraft);
    assert!(other.remote_review_id.is_none());
}

#[test]
fn should_flip_review_level_comments_on_submit_success() {
    // given a PR session with a review-level comment included in the
    // review body. Its id is tracked on the in-flight state so we know
    // exactly which review-level entries went out.
    let mut app = make_pr_app_with_single_modified_file("src/lib.rs");
    let review_comment = Comment::new("nice work".to_string(), CommentType::from_id("note"), None);
    let review_comment_id = review_comment.id.clone();
    app.session.review_comments.push(review_comment);
    let mut in_flight = make_in_flight(SubmitEvent::Comment, &[], "abcdef0123", 0);
    in_flight.review_comment_ids = vec![review_comment_id.clone()];
    let response = make_response(55, "u", "COMMENTED");
    // when
    app.apply_submit_success(&in_flight, &response);
    // then — review-level comments locked too, since they went out in the body
    let saved = app
        .session
        .review_comments
        .iter()
        .find(|c| c.id == review_comment_id)
        .unwrap();
    assert_eq!(saved.lifecycle_state, CommentLifecycleState::Submitted);
    assert_eq!(saved.remote_review_id.as_deref(), Some("55"));
}

#[test]
fn should_flip_summary_bound_unmappable_comments_on_submit_success() {
    // given an unmappable line comment the user chose to "move to summary"
    // — it was embedded in the review body, so the local copy is now stale.
    let mut app = make_pr_app_with_single_modified_file("src/lib.rs");
    let comment = line_comment(LineSide::New, Some(11), None);
    let summary_id = comment.id.clone();
    add_line_comment(&mut app, "src/lib.rs", 11, comment);
    let mut in_flight = make_in_flight(SubmitEvent::Comment, &[], "abcdef0123", 1);
    in_flight.summary_comment_ids = vec![summary_id.clone()];
    let response = make_response(77, "u", "COMMENTED");
    // when
    app.apply_submit_success(&in_flight, &response);
    // then
    let review = app.session.files.get(&PathBuf::from("src/lib.rs")).unwrap();
    let saved = &review.line_comments.get(&11).unwrap()[0];
    assert_eq!(saved.lifecycle_state, CommentLifecycleState::Submitted);
    assert_eq!(saved.remote_review_id.as_deref(), Some("77"));
}

#[test]
fn should_prune_locked_comments_across_all_buckets() {
    // given a session populated with one locked comment in each bucket
    // (review-level, file-level, line) plus an unlocked draft that must
    // survive the prune.
    let mut app = make_pr_app_with_single_modified_file("src/lib.rs");

    let mut review_locked =
        Comment::new("body item".to_string(), CommentType::from_id("note"), None);
    review_locked.lifecycle_state = CommentLifecycleState::Submitted;
    app.session.review_comments.push(review_locked);

    let mut file_locked =
        Comment::new("file-level".to_string(), CommentType::from_id("note"), None);
    file_locked.lifecycle_state = CommentLifecycleState::PushedDraft;
    let mut line_locked = line_comment(LineSide::New, Some(11), None);
    line_locked.lifecycle_state = CommentLifecycleState::Submitted;
    let line_unlocked = line_comment(LineSide::New, Some(12), None);
    let unlocked_id = line_unlocked.id.clone();
    {
        let review = app
            .session
            .get_file_mut(&PathBuf::from("src/lib.rs"))
            .unwrap();
        review.file_comments.push(file_locked);
    }
    add_line_comment(&mut app, "src/lib.rs", 11, line_locked);
    add_line_comment(&mut app, "src/lib.rs", 12, line_unlocked);

    // when remote threads come back and pruning runs
    app.prune_locked_comments();

    // then — every locked entry is gone; the unlocked draft survives
    assert!(app.session.review_comments.is_empty());
    let review = app.session.files.get(&PathBuf::from("src/lib.rs")).unwrap();
    assert!(review.file_comments.is_empty());
    assert!(!review.line_comments.contains_key(&11));
    let surviving = review.line_comments.get(&12).unwrap();
    assert_eq!(surviving.len(), 1);
    assert_eq!(surviving[0].id, unlocked_id);
}

#[test]
fn should_keep_locked_line_comments_when_remote_thread_refetch_fails() {
    let mut app = make_pr_app_with_single_modified_file("src/lib.rs");
    let mut line_locked = line_comment(LineSide::New, Some(11), None);
    line_locked.lifecycle_state = CommentLifecycleState::Submitted;
    add_line_comment(&mut app, "src/lib.rs", 11, line_locked);

    deliver_matching_pr_threads_event(
        &mut app,
        Err("network unavailable".to_string()),
        Ok(Vec::new()),
    );

    app.poll_pr_threads_events();

    let review = app.session.files.get(&PathBuf::from("src/lib.rs")).unwrap();
    let saved = review.line_comments.get(&11).unwrap();
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].lifecycle_state, CommentLifecycleState::Submitted);
}

#[test]
fn should_still_show_draft_submitted_comments_after_refetch_prunes_them() {
    // `:submit draft` -> refetch -> prune: the local copies are deleted, so the
    // backend must hand the drafts back or they vanish from the UI.
    let mut app = make_pr_app_with_single_modified_file("src/lib.rs");
    let comment = Comment::new(
        "overall draft".to_string(),
        CommentType::from_id("note"),
        None,
    );
    let comment_id = comment.id.clone();
    app.session.review_comments.push(comment);
    let mut in_flight = make_in_flight(SubmitEvent::Draft, &[], "abcdef0123", 0);
    in_flight.review_comment_ids = vec![comment_id];
    app.apply_submit_success(&in_flight, &make_response(42, "u", "PENDING"));
    assert_eq!(
        app.session.review_comments[0].lifecycle_state,
        CommentLifecycleState::PushedDraft
    );

    deliver_matching_pr_threads_event(
        &mut app,
        Ok(Vec::new()),
        Ok(vec![crate::forge::remote_comments::RemoteReviewSummary {
            id: "draft-1".to_string(),
            author: Some("me".to_string()),
            body: "overall draft".to_string(),
            state: crate::forge::remote_comments::RemoteReviewState::Pending,
            created_at: None,
            url: "u".to_string(),
        }]),
    );
    app.poll_pr_threads_events();

    assert!(app.session.review_comments.is_empty());
    assert_eq!(app.forge_review_summaries.len(), 1);
    assert_eq!(app.forge_review_summaries[0].body, "overall draft");
}

#[test]
fn should_keep_locked_review_comments_when_remote_summary_refetch_fails() {
    let mut app = make_pr_app_with_single_modified_file("src/lib.rs");
    let mut review_locked = Comment::new("summary".to_string(), CommentType::from_id("note"), None);
    review_locked.lifecycle_state = CommentLifecycleState::Submitted;
    app.session.review_comments.push(review_locked);

    deliver_matching_pr_threads_event(
        &mut app,
        Ok(Vec::new()),
        Err("graphql unavailable".to_string()),
    );

    app.poll_pr_threads_events();

    assert_eq!(app.session.review_comments.len(), 1);
    assert_eq!(
        app.session.review_comments[0].lifecycle_state,
        CommentLifecycleState::Submitted
    );
}

#[test]
fn should_emit_success_message_with_review_id_and_counts_for_published_submit() {
    // given
    let mut app = make_pr_app_with_single_modified_file("src/lib.rs");
    let comment = line_comment(LineSide::New, Some(11), None);
    let comment_id = comment.id.clone();
    add_line_comment(&mut app, "src/lib.rs", 11, comment);
    let in_flight = make_in_flight(
        SubmitEvent::Comment,
        &[comment_id.as_str()],
        "abcdef0123",
        2,
    );
    let response = make_response(123456, "https://example.com/r", "COMMENTED");
    let _reviews = TestReviewsDir::new();
    let DiffSource::PullRequest(pr) = &app.diff_source else {
        unreachable!()
    };
    app.session.pr_session_key = Some(pr.key.clone()); // a session that can be saved
    // when
    app.finish_pr_submit(in_flight, Ok(response));
    // then
    let msg = app.message.as_ref().expect("info message");
    assert_eq!(msg.message_type, MessageType::Info, "{}", msg.content);
    assert!(msg.content.contains("Submitted GitHub review #123456"));
    assert!(msg.content.contains("1 inline"));
    assert!(msg.content.contains("2 moved to summary"));
}

#[test]
fn should_emit_draft_message_with_pr_url_for_draft_submit() {
    // given
    let mut app = make_pr_app_with_single_modified_file("src/lib.rs");
    let comment = line_comment(LineSide::New, Some(11), None);
    let comment_id = comment.id.clone();
    add_line_comment(&mut app, "src/lib.rs", 11, comment);
    let in_flight = make_in_flight(SubmitEvent::Draft, &[comment_id.as_str()], "abcdef0123", 0);
    let response = make_response(
        999,
        "https://github.com/agavra/tuicr/pull/125#pullrequestreview-999",
        "PENDING",
    );
    // when
    app.finish_pr_submit(in_flight, Ok(response));
    // then
    let msg = app.message.as_ref().expect("info message");
    assert!(msg.content.contains("Pushed pending GitHub review #999"));
    assert!(
        msg.content
            .contains("https://github.com/agavra/tuicr/pull/125"),
        "draft message should include the PR URL — got: {}",
        msg.content
    );
}

#[test]
fn should_keep_comments_as_local_draft_on_submit_failure() {
    // given a local-draft comment in the session
    let mut app = make_pr_app_with_single_modified_file("src/lib.rs");
    let comment = line_comment(LineSide::New, Some(11), None);
    let comment_id = comment.id.clone();
    add_line_comment(&mut app, "src/lib.rs", 11, comment);
    let in_flight = make_in_flight(
        SubmitEvent::Comment,
        &[comment_id.as_str()],
        "abcdef0123",
        0,
    );
    // when — network failure
    app.finish_pr_submit(
        in_flight,
        Err("Cannot submit review: GitHub token lacks pull request write permission.".to_string()),
    );
    // then — the comment is still LocalDraft and editable
    let review = app.session.files.get(&PathBuf::from("src/lib.rs")).unwrap();
    let saved = &review.line_comments.get(&11).unwrap()[0];
    assert_eq!(saved.lifecycle_state, CommentLifecycleState::LocalDraft);
    assert!(saved.remote_review_id.is_none());
    // and — a sticky error message is set
    let msg = app.message.as_ref().expect("error message");
    assert_eq!(msg.message_type, MessageType::Error);
    assert!(msg.content.contains("Submit failed"));
    assert!(msg.content.contains("pull request write permission"));
}

#[test]
fn should_describe_azure_draft_in_flight_as_publication() {
    use ratatui::{Terminal, backend::TestBackend};

    let mut app = make_pr_app_with_single_modified_file("src/lib.rs");
    let mut in_flight = make_in_flight(SubmitEvent::Draft, &[], "abcdef0123", 0);
    in_flight.repository = ForgeRepository::azure("dev.azure.com", "octo/project", "demo");
    app.pr_submit_state = Some(in_flight);
    let mut terminal = Terminal::new(TestBackend::new(120, 1)).unwrap();
    terminal
        .draw(|frame| crate::ui::status_bar::render_status_bar(frame, &app, frame.area()))
        .unwrap();
    let rendered: String = terminal
        .backend()
        .buffer()
        .content()
        .iter()
        .map(|cell| cell.symbol())
        .collect();
    assert!(rendered.contains("Publishing comments…"), "{rendered}");
}

#[test]
fn should_report_azure_draft_as_published() {
    let _reviews_dir = TestReviewsDir::new();
    let mut app = make_pr_app_with_single_modified_file("src/lib.rs");
    let DiffSource::PullRequest(pr) = &app.diff_source else {
        unreachable!()
    };
    app.session.pr_session_key = Some(pr.key.clone());
    let mut in_flight = make_in_flight(SubmitEvent::Draft, &["comment"], "abcdef0123", 2);
    in_flight.repository = ForgeRepository::azure("dev.azure.com", "octo/project", "demo");

    app.finish_pr_submit(in_flight, Ok(make_response(42, "", "COMMENTED")));

    let msg = app.message.as_ref().expect("info message");
    assert_eq!(msg.message_type, MessageType::Info);
    assert_eq!(
        msg.content,
        "Published Azure DevOps comments: 1 inline, 2 moved to summary"
    );
}

fn deliver_submit_result(app: &mut App, in_flight: SubmitInFlightState, review_id: u64) {
    app.pr_submit_state = Some(in_flight.clone());
    let (tx, rx) = std::sync::mpsc::channel();
    app.pr_submit_rx = Some(rx);
    tx.send(PrSubmitEvent::Done {
        repository: in_flight.repository.clone(),
        pr_number: in_flight.pr_number,
        head_sha: in_flight.head_sha_snapshot.clone(),
        result: Ok(make_response(review_id, "u", "COMMENTED")),
        partial: Default::default(),
    })
    .unwrap();
    app.poll_pr_submit_events();
}

#[test]
fn should_persist_late_submit_receipt_to_its_own_session_when_another_pr_is_open() {
    let _reviews = TestReviewsDir::new();
    // given PR 125 @ OLD_HEAD has a saved local draft, a submit in flight for
    // it, and a different head of the PR (standing in for another PR) on screen
    let mut app = make_pr_app_with_single_modified_file("src/lib.rs");
    let comment = line_comment(LineSide::New, Some(11), None);
    let comment_id = comment.id.clone();
    add_line_comment(&mut app, "src/lib.rs", 11, comment);
    let mut origin = app.session.clone();
    origin.pr_session_key = Some(PrSessionKey::new(
        ForgeRepository::github("github.com", "agavra", "tuicr"),
        125,
        "OLD_HEAD".to_string(),
    ));
    crate::persistence::storage::save_session(&origin).unwrap();
    let mut in_flight = make_in_flight(SubmitEvent::Comment, &[comment_id.as_str()], "OLD_HEAD", 0);
    in_flight.pr_head_sha = "OLD_HEAD".to_string();

    // when the late result arrives
    deliver_submit_result(&mut app, in_flight.clone(), 42);

    // then the open session is untouched and says so
    let review = app.session.files.get(&PathBuf::from("src/lib.rs")).unwrap();
    assert_eq!(
        review.line_comments[&11][0].lifecycle_state,
        CommentLifecycleState::LocalDraft
    );
    let msg = app.message.as_ref().expect("info message");
    assert!(msg.content.contains("Discarded stale submit result"));
    // and the originating session records the receipt, so the draft is not resubmitted
    let key = PrSessionKey::new(in_flight.repository.clone(), 125, "OLD_HEAD".to_string());
    let (_, saved) = crate::persistence::storage::load_pr_session(&key)
        .unwrap()
        .expect("origin session");
    let saved = &saved.files[&PathBuf::from("src/lib.rs")].line_comments[&11][0];
    assert_eq!(saved.lifecycle_state, CommentLifecycleState::Submitted);
    assert_eq!(saved.remote_review_id.as_deref(), Some("42"));
}

#[test]
fn should_apply_subset_submit_result_when_pr_head_is_unchanged() {
    // given a submit whose commit_id is a selected subset commit, not the PR head
    let mut app = make_pr_app_with_single_modified_file("src/lib.rs");
    let comment = line_comment(LineSide::New, Some(11), None);
    let comment_id = comment.id.clone();
    add_line_comment(&mut app, "src/lib.rs", 11, comment);
    let in_flight = make_in_flight(SubmitEvent::Comment, &[comment_id.as_str()], "subset99", 0);

    // when its result arrives
    deliver_submit_result(&mut app, in_flight, 7);

    // then it still applies
    let review = app.session.files.get(&PathBuf::from("src/lib.rs")).unwrap();
    assert_eq!(
        review.line_comments[&11][0].lifecycle_state,
        CommentLifecycleState::Submitted
    );
}

#[test]
fn should_apply_result_via_poll_when_head_sha_matches() {
    // given a session with a local-draft comment ready to be locked
    let mut app = make_pr_app_with_single_modified_file("src/lib.rs");
    let comment = line_comment(LineSide::New, Some(11), None);
    let comment_id = comment.id.clone();
    add_line_comment(&mut app, "src/lib.rs", 11, comment);
    let in_flight = make_in_flight(
        SubmitEvent::Comment,
        &[comment_id.as_str()],
        "abcdef0123",
        0,
    );
    app.pr_submit_state = Some(in_flight);
    let (tx, rx) = std::sync::mpsc::channel();
    app.pr_submit_rx = Some(rx);
    tx.send(PrSubmitEvent::Done {
        repository: ForgeRepository::github("github.com", "agavra", "tuicr"),
        pr_number: 125,
        head_sha: "abcdef0123".to_string(),
        result: Ok(make_response(123, "u", "COMMENTED")),
        partial: Default::default(),
    })
    .unwrap();
    drop(tx);
    // when
    app.poll_pr_submit_events();
    // then — lifecycle moved and the spinner state is cleared.
    assert!(app.pr_submit_state.is_none());
    assert!(app.pr_submit_rx.is_none());
    let review = app.session.files.get(&PathBuf::from("src/lib.rs")).unwrap();
    let saved = &review.line_comments.get(&11).unwrap()[0];
    assert_eq!(saved.lifecycle_state, CommentLifecycleState::Submitted);
    assert_eq!(saved.remote_review_id.as_deref(), Some("123"));
}

#[test]
fn should_lock_file_level_comment_via_submit_success() {
    // given — a file-level comment lives in `file_comments`, not `line_comments`
    let mut app = make_pr_app_with_single_modified_file("src/lib.rs");
    let comment = Comment::new("file-level".to_string(), CommentType::from_id("note"), None);
    let comment_id = comment.id.clone();
    {
        let review = app
            .session
            .get_file_mut(&PathBuf::from("src/lib.rs"))
            .unwrap();
        review.file_comments.push(comment);
    }
    let in_flight = make_in_flight(
        SubmitEvent::Comment,
        &[comment_id.as_str()],
        "abcdef0123",
        0,
    );
    let response = make_response(7, "u", "COMMENTED");
    // when
    app.apply_submit_success(&in_flight, &response);
    // then
    let review = app.session.files.get(&PathBuf::from("src/lib.rs")).unwrap();
    assert_eq!(
        review.file_comments[0].lifecycle_state,
        CommentLifecycleState::Submitted
    );
    assert_eq!(
        review.file_comments[0].remote_review_id.as_deref(),
        Some("7")
    );
}

#[test]
fn should_report_stale_head_when_current_differs_from_session_head() {
    let mut app = make_pr_app_with_single_modified_file("src/lib.rs");
    add_line_comment(
        &mut app,
        "src/lib.rs",
        11,
        line_comment(LineSide::New, Some(11), None),
    );
    // simulate a refresh having spotted a newer remote head
    app.current_pr_head = Some("ffff5678".to_string());
    app.start_submit(SubmitEvent::Comment);
    assert!(app.submit_head_is_stale());
}

#[test]
fn should_report_head_not_stale_when_current_matches_session_head() {
    let mut app = make_pr_app_with_single_modified_file("src/lib.rs");
    add_line_comment(
        &mut app,
        "src/lib.rs",
        11,
        line_comment(LineSide::New, Some(11), None),
    );
    app.start_submit(SubmitEvent::Comment);
    assert!(!app.submit_head_is_stale());
}

#[test]
fn should_detect_locked_comment_under_cursor_for_dd_path() {
    // given an app with a locked line comment registered against the
    // diff. We just verify the App helper sees the lock — exercising
    // the handler keypath itself is covered in integration tests.
    let mut app = make_pr_app_with_single_modified_file("src/lib.rs");
    let mut c = line_comment(LineSide::New, Some(11), None);
    c.lifecycle_state = CommentLifecycleState::PushedDraft;
    add_line_comment(&mut app, "src/lib.rs", 11, c);
    // No cursor positioning here — `cursor_on_locked_comment` resolves
    // through `find_comment_at_cursor` which depends on annotations.
    // The annotation indices use 0..N; with a single line comment on
    // line 11 there's exactly one LineComment annotation. We point the
    // cursor at it via diff_state.
    app.rebuild_annotations();
    // Find the LineComment annotation index.
    let idx = app
        .line_annotations
        .iter()
        .position(|a| matches!(a, AnnotatedLine::LineComment { .. }))
        .expect("expected a LineComment annotation");
    app.diff_state.cursor_line = idx;
    assert!(app.cursor_on_locked_comment());
}

#[test]
fn should_yank_only_the_comment_under_the_cursor() {
    // given two line comments in the same file, `Y` on the second one
    // resolves to that comment's content and not the first.
    let mut app = make_pr_app_with_single_modified_file("src/lib.rs");
    let mut first = line_comment(LineSide::New, Some(10), None);
    first.content = "first comment".to_string();
    add_line_comment(&mut app, "src/lib.rs", 10, first);
    let mut second = line_comment(LineSide::New, Some(11), None);
    second.content = "second comment".to_string();
    add_line_comment(&mut app, "src/lib.rs", 11, second);
    app.rebuild_annotations();

    // A comment box spans several annotation rows, so anchor on the line the
    // comment belongs to rather than counting rows.
    let row_for_line = |app: &App, target: u32| {
        app.line_annotations
            .iter()
            .position(|a| matches!(a, AnnotatedLine::LineComment { line, .. } if *line == target))
            .expect("expected an annotation for the comment")
    };

    app.diff_state.cursor_line = row_for_line(&app, 11);
    assert_eq!(
        app.comment_content_at_cursor(),
        Some("second comment".to_string())
    );

    app.diff_state.cursor_line = row_for_line(&app, 10);
    assert_eq!(
        app.comment_content_at_cursor(),
        Some("first comment".to_string())
    );
}

#[test]
fn should_yank_nothing_when_cursor_is_not_on_a_comment() {
    let mut app = make_pr_app_with_single_modified_file("src/lib.rs");
    add_line_comment(
        &mut app,
        "src/lib.rs",
        11,
        line_comment(LineSide::New, Some(11), None),
    );
    app.rebuild_annotations();

    let idx = app
        .line_annotations
        .iter()
        .position(|a| matches!(a, AnnotatedLine::DiffLine { .. }))
        .expect("expected a diff line annotation");
    app.diff_state.cursor_line = idx;
    assert_eq!(app.comment_content_at_cursor(), None);
}

#[test]
fn should_yank_remote_comment_from_its_anchor_line_or_thread() {
    use crate::forge::remote_comments::{
        RemoteCommentSide, RemoteReviewComment, RemoteReviewThread,
    };

    let mut app = make_pr_app_with_single_modified_file("src/lib.rs");
    app.forge_review_threads = vec![RemoteReviewThread {
        id: "thread-1".into(),
        path: "src/lib.rs".into(),
        line: Some(10),
        side: RemoteCommentSide::Right,
        is_resolved: false,
        is_outdated: false,
        comments: vec![
            RemoteReviewComment {
                id: "comment-1".into(),
                author: Some("alice".into()),
                body: "remote comment".into(),
                url: "https://example.com/comment-1".into(),
                ..Default::default()
            },
            RemoteReviewComment {
                id: "comment-2".into(),
                author: Some("bob".into()),
                body: "remote reply".into(),
                in_reply_to: Some("comment-1".into()),
                url: "https://example.com/comment-2".into(),
                ..Default::default()
            },
        ],
    }];
    app.rebuild_annotations();

    let anchor = app
        .line_annotations
        .iter()
        .position(|annotation| {
            matches!(
                annotation,
                AnnotatedLine::DiffLine {
                    new_lineno: Some(10),
                    ..
                }
            )
        })
        .expect("expected remote thread anchor");
    app.diff_state.cursor_line = anchor;
    assert_eq!(
        app.remote_comment_content_at_cursor(),
        Some("remote comment".to_string())
    );

    let thread = app
        .line_annotations
        .iter()
        .position(|annotation| matches!(annotation, AnnotatedLine::RemoteThreadLine { .. }))
        .expect("expected rendered remote thread");
    app.diff_state.cursor_line = thread;
    assert_eq!(
        app.remote_comment_content_at_cursor(),
        Some("remote comment".to_string())
    );

    let reply = app
        .line_annotations
        .iter()
        .position(|annotation| {
            matches!(
                annotation,
                AnnotatedLine::RemoteThreadLine { comment_idx: 1, .. }
            )
        })
        .expect("expected rendered remote reply");
    app.diff_state.cursor_line = reply;
    assert_eq!(
        app.remote_comment_content_at_cursor(),
        Some("remote reply".to_string())
    );
}

#[test]
fn should_yank_rendered_remote_thread_when_hidden_thread_shares_its_anchor() {
    use crate::forge::remote_comments::{
        RemoteCommentSide, RemoteReviewComment, RemoteReviewThread,
    };

    let comment = |id: &str, body: &str| RemoteReviewComment {
        id: id.into(),
        author: Some("alice".into()),
        body: body.into(),
        url: format!("https://example.com/{id}"),
        ..Default::default()
    };
    let mut app = make_pr_app_with_single_modified_file("src/lib.rs");
    app.forge_review_threads = vec![
        RemoteReviewThread {
            id: "hidden-thread".into(),
            path: "src/lib.rs".into(),
            line: Some(10),
            side: RemoteCommentSide::Right,
            is_resolved: true,
            is_outdated: false,
            comments: vec![comment("hidden-comment", "hidden comment")],
        },
        RemoteReviewThread {
            id: "visible-thread".into(),
            path: "src/lib.rs".into(),
            line: Some(10),
            side: RemoteCommentSide::Right,
            is_resolved: false,
            is_outdated: false,
            comments: vec![comment("visible-comment", "visible comment")],
        },
    ];
    app.rebuild_annotations();

    app.diff_state.cursor_line = app
        .line_annotations
        .iter()
        .position(|annotation| {
            matches!(
                annotation,
                AnnotatedLine::DiffLine {
                    new_lineno: Some(10),
                    ..
                }
            )
        })
        .expect("expected remote thread anchor");

    assert_eq!(
        app.remote_comment_content_at_cursor(),
        Some("visible comment".to_string())
    );
}

#[test]
fn should_yank_reply_from_multiline_review_level_thread_footer() {
    use crate::forge::remote_comments::{
        RemoteCommentSide, RemoteReviewComment, RemoteReviewThread,
    };

    let mut app = make_pr_app_with_single_modified_file("src/lib.rs");
    app.forge_review_threads = vec![RemoteReviewThread {
        id: "review-level-thread".into(),
        path: String::new(),
        line: None,
        side: RemoteCommentSide::Right,
        is_resolved: false,
        is_outdated: false,
        comments: vec![
            RemoteReviewComment {
                id: "root".into(),
                author: Some("alice".into()),
                body: "root comment".into(),
                url: "https://example.com/root".into(),
                ..Default::default()
            },
            RemoteReviewComment {
                id: "reply".into(),
                author: Some("bob".into()),
                body: "first reply line\nsecond reply line".into(),
                in_reply_to: Some("root".into()),
                url: "https://example.com/reply".into(),
                ..Default::default()
            },
        ],
    }];
    app.rebuild_annotations();

    app.diff_state.cursor_line = app
        .line_annotations
        .iter()
        .rposition(|annotation| {
            matches!(
                annotation,
                AnnotatedLine::RemoteThreadLine { comment_idx: 1, .. }
            )
        })
        .expect("expected review-level thread footer");

    assert_eq!(
        app.remote_comment_content_at_cursor(),
        Some("first reply line\nsecond reply line".to_string())
    );
}

#[test]
fn should_yank_remote_review_summary() {
    use crate::forge::remote_comments::{RemoteReviewState, RemoteReviewSummary};

    let mut app = make_pr_app_with_single_modified_file("src/lib.rs");
    app.forge_review_summaries = vec![RemoteReviewSummary {
        id: "review-1".into(),
        author: Some("alice".into()),
        body: "Overall looks good".into(),
        state: RemoteReviewState::Approved,
        created_at: None,
        url: "https://example.com/review-1".into(),
    }];
    app.rebuild_annotations();

    app.diff_state.cursor_line = app
        .line_annotations
        .iter()
        .position(|annotation| matches!(annotation, AnnotatedLine::RemoteReviewSummaryLine { .. }))
        .expect("expected rendered remote review summary");
    assert_eq!(
        app.remote_comment_content_at_cursor(),
        Some("Overall looks good".to_string())
    );
}

#[test]
fn should_yank_top_level_pr_comment() {
    let mut app = make_pr_app_with_single_modified_file("src/lib.rs");
    let details = PullRequestDetails {
        repository: ForgeRepository::github("github.com", "agavra", "tuicr"),
        number: 125,
        title: "test pr".into(),
        url: "https://github.com/agavra/tuicr/pull/125".into(),
        state: "OPEN".into(),
        is_draft: false,
        author: None,
        head_ref_name: "feat".into(),
        base_ref_name: "main".into(),
        head_sha: "abcdef0123".into(),
        base_sha: "0000".into(),
        body: String::new(),
        updated_at: None,
        closed: false,
        merged_at: None,
        diff_start_sha: None,
    };
    let mut info = PullRequestInfo::from_details(details);
    info.issue_comments = vec![PullRequestIssueComment {
        author: Some("alice".into()),
        body: "Top-level PR comment".into(),
        url: None,
        created_at: None,
    }];
    app.pr_info = Some(info);
    app.rebuild_annotations();

    app.diff_state.cursor_line = app
        .line_annotations
        .iter()
        .position(|annotation| matches!(annotation, AnnotatedLine::IssueComment { .. }))
        .expect("expected rendered top-level PR comment");
    assert_eq!(
        app.remote_comment_content_at_cursor(),
        Some("Top-level PR comment".to_string())
    );
}

#[test]
fn should_point_at_drafts_left_on_an_older_patch_set() {
    use crate::forge::remote_comments::{
        PrCommentsVisibility, RemoteCommentSide, RemoteReviewComment, RemoteReviewThread,
    };

    let thread = |id: &str, is_outdated: bool, is_draft: bool| RemoteReviewThread {
        id: id.into(),
        path: "src/lib.rs".into(),
        line: Some(10),
        side: RemoteCommentSide::Right,
        is_resolved: false,
        is_outdated,
        comments: vec![RemoteReviewComment {
            id: id.into(),
            author: Some("me".into()),
            body: "pending".into(),
            is_draft,
            ..Default::default()
        }],
    };
    let threads = || {
        vec![
            thread("stale-1", true, true),
            thread("stale-2", true, true),
            thread("current", false, true),
            thread("published", true, false),
        ]
    };

    // given — two drafts on a superseded patch set, under the default view
    let mut app = make_pr_app_with_single_modified_file("src/lib.rs");
    deliver_matching_pr_threads_event(&mut app, Ok(threads()), Ok(Vec::new()));
    // when
    app.poll_pr_threads_events();
    // then — only the outdated drafts count
    let msg = app.message.as_ref().expect("notice");
    assert_eq!(msg.message_type, MessageType::Info);
    assert_eq!(msg.content, "2 of your drafts are on an older patch set");

    // given — `:comments all` already shows them
    let mut app = make_pr_app_with_single_modified_file("src/lib.rs");
    app.session.remote_comments_visibility = PrCommentsVisibility::All;
    deliver_matching_pr_threads_event(&mut app, Ok(threads()), Ok(Vec::new()));
    // when
    app.poll_pr_threads_events();
    // then
    assert!(app.message.is_none(), "{:?}", app.message);
}

#[test]
fn should_lock_comments_that_posted_before_the_submit_failed() {
    // given two inline comments and a review-level one in flight
    let mut app = make_pr_app_with_single_modified_file("src/lib.rs");
    let posted = line_comment(LineSide::New, Some(11), None);
    let posted_id = posted.id.clone();
    let unposted = line_comment(LineSide::New, Some(12), None);
    let unposted_id = unposted.id.clone();
    add_line_comment(&mut app, "src/lib.rs", 11, posted);
    add_line_comment(&mut app, "src/lib.rs", 12, unposted);
    let review_comment = Comment::new("body".to_string(), CommentType::from_id("note"), None);
    let review_id = review_comment.id.clone();
    app.session.review_comments.push(review_comment);
    let mut in_flight = make_in_flight(
        SubmitEvent::Comment,
        &[posted_id.as_str(), unposted_id.as_str()],
        "abcdef0123",
        0,
    );
    in_flight.review_comment_ids = vec![review_id];
    app.pr_submit_state = Some(in_flight);
    let (tx, rx) = std::sync::mpsc::channel();
    app.pr_submit_rx = Some(rx);
    // when the forge reports a failure after the body and first comment landed
    tx.send(PrSubmitEvent::Done {
        repository: ForgeRepository::github("github.com", "agavra", "tuicr"),
        pr_number: 125,
        head_sha: "abcdef0123".to_string(),
        result: Err("HTTP 500".to_string()),
        partial: crate::forge::traits::SubmitReceipts {
            body_posted: true,
            comment_ids: vec![posted_id],
        },
    })
    .unwrap();
    drop(tx);
    app.poll_pr_submit_events();
    // then the posted ones are locked, the rest stay editable drafts
    let review = app.session.files.get(&PathBuf::from("src/lib.rs")).unwrap();
    assert_eq!(
        review.line_comments[&11][0].lifecycle_state,
        CommentLifecycleState::Submitted
    );
    assert_eq!(
        review.line_comments[&12][0].lifecycle_state,
        CommentLifecycleState::LocalDraft
    );
    assert!(app.session.review_comments[0].is_locked());
    assert_eq!(
        app.message.as_ref().expect("error").message_type,
        MessageType::Error
    );
}

#[test]
fn should_not_resubmit_locked_review_level_comments() {
    // given only an already-submitted review-level comment
    let mut app = make_pr_app_with_single_modified_file("src/lib.rs");
    let mut locked = Comment::new("body".to_string(), CommentType::from_id("note"), None);
    locked.lifecycle_state = CommentLifecycleState::Submitted;
    app.session.review_comments.push(locked);
    // when
    app.start_submit(SubmitEvent::Comment);
    // then there is nothing to submit
    assert_eq!(app.input_mode, InputMode::Normal);
    assert!(app.submit_state.is_none());
}

fn locked(mut comment: Comment) -> Comment {
    comment.lifecycle_state = CommentLifecycleState::Submitted;
    comment
}

fn assert_nothing_to_submit(app: &App) {
    assert_eq!(app.input_mode, InputMode::Normal);
    assert!(app.submit_state.is_none());
}

#[test]
fn should_not_resubmit_locked_file_comments() {
    let mut app = make_pr_app_with_single_modified_file("src/lib.rs");
    let review = app
        .session
        .get_file_mut(&PathBuf::from("src/lib.rs"))
        .unwrap();
    review.file_comments.push(locked(Comment::new(
        "f".to_string(),
        CommentType::from_id("note"),
        None,
    )));
    app.start_submit(SubmitEvent::Comment);
    assert_nothing_to_submit(&app);
}

#[test]
fn should_not_resubmit_locked_line_comments() {
    let mut app = make_pr_app_with_single_modified_file("src/lib.rs");
    let comment = locked(line_comment(LineSide::New, Some(11), None));
    add_line_comment(&mut app, "src/lib.rs", 11, comment);
    app.start_submit(SubmitEvent::Comment);
    assert_nothing_to_submit(&app);
}

#[test]
fn should_not_resubmit_locked_commit_message_comments() {
    let mut app = make_pr_app_with_single_modified_file("src/lib.rs");
    register_commit_message_file(&mut app, "abcdef0");
    app.pr_commits = vec![crate::forge::traits::PullRequestCommit {
        oid: "abcdef0123".to_string(),
        short_oid: "abcdef0".to_string(),
        summary: "C".to_string(),
        body: None,
        author: "me".to_string(),
        timestamp: None,
    }];
    let path = DiffFile::commit_message_path("abcdef0");
    let review = app.session.get_file_mut(&path).unwrap();
    review.file_comments.push(locked(Comment::new(
        "m".to_string(),
        CommentType::from_id("note"),
        None,
    )));
    app.start_submit(SubmitEvent::Comment);
    assert_nothing_to_submit(&app);
}

fn set_forge(app: &mut App, repository: ForgeRepository) {
    let DiffSource::PullRequest(pr) = &mut app.diff_source else {
        panic!("expected PR mode");
    };
    pr.key.repository = repository;
}

#[test]
fn should_let_request_changes_retry_bare_on_forges_that_vote_separately() {
    // given a partial submit locked every comment and only the vote is left
    let mut app = make_pr_app_with_single_modified_file("src/lib.rs");
    set_forge(&mut app, ForgeRepository::gitlab("gitlab.com", "o", "r"));
    app.session.review_comments.push(locked(Comment::new(
        "b".to_string(),
        CommentType::from_id("note"),
        None,
    )));
    // when
    app.start_submit(SubmitEvent::RequestChanges);
    // then the retry reaches the confirmation modal
    assert_eq!(app.input_mode, InputMode::SubmitConfirm);
}

#[test]
fn should_not_allow_bare_request_changes_on_github() {
    let mut app = make_pr_app_with_single_modified_file("src/lib.rs");
    app.session.review_comments.push(locked(Comment::new(
        "b".to_string(),
        CommentType::from_id("note"),
        None,
    )));
    app.start_submit(SubmitEvent::RequestChanges);
    assert_nothing_to_submit(&app);
}

#[test]
fn should_not_allow_bare_comment_on_forges_that_vote_separately() {
    let mut app = make_pr_app_with_single_modified_file("src/lib.rs");
    set_forge(&mut app, ForgeRepository::gitlab("gitlab.com", "o", "r"));
    app.start_submit(SubmitEvent::Comment);
    assert_nothing_to_submit(&app);
}

#[test]
fn should_only_send_unlocked_review_comments_on_submit() {
    // given one locked and one live review-level comment
    let mut app = make_pr_app_with_single_modified_file("src/lib.rs");
    let old = locked(Comment::new(
        "old".to_string(),
        CommentType::from_id("note"),
        None,
    ));
    let live = Comment::new("new".to_string(), CommentType::from_id("note"), None);
    let live_id = live.id.clone();
    app.session.review_comments.push(old);
    app.session.review_comments.push(live);
    app.start_submit(SubmitEvent::Comment);
    // when
    app.confirm_submit();
    // then only the live one is in flight
    let in_flight = app.pr_submit_state.as_ref().expect("in flight");
    assert_eq!(in_flight.review_comment_ids, vec![live_id]);
}

fn fail_submit_with(app: &mut App, in_flight: SubmitInFlightState, partial: SubmitReceipts) {
    app.pr_submit_state = Some(in_flight);
    let (tx, rx) = std::sync::mpsc::channel();
    app.pr_submit_rx = Some(rx);
    tx.send(PrSubmitEvent::Done {
        repository: ForgeRepository::github("github.com", "agavra", "tuicr"),
        pr_number: 125,
        head_sha: "abcdef0123".to_string(),
        result: Err("HTTP 500".to_string()),
        partial,
    })
    .unwrap();
    drop(tx);
    app.poll_pr_submit_events();
}

#[test]
fn should_lock_body_comments_when_only_the_body_posted() {
    // given a body (review + moved-to-summary comments) and one unposted inline comment
    let mut app = make_pr_app_with_single_modified_file("src/lib.rs");
    let review = Comment::new("r".to_string(), CommentType::from_id("note"), None);
    let moved = Comment::new("m".to_string(), CommentType::from_id("note"), None);
    let (review_id, moved_id) = (review.id.clone(), moved.id.clone());
    app.session.review_comments.push(review);
    app.session.review_comments.push(moved);
    let inline = line_comment(LineSide::New, Some(11), None);
    let inline_id = inline.id.clone();
    add_line_comment(&mut app, "src/lib.rs", 11, inline);
    let mut in_flight =
        make_in_flight(SubmitEvent::Comment, &[inline_id.as_str()], "abcdef0123", 1);
    in_flight.review_comment_ids = vec![review_id];
    in_flight.summary_comment_ids = vec![moved_id];
    // when the body landed but no inline comment did
    fail_submit_with(
        &mut app,
        in_flight,
        SubmitReceipts {
            body_posted: true,
            comment_ids: Vec::new(),
        },
    );
    // then both body-borne comments are locked and the unposted inline comment stays editable
    assert!(app.session.review_comments.iter().all(|c| c.is_locked()));
    assert!(
        !app.session.files[&PathBuf::from("src/lib.rs")].line_comments[&11][0].is_locked(),
        "unposted inline comment must stay unlocked"
    );
}

#[test]
fn should_keep_body_comments_editable_when_only_inline_comments_posted() {
    // given a review-level comment that was never posted
    let mut app = make_pr_app_with_single_modified_file("src/lib.rs");
    let review = Comment::new("r".to_string(), CommentType::from_id("note"), None);
    let review_id = review.id.clone();
    app.session.review_comments.push(review);
    let posted = line_comment(LineSide::New, Some(11), None);
    let posted_id = posted.id.clone();
    add_line_comment(&mut app, "src/lib.rs", 11, posted);
    let mut in_flight =
        make_in_flight(SubmitEvent::Comment, &[posted_id.as_str()], "abcdef0123", 0);
    in_flight.review_comment_ids = vec![review_id];
    // when an inline comment landed but the body did not
    fail_submit_with(
        &mut app,
        in_flight,
        SubmitReceipts {
            body_posted: false,
            comment_ids: vec![posted_id],
        },
    );
    // then the review-level comment stays a local draft
    assert!(!app.session.review_comments[0].is_locked());
}

#[test]
fn should_leave_everything_editable_when_nothing_posted_before_the_failure() {
    let mut app = make_pr_app_with_single_modified_file("src/lib.rs");
    let review = Comment::new("r".to_string(), CommentType::from_id("note"), None);
    let review_id = review.id.clone();
    app.session.review_comments.push(review);
    let mut in_flight = make_in_flight(SubmitEvent::Comment, &[], "abcdef0123", 0);
    in_flight.review_comment_ids = vec![review_id];
    fail_submit_with(&mut app, in_flight, SubmitReceipts::default());
    assert!(!app.session.review_comments[0].is_locked());
}

#[test]
fn should_persist_late_partial_receipts_to_their_own_session_when_another_pr_is_open() {
    let _reviews = TestReviewsDir::new();
    // given PR 125 @ OLD_HEAD saved with two drafts, and another head on screen
    let mut app = make_pr_app_with_single_modified_file("src/lib.rs");
    let posted = line_comment(LineSide::New, Some(11), None);
    let posted_id = posted.id.clone();
    let unposted = line_comment(LineSide::New, Some(12), None);
    let unposted_id = unposted.id.clone();
    add_line_comment(&mut app, "src/lib.rs", 11, posted);
    add_line_comment(&mut app, "src/lib.rs", 12, unposted);
    let mut origin = app.session.clone();
    origin.pr_session_key = Some(PrSessionKey::new(
        ForgeRepository::github("github.com", "agavra", "tuicr"),
        125,
        "OLD_HEAD".to_string(),
    ));
    crate::persistence::storage::save_session(&origin).unwrap();
    let mut in_flight = make_in_flight(
        SubmitEvent::Comment,
        &[posted_id.as_str(), unposted_id.as_str()],
        "OLD_HEAD",
        0,
    );
    in_flight.pr_head_sha = "OLD_HEAD".to_string();

    // when a failure arrives after only the first comment posted
    fail_submit_with(
        &mut app,
        in_flight.clone(),
        SubmitReceipts {
            body_posted: false,
            comment_ids: vec![posted_id],
        },
    );

    // then the open session is untouched
    let review = app.session.files.get(&PathBuf::from("src/lib.rs")).unwrap();
    assert_eq!(
        review.line_comments[&11][0].lifecycle_state,
        CommentLifecycleState::LocalDraft
    );
    // and the origin session locks the posted one only
    let key = PrSessionKey::new(in_flight.repository.clone(), 125, "OLD_HEAD".to_string());
    let (_, saved) = crate::persistence::storage::load_pr_session(&key)
        .unwrap()
        .expect("origin session");
    let lines = &saved.files[&PathBuf::from("src/lib.rs")].line_comments;
    assert!(lines[&11][0].is_locked());
    assert_eq!(
        lines[&12][0].lifecycle_state,
        CommentLifecycleState::LocalDraft
    );
}

#[test]
fn should_hand_partial_receipts_from_the_error_to_the_result() {
    // given a partial-submit error
    let receipts = SubmitReceipts {
        body_posted: true,
        comment_ids: vec!["c1".to_string()],
    };
    let err = receipts
        .clone()
        .into_error(crate::error::TuicrError::Forge("boom".to_string()));
    // when split for the UI
    let (message, got) = crate::app::submit::split_partial_submit(err);
    // then both survive
    assert_eq!(message, "boom");
    assert_eq!(got, receipts);
    // and a plain error carries no receipts
    let (message, got) =
        crate::app::submit::split_partial_submit(crate::error::TuicrError::Forge("x".to_string()));
    assert_eq!(message, "x");
    assert_eq!(got, SubmitReceipts::default());
}

#[test]
fn should_leave_locked_review_comments_out_of_the_body() {
    // given one locked and one live review-level comment
    let mut app = make_pr_app_with_single_modified_file("src/lib.rs");
    app.session.review_comments.push(locked(Comment::new(
        "ALREADY-POSTED".to_string(),
        CommentType::from_id("note"),
        None,
    )));
    let live = Comment::new(
        "STILL-LOCAL".to_string(),
        CommentType::from_id("note"),
        None,
    );
    let live_id = live.id.clone();
    app.session.review_comments.push(live);
    // when the body is built
    let (body, ids) = app.build_submit_body(&[]);
    // then only the live one is in it
    assert!(body.contains("STILL-LOCAL"), "{body}");
    assert!(!body.contains("ALREADY-POSTED"), "{body}");
    assert_eq!(ids, vec![live_id]);
}

#[test]
fn should_let_request_changes_retry_bare_on_bitbucket_and_azure() {
    for repository in [
        ForgeRepository::bitbucket("bitbucket.org", "w", "r"),
        ForgeRepository::azure("dev.azure.com", "org/proj", "r"),
    ] {
        let mut app = make_pr_app_with_single_modified_file("src/lib.rs");
        let kind = repository.kind;
        set_forge(&mut app, repository);
        app.session.review_comments.push(locked(Comment::new(
            "b".to_string(),
            CommentType::from_id("note"),
            None,
        )));
        app.start_submit(SubmitEvent::RequestChanges);
        assert_eq!(app.input_mode, InputMode::SubmitConfirm, "{kind:?}");
    }
}

/// A backend whose optional write capabilities are switched on per test:
/// deleting a draft comment (like Gerrit) or changing draft state (like GitHub).
#[derive(Default)]
struct CapabilityBackend {
    can_delete: bool,
    can_set_draft: bool,
}

impl crate::forge::traits::ForgeBackend for CapabilityBackend {
    fn list_pull_requests(
        &self,
        _: crate::forge::traits::PullRequestListQuery,
    ) -> Result<crate::forge::traits::PagedPullRequests> {
        unimplemented!()
    }
    fn get_pull_request(
        &self,
        _: crate::forge::traits::PullRequestTarget,
    ) -> Result<PullRequestDetails> {
        unimplemented!()
    }
    fn get_pull_request_diff(
        &self,
        _: &PullRequestDetails,
    ) -> Result<Vec<crate::model::FilePatch>> {
        unimplemented!()
    }
    fn list_review_threads(
        &self,
        _: &PullRequestDetails,
    ) -> Result<Vec<crate::forge::remote_comments::RemoteReviewThread>> {
        unimplemented!()
    }
    fn list_pull_request_commits(
        &self,
        _: &PullRequestDetails,
    ) -> Result<Vec<crate::forge::traits::PullRequestCommit>> {
        unimplemented!()
    }
    fn get_pull_request_commit_range_diff(
        &self,
        _: &PullRequestDetails,
        _: &str,
        _: &str,
    ) -> Result<Vec<crate::model::FilePatch>> {
        unimplemented!()
    }
    fn create_review(
        &self,
        _: &PullRequestDetails,
        _: crate::forge::traits::CreateReviewRequest<'_>,
    ) -> Result<crate::forge::traits::GhCreateReviewResponse> {
        unimplemented!()
    }
    fn can_delete_draft_comments(&self) -> bool {
        self.can_delete
    }
    fn can_set_draft_state(&self) -> bool {
        self.can_set_draft
    }
}

/// A PR app with one published remote comment and one draft reply, the cursor
/// parked on the row of comment `comment_idx`.
fn app_with_remote_draft(can_delete: bool, comment_idx: usize) -> App {
    use crate::forge::remote_comments::{
        RemoteCommentSide, RemoteReviewComment, RemoteReviewThread,
    };

    let mut app = make_pr_app_with_single_modified_file("src/lib.rs");
    app.forge_backend = Some(Box::new(CapabilityBackend {
        can_delete,
        ..Default::default()
    }));
    app.forge_review_threads = vec![RemoteReviewThread {
        id: "thread-1".into(),
        path: "src/lib.rs".into(),
        line: Some(10),
        side: RemoteCommentSide::Right,
        is_resolved: false,
        is_outdated: false,
        comments: vec![
            RemoteReviewComment {
                id: "published-1".into(),
                author: Some("alice".into()),
                body: "why?".into(),
                ..Default::default()
            },
            RemoteReviewComment {
                id: "draft-1".into(),
                author: Some("me".into()),
                body: "because".into(),
                in_reply_to: Some("published-1".into()),
                is_draft: true,
                ..Default::default()
            },
        ],
    }];
    app.rebuild_annotations();
    app.diff_state.cursor_line = app
        .line_annotations
        .iter()
        .position(|annotation| {
            matches!(
                annotation,
                AnnotatedLine::RemoteThreadLine { comment_idx: idx, .. } if *idx == comment_idx
            )
        })
        .expect("expected the remote comment row");
    app
}

#[test]
fn should_ask_before_deleting_a_remote_draft() {
    // given the cursor on the draft reply of a forge that can delete drafts
    let mut app = app_with_remote_draft(true, 1);
    // when dd is pressed
    let asked = app.begin_remote_draft_delete();
    // then the prompt is up and names the draft; nothing is sent yet
    assert!(asked);
    assert_eq!(app.input_mode, InputMode::Confirm);
    assert_eq!(app.pending_confirm, Some(ConfirmAction::DeleteRemoteDraft));
    assert_eq!(app.pending_draft_delete.as_deref(), Some("draft-1"));
    assert!(app.pr_draft_delete_rx.is_none());
}

#[test]
fn should_leave_a_published_remote_comment_read_only() {
    let mut app = app_with_remote_draft(true, 0);
    assert!(!app.begin_remote_draft_delete());
    assert_eq!(app.input_mode, InputMode::Normal);
    assert!(app.pending_draft_delete.is_none());
}

#[test]
fn should_leave_a_draft_read_only_when_the_forge_cannot_delete_it() {
    let mut app = app_with_remote_draft(false, 1);
    assert!(!app.begin_remote_draft_delete());
    assert_eq!(app.input_mode, InputMode::Normal);
}

/// Press `dd` through the key handler.
fn press_dd(app: &mut App) {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    let d = KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE);
    crate::handler::handle_key(app, d);
    crate::handler::handle_key(app, d);
}

fn message(app: &App) -> &str {
    app.message.as_ref().map_or("", |m| m.content.as_str())
}

#[test]
fn should_keep_a_locked_comment_on_dd() {
    let mut app = make_pr_app_with_single_modified_file("src/lib.rs");
    let mut c = line_comment(LineSide::New, Some(11), None);
    c.lifecycle_state = CommentLifecycleState::PushedDraft;
    add_line_comment(&mut app, "src/lib.rs", 11, c);
    app.rebuild_annotations();
    app.diff_state.cursor_line = app
        .line_annotations
        .iter()
        .position(|a| matches!(a, AnnotatedLine::LineComment { .. }))
        .expect("expected a LineComment annotation");

    press_dd(&mut app);

    assert_eq!(app.session.comment_count(), 1);
    assert!(message(&app).starts_with("Comment already pushed"));
}

#[test]
fn should_ask_before_deleting_a_remote_draft_on_dd() {
    let mut app = app_with_remote_draft(true, 1);

    press_dd(&mut app);

    assert_eq!(app.input_mode, InputMode::Confirm);
    assert_eq!(app.pending_confirm, Some(ConfirmAction::DeleteRemoteDraft));
}

#[test]
fn should_call_a_published_remote_comment_read_only_on_dd() {
    let mut app = app_with_remote_draft(true, 0);

    press_dd(&mut app);

    assert_eq!(app.input_mode, InputMode::Normal);
    assert!(message(&app).ends_with("read only in tuicr"));
}

#[test]
fn should_keep_the_remote_draft_and_stay_open_when_the_prompt_is_declined() {
    // given the prompt is up
    let mut app = app_with_remote_draft(true, 1);
    assert!(app.begin_remote_draft_delete());
    // when the user answers no
    crate::handler::handle_confirm_action(&mut app, crate::input::Action::ConfirmNo);
    // then nothing is deleted, the app keeps running, and the id is dropped
    assert_eq!(app.input_mode, InputMode::Normal);
    assert!(!app.should_quit);
    assert!(app.pending_draft_delete.is_none());
    assert!(app.pr_draft_delete_rx.is_none());
    assert_eq!(app.forge_review_threads[0].comments.len(), 2);
}

#[test]
fn should_warn_and_keep_the_draft_when_the_forge_refuses_the_delete() {
    // given a deletion that has failed on the forge
    let mut app = app_with_remote_draft(true, 1);
    let (tx, rx) = std::sync::mpsc::channel();
    app.pr_draft_delete_rx = Some(rx);
    let DiffSource::PullRequest(pr) = &app.diff_source else {
        panic!("expected PR mode");
    };
    tx.send(PrDraftDeleteEvent::Done {
        repository: pr.key.repository.clone(),
        pr_number: pr.key.number,
        head_sha: pr.key.head_sha.clone(),
        result: Err("HTTP 409".to_string()),
    })
    .unwrap();
    // when the result is applied
    app.poll_pr_draft_delete_events();
    // then the user is told, and the local view is left as it was
    let message = app.message.as_ref().expect("a warning");
    assert_eq!(message.message_type, MessageType::Warning);
    assert!(message.content.contains("HTTP 409"), "{}", message.content);
    assert!(app.pr_draft_delete_rx.is_none());
    assert_eq!(app.forge_review_threads[0].comments.len(), 2);
    assert!(app.pr_threads_rx.is_none(), "no refetch after a failure");
}

#[test]
fn should_drop_a_delete_result_for_a_pr_that_is_no_longer_open() {
    let mut app = app_with_remote_draft(true, 1);
    let (tx, rx) = std::sync::mpsc::channel();
    app.pr_draft_delete_rx = Some(rx);
    tx.send(PrDraftDeleteEvent::Done {
        repository: ForgeRepository::github("github.com", "agavra", "other"),
        pr_number: 7,
        head_sha: "abcdef0123".to_string(),
        result: Err("boom".to_string()),
    })
    .unwrap();
    app.poll_pr_draft_delete_events();
    assert!(app.pr_draft_delete_rx.is_none());
    assert!(app.message.is_none());
}

#[test]
fn should_refetch_the_threads_once_the_forge_has_deleted_the_draft() {
    // given a deletion that succeeded, on a Gerrit change whose host refuses
    // connections so the refetch it starts stays off the network
    let mut app = app_with_remote_draft(true, 1);
    set_forge(&mut app, ForgeRepository::gerrit("127.0.0.1:9", "proj"));
    let (tx, rx) = std::sync::mpsc::channel();
    app.pr_draft_delete_rx = Some(rx);
    let DiffSource::PullRequest(pr) = &app.diff_source else {
        panic!("expected PR mode");
    };
    tx.send(PrDraftDeleteEvent::Done {
        repository: pr.key.repository.clone(),
        pr_number: pr.key.number,
        head_sha: pr.key.head_sha.clone(),
        result: Ok(()),
    })
    .unwrap();
    // when the result is applied
    app.poll_pr_draft_delete_events();
    // then the threads are being fetched again rather than edited locally
    assert!(app.pr_draft_delete_rx.is_none());
    assert!(app.pr_threads_rx.is_some());
    assert!(app.forge_review_threads_loading);
}

// `:ready` / `:draft`

fn pr_details(is_draft: bool) -> PullRequestDetails {
    PullRequestDetails {
        repository: ForgeRepository::github("github.com", "agavra", "tuicr"),
        number: 125,
        title: "test pr".into(),
        url: "https://github.com/agavra/tuicr/pull/125".into(),
        state: "OPEN".into(),
        is_draft,
        author: None,
        head_ref_name: "feat".into(),
        base_ref_name: "main".into(),
        head_sha: "abcdef0123".into(),
        base_sha: "0000".into(),
        body: String::new(),
        updated_at: None,
        closed: false,
        merged_at: None,
        diff_start_sha: None,
    }
}

/// A PR app on a draft PR (per `pr_info`), with the PR list loaded and
/// showing the same PR as a draft.
fn app_with_draft_pr(can_set_draft: bool) -> App {
    let mut app = make_pr_app_with_single_modified_file("src/lib.rs");
    app.forge_backend = Some(Box::new(CapabilityBackend {
        can_set_draft,
        ..Default::default()
    }));
    let details = pr_details(true);
    app.pr_tab = crate::forge::selector::PullRequestsTab::Loaded {
        repository: details.repository.clone(),
        rows: vec![crate::forge::traits::PullRequestSummary {
            repository: details.repository.clone(),
            number: details.number,
            title: details.title.clone(),
            author: None,
            head_ref_name: details.head_ref_name.clone(),
            base_ref_name: details.base_ref_name.clone(),
            updated_at: None,
            last_commit_at: None,
            url: details.url.clone(),
            state: details.state.clone(),
            is_draft: true,
        }],
        has_more: false,
        loading_more: false,
        filter: String::new(),
        scope: crate::forge::traits::PullRequestListScope::Open,
        cursor: 0,
        scroll_offset: 0,
    };
    app.pr_info = Some(PullRequestInfo::from_details(details));
    app
}

fn send_draft_state_result(
    app: &mut App,
    repository: ForgeRepository,
    pr_number: u64,
    draft: bool,
    result: std::result::Result<Option<String>, String>,
) {
    let (tx, rx) = std::sync::mpsc::channel();
    app.pr_draft_state_rx = Some(rx);
    tx.send(PrDraftStateEvent::Done {
        repository,
        pr_number,
        draft,
        result,
    })
    .unwrap();
}

fn pr_list_row_is_draft(app: &App) -> bool {
    let crate::forge::selector::PullRequestsTab::Loaded { rows, .. } = &app.pr_tab else {
        panic!("expected a loaded PR list");
    };
    rows[0].is_draft
}

#[test]
fn should_ask_before_marking_a_draft_pr_ready() {
    // given a draft PR on a forge that can change draft state
    let mut app = app_with_draft_pr(true);
    // when :ready is run
    app.begin_set_draft_state(false);
    // then the prompt is up and nothing is sent yet
    assert_eq!(app.input_mode, InputMode::Confirm);
    assert_eq!(app.pending_confirm, Some(ConfirmAction::MarkReady));
    assert_eq!(app.pending_draft_state, Some(false));
    assert!(app.pr_draft_state_rx.is_none());
}

#[test]
fn should_stay_open_and_send_nothing_when_the_ready_prompt_is_declined() {
    // given the :ready prompt is up
    let mut app = app_with_draft_pr(true);
    app.begin_set_draft_state(false);
    // when the user answers no
    crate::handler::handle_confirm_action(&mut app, crate::input::Action::ConfirmNo);
    // then nothing is sent and the app keeps running
    assert_eq!(app.input_mode, InputMode::Normal);
    assert!(!app.should_quit);
    assert!(app.pending_draft_state.is_none());
    assert!(app.pr_draft_state_rx.is_none());
}

#[test]
fn should_warn_when_the_forge_cannot_change_draft_state() {
    // given a forge without draft-state support
    let mut app = app_with_draft_pr(false);
    // when :ready is run
    app.begin_set_draft_state(false);
    // then no prompt, just a warning naming the forge
    assert_eq!(app.input_mode, InputMode::Normal);
    assert!(app.pending_draft_state.is_none());
    let message = app.message.as_ref().expect("a warning");
    assert_eq!(message.message_type, MessageType::Warning);
    assert!(
        message.content.contains("not supported for GitHub"),
        "{}",
        message.content
    );
}

#[test]
fn should_not_ask_when_the_pr_is_already_ready() {
    // given a PR that is already ready for review
    let mut app = app_with_draft_pr(true);
    app.pr_info = Some(PullRequestInfo::from_details(pr_details(false)));
    // when :ready is run
    app.begin_set_draft_state(false);
    // then no prompt, just a note
    assert_eq!(app.input_mode, InputMode::Normal);
    let message = app.message.as_ref().expect("a message");
    assert!(
        message.content.contains("already ready"),
        "{}",
        message.content
    );
}

#[test]
fn should_refuse_to_change_draft_state_of_a_closed_pr() {
    // given a closed PR
    let mut app = app_with_draft_pr(true);
    let DiffSource::PullRequest(pr) = &mut app.diff_source else {
        panic!("expected PR mode");
    };
    pr.closed = true;
    // when :ready is run
    app.begin_set_draft_state(false);
    // then no prompt, just a warning
    assert_eq!(app.input_mode, InputMode::Normal);
    let message = app.message.as_ref().expect("a warning");
    assert_eq!(message.message_type, MessageType::Warning);
    assert!(message.content.contains("closed"), "{}", message.content);
}

#[test]
fn should_clear_draft_marks_once_the_forge_marks_the_pr_ready() {
    // given the forge has marked the open PR ready
    let mut app = app_with_draft_pr(true);
    let repository = ForgeRepository::github("github.com", "agavra", "tuicr");
    send_draft_state_result(&mut app, repository, 125, false, Ok(None));
    // when the result is applied
    app.poll_pr_draft_state_events();
    // then the info panel and the PR list no longer show it as a draft
    assert!(app.pr_draft_state_rx.is_none());
    assert!(!app.pr_info.as_ref().unwrap().details.is_draft);
    assert!(!pr_list_row_is_draft(&app));
    let message = app.message.as_ref().expect("a message");
    assert!(
        message.content.contains("PR #125 marked ready for review"),
        "{}",
        message.content
    );
}

#[test]
fn should_show_the_title_the_forge_rewrote_to_change_draft_state() {
    // given Gitea-style draft state carried in the title
    let mut app = app_with_draft_pr(false);
    let repository = ForgeRepository::github("github.com", "agavra", "tuicr");
    let title = "WIP: Add the thing".to_string();
    send_draft_state_result(&mut app, repository, 125, true, Ok(Some(title.clone())));
    // when the result is applied
    app.poll_pr_draft_state_events();
    // then the info panel, status bar source and PR list show the new title
    assert_eq!(app.pr_info.as_ref().unwrap().details.title, title);
    let DiffSource::PullRequest(pr) = &app.diff_source else {
        panic!("expected PR mode");
    };
    assert_eq!(pr.title, title);
    let crate::forge::selector::PullRequestsTab::Loaded { rows, .. } = &app.pr_tab else {
        panic!("expected a loaded PR list");
    };
    assert_eq!(rows[0].title, title);
}

#[test]
fn should_keep_draft_marks_and_report_when_the_forge_refuses() {
    // given the forge refused to mark the PR ready
    let mut app = app_with_draft_pr(true);
    let repository = ForgeRepository::github("github.com", "agavra", "tuicr");
    send_draft_state_result(
        &mut app,
        repository,
        125,
        false,
        Err("you lack write access to this PR".to_string()),
    );
    // when the result is applied
    app.poll_pr_draft_state_events();
    // then the PR still shows as a draft and the error is shown
    assert!(app.pr_info.as_ref().unwrap().details.is_draft);
    assert!(pr_list_row_is_draft(&app));
    let message = app.message.as_ref().expect("an error");
    assert_eq!(message.message_type, MessageType::Error);
    assert!(
        message.content.contains("write access"),
        "{}",
        message.content
    );
}

#[test]
fn should_drop_a_draft_state_failure_for_a_pr_that_is_no_longer_open() {
    let mut app = app_with_draft_pr(true);
    let other = ForgeRepository::github("github.com", "agavra", "other");
    send_draft_state_result(&mut app, other, 7, false, Err("boom".to_string()));
    app.poll_pr_draft_state_events();
    assert!(app.pr_draft_state_rx.is_none());
    assert!(app.message.is_none());
}

/// Apply a same-head reload that reports the open PR as merged or closed,
/// as `:e` does when the forge marks it read-only without moving HEAD.
fn apply_same_head_reload_read_only(app: &mut App, merged: bool) {
    let DiffSource::PullRequest(pr) = &app.diff_source else {
        panic!("expected PR mode");
    };
    let repository = pr.key.repository.clone();
    let number = pr.key.number;
    let head_sha = pr.key.head_sha.clone();
    let details = PullRequestDetails {
        repository: repository.clone(),
        number,
        title: pr.title.clone(),
        url: pr.url.clone(),
        state: if merged { "MERGED" } else { "CLOSED" }.to_string(),
        is_draft: false,
        author: None,
        head_ref_name: pr.head_ref_name.clone(),
        base_ref_name: pr.base_ref_name.clone(),
        head_sha: head_sha.clone(),
        base_sha: pr.base_sha.clone(),
        body: String::new(),
        updated_at: None,
        closed: true,
        merged_at: merged.then(chrono::Utc::now),
        diff_start_sha: None,
    };
    let diff_files = app.diff_files.clone();
    let session = app.session.clone();
    let pr_info = PullRequestInfo::from_details(details.clone());
    app.apply_same_head_pr_reload(crate::forge::pr_open::OpenedPullRequest {
        details,
        diff_files,
        session,
        key: PrSessionKey::new(repository, number, head_sha),
        commits: Vec::new(),
        review_metadata: Default::default(),
        pr_info,
    });
}

#[test]
fn should_refuse_submit_dispatch_when_same_head_reload_marks_pr_read_only_while_confirm_open() {
    for (merged, reason) in [(true, "merged"), (false, "closed")] {
        for event in [
            SubmitEvent::Approve,
            SubmitEvent::RequestChanges,
            SubmitEvent::Draft,
        ] {
            // given an open PR whose vote/pending-review confirmation modal is up
            let mut app = make_pr_app_with_single_modified_file("src/lib.rs");
            // A refusing loopback forge: if the guard is missing, the background
            // dispatch fails on the closed port instead of reaching a real forge.
            set_forge(&mut app, ForgeRepository::gerrit("127.0.0.1:9", "proj"));
            add_line_comment(
                &mut app,
                "src/lib.rs",
                11,
                line_comment(LineSide::New, Some(11), None),
            );
            app.start_submit(event);
            assert_eq!(app.input_mode, InputMode::SubmitConfirm, "{event:?}");
            assert!(app.submit_state.is_some(), "{event:?}");
            // when the in-flight same-head reload lands and marks it read-only
            apply_same_head_reload_read_only(&mut app, merged);
            // and the user presses y on the still-open confirmation
            crate::handler::handle_submit_confirm_action(
                &mut app,
                crate::input::Action::ConfirmYes,
            );
            // then nothing is dispatched and the stale modal closes with a warning
            assert!(
                app.pr_submit_state.is_none(),
                "{event:?} state={reason}: dispatch started"
            );
            assert!(app.pr_submit_rx.is_none(), "{event:?} state={reason}");
            assert!(app.submit_state.is_none(), "{event:?} state={reason}");
            assert_eq!(
                app.input_mode,
                InputMode::Normal,
                "{event:?} state={reason}"
            );
            let message = app.message.as_ref().expect("expected a warning");
            assert_eq!(message.message_type, MessageType::Warning);
            assert_eq!(
                message.content,
                format!(
                    "Cannot submit {}: PR is {reason}. Use :submit comment",
                    event.human_label()
                ),
                "{event:?} state={reason}"
            );
        }
    }

    // A Comment confirmation that outlives the reload is still allowed to dispatch.
    let mut app = make_pr_app_with_single_modified_file("src/lib.rs");
    set_forge(&mut app, ForgeRepository::gerrit("127.0.0.1:9", "proj"));
    add_line_comment(
        &mut app,
        "src/lib.rs",
        11,
        line_comment(LineSide::New, Some(11), None),
    );
    app.start_submit(SubmitEvent::Comment);
    assert_eq!(app.input_mode, InputMode::SubmitConfirm);
    apply_same_head_reload_read_only(&mut app, true);
    crate::handler::handle_submit_confirm_action(&mut app, crate::input::Action::ConfirmYes);
    assert!(
        app.pr_submit_state.is_some(),
        "comment dispatch should still start"
    );
}

#[test]
fn should_refuse_draft_state_dispatch_when_same_head_reload_marks_pr_read_only_while_confirm_open()
{
    for (merged, reason) in [(true, "merged"), (false, "closed")] {
        for draft in [true, false] {
            // given an open PR whose :draft / :ready confirmation modal is up
            let mut app = app_with_draft_pr(true);
            set_forge(&mut app, ForgeRepository::gerrit("127.0.0.1:9", "proj"));
            app.pr_info = Some(PullRequestInfo::from_details(pr_details(!draft)));
            app.begin_set_draft_state(draft);
            let expected_action = if draft {
                ConfirmAction::MarkDraft
            } else {
                ConfirmAction::MarkReady
            };
            assert_eq!(app.input_mode, InputMode::Confirm, "draft={draft}");
            assert_eq!(app.pending_confirm, Some(expected_action), "draft={draft}");
            assert_eq!(app.pending_draft_state, Some(draft), "draft={draft}");
            // when the in-flight same-head reload lands and marks it read-only
            apply_same_head_reload_read_only(&mut app, merged);
            // and the user presses y on the still-open confirmation
            crate::handler::handle_confirm_action(&mut app, crate::input::Action::ConfirmYes);
            // then no draft-state change is dispatched and the prompt closes with a warning
            assert!(
                app.pr_draft_state_rx.is_none(),
                "draft={draft} state={reason}: dispatch started"
            );
            assert_eq!(
                app.input_mode,
                InputMode::Normal,
                "draft={draft} state={reason}"
            );
            assert!(
                app.pending_confirm.is_none(),
                "draft={draft} state={reason}"
            );
            assert!(
                app.pending_draft_state.is_none(),
                "draft={draft} state={reason}"
            );
            let message = app.message.as_ref().expect("expected a warning");
            assert_eq!(message.message_type, MessageType::Warning);
            assert_eq!(
                message.content,
                format!("Cannot change draft state: PR is {reason}"),
                "draft={draft} state={reason}"
            );
        }
    }
}
