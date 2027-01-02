use crate::app::apply_review::recover_review_coverage;
use crate::app::*;
use crate::input::Action;
use crate::review_store::{ReviewStore, SessionRef};
use crate::vcs::traits::VcsType;
use std::sync::Mutex;

struct Reviews {
    dir: tempfile::TempDir,
}

impl Reviews {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("repo")).unwrap();
        crate::persistence::storage::set_test_reviews_dir(Some(dir.path().join("reviews")));
        Self { dir }
    }

    fn root(&self) -> PathBuf {
        self.dir.path().join("repo")
    }

    fn session(&self, head: &str, file: &DiffFile) -> ReviewSession {
        let mut session = ReviewSession::new(
            self.root(),
            head.into(),
            Some("main".into()),
            SessionDiffSource::CommitRange,
        );
        session.commit_range = Some(vec![head.into()]);
        session.add_diff_file(file);
        session
    }

    fn source(&self, file: &DiffFile) -> SessionRef {
        let mut source = self.session("source-head", file);
        source
            .files
            .get_mut(file.display_path())
            .unwrap()
            .mark_diff_reviewed(file);
        source.review_comments.push(Comment::new(
            "source question".into(),
            CommentType::from_id("note"),
            None,
        ));
        ReviewStore::new().save_review(&source).unwrap()
    }

    fn app(&self, files: Vec<DiffFile>) -> App {
        let info = VcsInfo {
            root_path: self.root(),
            head_commit: "destination-head".into(),
            branch_name: Some("main".into()),
            vcs_type: VcsType::Git,
        };
        let mut session = self.session("destination-head", &files[0]);
        for file in &files {
            session.add_diff_file(file);
        }
        App::build(
            Box::new(StubVcs {
                info: info.clone(),
                files: vec![],
                calls: Mutex::default(),
            }),
            info,
            Theme::dark(),
            None,
            false,
            files,
            session,
            DiffSource::CommitRange(vec!["destination-head".into()]),
            InputMode::Normal,
            vec![],
            None,
            None,
        )
        .unwrap()
    }
}

impl Drop for Reviews {
    fn drop(&mut self) {
        crate::persistence::storage::set_test_reviews_dir(None);
    }
}

struct StubVcs {
    info: VcsInfo,
    files: Vec<DiffFile>,
    calls: Mutex<Vec<Vec<String>>>,
}

impl VcsBackend for StubVcs {
    fn info(&self) -> &VcsInfo {
        &self.info
    }
    fn get_working_tree_diff(&self, _: &SyntaxHighlighter) -> Result<Vec<DiffFile>> {
        Ok(self.files.clone())
    }
    fn fetch_context_lines(
        &self,
        _: &Path,
        _: FileStatus,
        _: Option<&str>,
        _: u32,
        _: u32,
    ) -> Result<Vec<DiffLine>> {
        Ok(vec![])
    }
    fn file_line_count(&self, _: &Path, _: FileStatus, _: Option<&str>) -> Result<u32> {
        Ok(0)
    }
    fn get_commit_range_diff(
        &self,
        range: &ResolvedRevisionRange<'_>,
        _: &SyntaxHighlighter,
    ) -> Result<Vec<DiffFile>> {
        self.calls.lock().unwrap().push(range.commit_ids.to_vec());
        if self.files.is_empty() {
            Err(TuicrError::NoChanges)
        } else {
            Ok(self.files.clone())
        }
    }
    fn resolve_revision_range(&self, _: &str) -> Result<ResolvedRevisionRange<'static>> {
        panic!("applying a source must never re-resolve its revision expression");
    }
}

fn file(contents: &[&str]) -> DiffFile {
    let hunks: Vec<_> = contents
        .iter()
        .enumerate()
        .map(|(idx, content)| {
            let start = (idx * 30 + 10) as u32;
            DiffHunk {
                header: format!("@@ -{start},1 +{start},1 @@"),
                old_start: start,
                old_count: 1,
                new_start: start,
                new_count: 1,
                lines: vec![DiffLine {
                    origin: LineOrigin::Addition,
                    content: (*content).into(),
                    old_lineno: None,
                    new_lineno: Some(start),
                    raw_content: None,
                    highlighted_spans: None,
                    stage: None,
                }],
            }
        })
        .collect();
    DiffFile {
        old_path: Some("a.rs".into()),
        new_path: Some("a.rs".into()),
        status: FileStatus::Modified,
        content_hash: DiffFile::compute_content_hash(&hunks),
        hunks,
        is_binary: false,
        is_too_large: false,
        is_commit_message: false,
        is_unavailable: false,
    }
}

#[test]
fn should_apply_and_persist_marks_without_changing_the_source_or_destination_comments() {
    let reviews = Reviews::new();
    let source = reviews.source(&file(&["reviewed"]));
    let source_before = std::fs::read(source.path()).unwrap();
    let mut app = reviews.app(vec![file(&["reviewed", "new"])]);
    let id = app.session.id.clone();
    app.session.review_comments.push(Comment::new(
        "destination comment".into(),
        CommentType::from_id("note"),
        None,
    ));

    let applied = app.apply_review_from(&source).unwrap();
    assert_eq!(applied.hunks, 1);
    assert_eq!(applied.files, 0);
    assert_eq!(app.session.id, id);
    assert_eq!(app.session.review_comments.len(), 1);
    assert_eq!(
        app.session.review_comments[0].content,
        "destination comment"
    );
    let saved =
        crate::persistence::storage::load_session(app.session_path.as_deref().unwrap()).unwrap();
    assert_eq!(saved.files[&PathBuf::from("a.rs")].reviewed_hunks.len(), 1);
    assert_eq!(std::fs::read(source.path()).unwrap(), source_before);
    assert_eq!(app.apply_review_from(&source).unwrap().hunks, 0);
}

#[test]
fn should_merge_external_destination_marks_and_comments_before_applying() {
    let reviews = Reviews::new();
    let target = file(&["first", "second", "new"]);
    let source = reviews.source(&file(&["first"]));
    let mut app = reviews.app(vec![target.clone()]);
    let saved_path = app.save_current_session_merging_external().unwrap();
    let mut external = app.session.clone();
    external
        .files
        .get_mut(target.display_path())
        .unwrap()
        .toggle_hunk_reviewed(target.hunk_review_keys()[1].clone());
    external.review_comments.push(Comment::new(
        "external comment".into(),
        CommentType::from_id("note"),
        None,
    ));
    ReviewStore::new().save_review(&external).unwrap();

    assert_eq!(app.apply_review_from(&source).unwrap().hunks, 1);
    assert_eq!(
        app.session.files[target.display_path()]
            .reviewed_hunks
            .len(),
        2
    );
    assert_eq!(app.session.review_comments[0].content, "external comment");
    assert_eq!(app.session_path.as_deref(), Some(saved_path.as_path()));
}

#[test]
fn should_only_list_other_same_checkout_diff_reviews_with_marks_and_cancel_without_changes() {
    let reviews = Reviews::new();
    let source = reviews.source(&file(&["reviewed"]));
    let mut app = reviews.app(vec![file(&["reviewed", "new"])]);
    app.save_current_session_merging_external().unwrap();
    let before = serde_json::to_value(&app.session).unwrap();

    app.enter_apply_review();
    assert_eq!(app.input_mode, InputMode::ApplyReview);
    assert_eq!(app.apply_review.sources.len(), 1);
    assert_eq!(
        app.apply_review.selected_source().unwrap().session_ref,
        source
    );
    crate::handler::handle_apply_review_action(&mut app, Action::EnterSearchMode);
    crate::handler::handle_apply_review_action(&mut app, Action::Paste("no match".into()));
    assert!(app.apply_review.filtered_indices().is_empty());
    crate::handler::handle_apply_review_action(&mut app, Action::ExitMode);
    assert_eq!(app.input_mode, InputMode::ApplyReview);
    assert_eq!(app.apply_review.filtered_indices().len(), 1);
    crate::handler::handle_apply_review_action(&mut app, Action::ExitMode);
    assert_eq!(app.input_mode, InputMode::Normal);
    assert_eq!(serde_json::to_value(&app.session).unwrap(), before);
}

#[test]
fn should_reject_a_different_checkout_even_for_the_same_source_contents() {
    let reviews = Reviews::new();
    let other = reviews.dir.path().join("other");
    std::fs::create_dir(&other).unwrap();
    let mut source = reviews.session("source-head", &file(&["reviewed"]));
    source.repo_path = other;
    let source = ReviewStore::new().save_review(&source).unwrap();
    let mut app = reviews.app(vec![file(&["reviewed", "new"])]);
    let err = app.apply_review_from(&source).unwrap_err();
    let TuicrError::InvalidInput(message) = err else {
        panic!("unexpected error: {err:?}");
    };
    assert_eq!(
        message,
        "The source review must belong to this checkout (cross-worktree transfer is not supported)"
    );
}

#[test]
fn should_not_save_a_pending_comment_clear_when_applying_marks() {
    let reviews = Reviews::new();
    let source = reviews.source(&file(&["reviewed"]));
    let mut app = reviews.app(vec![file(&["reviewed", "new"])]);
    app.session.review_comments.push(Comment::new(
        "keep unless explicitly cleared".into(),
        CommentType::from_id("note"),
        None,
    ));
    let path = app.save_current_session_merging_external().unwrap();
    let before = std::fs::read(&path).unwrap();
    app.session.clear_comments(ClearScope::CommentsOnly);
    let current = serde_json::to_value(&app.session).unwrap();

    let err = app.apply_review_from(&source).unwrap_err();
    let TuicrError::InvalidInput(message) = err else {
        panic!("unexpected error: {err:?}");
    };
    assert_eq!(
        message,
        "Save or reload the pending comment clear before applying reviewed state"
    );
    assert_eq!(serde_json::to_value(&app.session).unwrap(), current);
    assert_eq!(std::fs::read(path).unwrap(), before);
}

#[test]
fn should_reject_a_destination_changed_while_the_source_picker_was_open() {
    let reviews = Reviews::new();
    reviews.source(&file(&["reviewed"]));
    let mut app = reviews.app(vec![file(&["reviewed", "new"])]);
    app.enter_apply_review();
    app.commit_selection_range = Some((0, 0));
    app.confirm_apply_review();
    assert_eq!(app.input_mode, InputMode::Normal);
    assert_eq!(
        app.message.as_ref().unwrap().content,
        "The destination review changed; run :apply-review again"
    );
    assert!(
        app.session.files[&PathBuf::from("a.rs")]
            .reviewed_hunks
            .is_empty()
    );
}

#[test]
fn should_preserve_the_parent_scope_when_applying_to_a_narrowed_selection() {
    let reviews = Reviews::new();
    let selected = file(&["selected"]);
    let parent = file(&["selected", "outside selection", "new"]);
    let source = reviews.source(&selected);
    let mut app = reviews.app(vec![parent.clone()]);
    let outside_key = parent.hunk_review_keys()[1].clone();
    app.session
        .files
        .get_mut(parent.display_path())
        .unwrap()
        .toggle_hunk_reviewed(outside_key.clone());
    app.diff_files = vec![selected.clone()];
    App::register_diff_files(&mut app.session, &app.diff_files, true);
    app.commit_selection_range = Some((0, 0));
    app.rebuild_annotations();

    let applied = app.apply_review_from(&source).unwrap();
    assert_eq!(applied.files, 1);
    let review = &app.session.files[parent.display_path()];
    assert_eq!(review.content_hash, Some(parent.content_hash));
    assert!(!review.is_reviewed());
    assert!(review.is_diff_reviewed(selected.content_hash));
    assert!(review.reviewed_hunks.contains(&outside_key));
    let saved =
        crate::persistence::storage::load_session(app.session_path.as_deref().unwrap()).unwrap();
    assert_eq!(
        saved.files[parent.display_path()].content_hash,
        Some(parent.content_hash)
    );
    assert!(
        saved.files[parent.display_path()]
            .reviewed_hunks
            .contains(&outside_key)
    );
}

#[test]
fn should_keep_the_cursor_scrolled_to_the_hunk_that_was_collapsed() {
    let reviews = Reviews::new();
    let source = reviews.source(&file(&["item 20"]));
    let contents: Vec<_> = (0..40).map(|idx| format!("item {idx}")).collect();
    let target = file(&contents.iter().map(String::as_str).collect::<Vec<_>>());
    let mut app = reviews.app(vec![target]);
    app.diff_state.viewport_height = 8;
    let row = app
        .line_annotations
        .iter()
        .position(|row| matches!(row, AnnotatedLine::DiffLine { hunk_idx: 20, .. }))
        .unwrap();
    app.move_cursor_to_annotation(row);
    app.apply_review_from(&source).unwrap();

    assert_eq!(
        app.diff_state.cursor_line,
        app.hunk_header_line(0, 20).unwrap()
    );
    assert!(
        app.diff_state.scroll_offset > 0,
        "import reset the viewport to the top"
    );
    assert!(app.diff_state.cursor_line >= app.diff_state.scroll_offset);
}

#[test]
fn should_advance_past_a_file_hidden_by_an_imported_whole_file_mark() {
    let reviews = Reviews::new();
    let first = file(&["reviewed"]);
    let source = reviews.source(&first);
    let mut second = file(&["unreviewed"]);
    second.old_path = Some("b.rs".into());
    second.new_path = Some("b.rs".into());
    let mut app = reviews.app(vec![first, second]);
    app.diff_state.viewport_height = 8;
    app.file_filter.show_reviewed = false;
    app.rebuild_annotations();

    assert_eq!(app.apply_review_from(&source).unwrap().files, 1);
    assert!(!app.file_idx_passes_filter(0));
    assert_eq!(app.diff_state.current_file_idx, 1);
    let row = &app.line_annotations[app.diff_state.cursor_line];
    let cursor_file = match row {
        AnnotatedLine::Expander { gap_id, .. } => Some(gap_id.file_idx),
        _ => annotation_file_idx(row),
    };
    assert_eq!(cursor_file, Some(1));
    assert!(app.is_cursor_visible());
}

#[test]
fn should_reject_unsupported_destinations_and_the_current_review() {
    let reviews = Reviews::new();
    let source = reviews.source(&file(&["reviewed"]));
    let mut app = reviews.app(vec![file(&["reviewed", "new"])]);
    let current = app.save_current_session_merging_external().unwrap();
    let err = app
        .apply_review_from(&SessionRef::from_path(current))
        .unwrap_err();
    let TuicrError::InvalidInput(message) = err else {
        panic!("unexpected error: {err:?}");
    };
    assert_eq!(message, "Choose a different saved review");

    app.diff_source = DiffSource::WorkingTree;
    let err = app.apply_review_from(&source).unwrap_err();
    let TuicrError::InvalidInput(message) = err else {
        panic!("unexpected error: {err:?}");
    };
    assert_eq!(
        message,
        "Apply reviewed state requires a local commit-range review"
    );
    assert!(
        app.session.files[&PathBuf::from("a.rs")]
            .reviewed_hunks
            .is_empty()
    );
}

#[test]
fn should_recover_legacy_coverage_from_stored_commits_only_and_skip_unverifiable_marks() {
    let reviews = Reviews::new();
    let old = file(&["reviewed"]);
    let mut source = reviews.session("stored-commit", &old);
    source
        .files
        .get_mut(old.display_path())
        .unwrap()
        .toggle_diff_reviewed(old.content_hash);
    source.revision_spec = Some("main..HEAD".into());
    let vcs = StubVcs {
        info: VcsInfo {
            root_path: reviews.root(),
            head_commit: "new-head".into(),
            branch_name: None,
            vcs_type: VcsType::Git,
        },
        files: vec![old.clone()],
        calls: Mutex::default(),
    };
    recover_review_coverage(&mut source, &vcs, Theme::dark().syntax_highlighter());
    assert_eq!(
        *vcs.calls.lock().unwrap(),
        vec![vec!["stored-commit".to_string()]]
    );
    assert_eq!(
        source.files[old.display_path()].reviewed_diff_hunks[&old.content_hash].len(),
        1
    );
    source
        .files
        .get_mut(old.display_path())
        .unwrap()
        .reviewed_diff_hunks
        .clear();
    let wrong = StubVcs {
        files: vec![file(&["different"])],
        ..vcs
    };
    recover_review_coverage(&mut source, &wrong, Theme::dark().syntax_highlighter());
    assert!(
        source.files[old.display_path()]
            .reviewed_diff_hunks
            .is_empty()
    );
}

#[cfg(unix)]
#[test]
fn should_leave_live_and_saved_marks_unchanged_if_saving_fails() {
    let reviews = Reviews::new();
    let source = reviews.source(&file(&["reviewed"]));
    let mut app = reviews.app(vec![file(&["reviewed", "new"])]);
    let destination = app.save_current_session_merging_external().unwrap();
    let before = serde_json::to_value(&app.session).unwrap();
    let saved = std::fs::read(&destination).unwrap();
    let blocker = reviews.dir.path().join("blocker");
    std::fs::write(&blocker, "not a directory").unwrap();
    crate::persistence::storage::set_test_reviews_dir(Some(blocker));

    let err = app.apply_review_from(&source).unwrap_err();
    let TuicrError::Io(io) = err else {
        panic!("unexpected error: {err:?}");
    };
    assert_eq!(io.kind(), std::io::ErrorKind::AlreadyExists);
    assert_eq!(io.raw_os_error(), Some(libc::EEXIST));
    assert_eq!(
        io.to_string(),
        std::io::Error::from_raw_os_error(libc::EEXIST).to_string()
    );
    assert_eq!(serde_json::to_value(&app.session).unwrap(), before);
    assert_eq!(std::fs::read(&destination).unwrap(), saved);
}
