use crate::app::*;

const SOME_HASH: u64 = 0xabc;

fn test_session() -> ReviewSession {
    let mut session = ReviewSession::new(
        PathBuf::from("/repo"),
        "abc1234".to_string(),
        Some("main".to_string()),
        SessionDiffSource::WorkingTree,
    );
    session.add_file(
        PathBuf::from("src/main.rs"),
        FileStatus::Modified,
        SOME_HASH,
    );
    session
}

fn comment(id: &str, content: &str) -> Comment {
    let mut comment = Comment::new(content.to_string(), CommentType::from_id("note"), None);
    comment.id = id.to_string();
    comment
}

fn push_file_comment(session: &mut ReviewSession, id: &str, content: &str) {
    session
        .get_file_mut(&PathBuf::from("src/main.rs"))
        .unwrap()
        .file_comments
        .push(comment(id, content));
}

fn file_comment_ids(session: &ReviewSession) -> Vec<String> {
    session
        .files
        .get(&PathBuf::from("src/main.rs"))
        .unwrap()
        .file_comments
        .iter()
        .map(|comment| comment.id.clone())
        .collect()
}

#[test]
fn should_merge_external_comment_without_losing_local_comment() {
    let base = test_session();
    let mut current = base.clone();
    let mut latest = base.clone();

    push_file_comment(&mut current, "local", "from tui");
    push_file_comment(&mut latest, "external", "from cli");

    let changed = App::merge_external_session_changes(&mut current, &base, &latest);

    assert_eq!(changed, 1);
    assert_eq!(file_comment_ids(&current), vec!["local", "external"]);
}

#[test]
fn should_not_resurrect_locally_deleted_comment_when_disk_is_unchanged() {
    let mut base = test_session();
    push_file_comment(&mut base, "deleted", "old");
    let mut current = base.clone();
    current
        .get_file_mut(&PathBuf::from("src/main.rs"))
        .unwrap()
        .file_comments
        .clear();
    let latest = base.clone();

    let changed = App::merge_external_session_changes(&mut current, &base, &latest);

    assert_eq!(changed, 0);
    assert!(file_comment_ids(&current).is_empty());
}

#[test]
fn should_apply_external_edit_when_comment_is_unchanged_locally() {
    let mut base = test_session();
    push_file_comment(&mut base, "same", "old");
    let mut current = base.clone();
    let mut latest = base.clone();
    latest
        .get_file_mut(&PathBuf::from("src/main.rs"))
        .unwrap()
        .file_comments[0]
        .content = "new".to_string();

    let changed = App::merge_external_session_changes(&mut current, &base, &latest);

    assert_eq!(changed, 1);
    assert_eq!(
        current
            .files
            .get(&PathBuf::from("src/main.rs"))
            .unwrap()
            .file_comments[0]
            .content,
        "new"
    );
}

#[test]
fn should_merge_external_pr_description_reviewed_mark() {
    let base = test_session();
    let mut current = base.clone();
    let mut latest = base.clone();
    latest.pr_description_reviewed = true;

    let changed = App::merge_external_session_changes(&mut current, &base, &latest);

    assert_eq!(changed, 1);
    assert!(current.pr_description_reviewed);
}

#[test]
fn should_keep_local_pr_description_reviewed_mark_over_stale_disk_state() {
    let base = test_session();
    let mut current = base.clone();
    let latest = base.clone();
    current.pr_description_reviewed = true;

    let changed = App::merge_external_session_changes(&mut current, &base, &latest);

    assert_eq!(changed, 0);
    assert!(current.pr_description_reviewed);
}

fn main_hunks(session: &ReviewSession) -> Vec<String> {
    session.files[&PathBuf::from("src/main.rs")]
        .reviewed_hunks
        .iter()
        .cloned()
        .collect()
}

fn mark_hunk(session: &mut ReviewSession, key: &str) {
    session
        .get_file_mut(&PathBuf::from("src/main.rs"))
        .unwrap()
        .reviewed_hunks
        .insert(key.to_string());
}

#[test]
fn should_apply_an_external_hunk_clear_while_keeping_a_local_hunk_mark() {
    let mut base = test_session();
    mark_hunk(&mut base, "a");
    let mut current = base.clone();
    mark_hunk(&mut current, "local");
    let mut latest = base.clone();
    latest
        .get_file_mut(&PathBuf::from("src/main.rs"))
        .unwrap()
        .reviewed_hunks
        .clear();

    let changed = App::merge_external_session_changes(&mut current, &base, &latest);

    assert_eq!(changed, 1);
    assert_eq!(main_hunks(&current), vec!["local"]);
}

#[test]
fn should_merge_an_external_hunk_mark_and_keep_a_local_one() {
    let base = test_session();
    let mut current = base.clone();
    mark_hunk(&mut current, "local");
    let mut latest = base.clone();
    mark_hunk(&mut latest, "external");

    App::merge_external_session_changes(&mut current, &base, &latest);

    assert_eq!(main_hunks(&current), vec!["external", "local"]);
}

#[test]
fn should_merge_external_per_diff_marks_without_losing_local_ones() {
    let path = PathBuf::from("src/main.rs");
    let base = test_session();
    let mut current = base.clone();
    let mut latest = base.clone();
    current.get_file_mut(&path).unwrap().toggle_diff_reviewed(1);
    latest.get_file_mut(&path).unwrap().toggle_diff_reviewed(2);

    let changed = App::merge_external_session_changes(&mut current, &base, &latest);

    assert_eq!(changed, 1);
    let marks: Vec<_> = current.files[&path]
        .reviewed_diffs
        .iter()
        .copied()
        .collect();
    assert_eq!(marks, vec![1, 2]);
}

/// Coverage follows the merged diff marks: local removals survive external
/// saves, independent additions combine, and external removals prune coverage.
#[test]
fn should_merge_coverage_only_for_surviving_diff_marks() {
    let path = PathBuf::from("src/main.rs");
    let mut base = test_session();
    let review = base.get_file_mut(&path).unwrap();
    review.toggle_diff_reviewed(1);
    review
        .reviewed_diff_hunks
        .insert(1, ["first".into()].into());
    let mut current = base.clone();
    let mut latest = base.clone();
    let review = current.get_file_mut(&path).unwrap();
    review.toggle_diff_reviewed(1);
    review.toggle_diff_reviewed(2);
    review
        .reviewed_diff_hunks
        .insert(2, ["local".into()].into());
    let review = latest.get_file_mut(&path).unwrap();
    review.toggle_diff_reviewed(3);
    review
        .reviewed_diff_hunks
        .insert(3, ["external".into()].into());

    App::merge_external_session_changes(&mut current, &base, &latest);
    let review = &current.files[&path];
    assert_eq!(review.reviewed_diffs, [2, 3].into());
    assert_eq!(
        review.reviewed_diff_hunks,
        [
            (2, ["local".into()].into()),
            (3, ["external".into()].into())
        ]
        .into()
    );

    let base = current.clone();
    let mut latest = base.clone();
    latest.get_file_mut(&path).unwrap().toggle_diff_reviewed(2);
    App::merge_external_session_changes(&mut current, &base, &latest);
    assert!(!current.files[&path].reviewed_diff_hunks.contains_key(&2));
    assert!(current.files[&path].reviewed_diff_hunks.contains_key(&3));
}

/// Another writer reloaded a newer diff (unmarked) of a file marked here:
/// the whole-review flag must keep following this session's own diff.
#[test]
fn should_keep_the_whole_review_flag_in_step_with_per_diff_marks_after_merge() {
    let path = PathBuf::from("src/main.rs");
    let mut base = test_session();
    base.get_file_mut(&path)
        .unwrap()
        .toggle_diff_reviewed(SOME_HASH);
    let mut current = base.clone();
    let mut latest = base.clone();
    latest.add_file(path.clone(), FileStatus::Modified, SOME_HASH + 1);
    assert!(!latest.is_file_reviewed(&path));

    App::merge_external_session_changes(&mut current, &base, &latest);

    assert!(current.is_file_reviewed(&path));
}

/// The other writer marked its own, newer diff: that mark must not cover this
/// session's diff.
#[test]
fn should_not_adopt_a_whole_review_flag_made_on_another_diff() {
    let path = PathBuf::from("src/main.rs");
    let base = test_session();
    let mut current = base.clone();
    let mut latest = base.clone();
    latest.add_file(path.clone(), FileStatus::Modified, SOME_HASH + 1);
    latest
        .get_file_mut(&path)
        .unwrap()
        .toggle_diff_reviewed(SOME_HASH + 1);

    App::merge_external_session_changes(&mut current, &base, &latest);

    assert!(!current.is_file_reviewed(&path));
    assert!(current.files[&path].is_diff_reviewed(SOME_HASH + 1));
}

/// `test_session` with `src/main.rs` reviewed, as read from a file saved
/// before `reviewed_diffs` existed.
fn legacy_reviewed_session() -> ReviewSession {
    let mut session = test_session();
    session
        .get_file_mut(&PathBuf::from("src/main.rs"))
        .unwrap()
        .reviewed = true;
    let mut json = serde_json::to_value(&session).unwrap();
    for file in json["files"].as_object_mut().unwrap().values_mut() {
        file.as_object_mut().unwrap().remove("reviewed_diffs");
    }
    serde_json::from_value(json).unwrap()
}

/// #1028 review: a session saved before per-diff marks only holds the
/// whole-review flag; a mark made on one commit must not drop it on save,
/// which merges the session with the file on disk.
#[test]
fn should_keep_a_legacy_whole_review_mark_after_a_narrowed_mark_and_a_save() {
    let path = PathBuf::from("src/main.rs");
    let base = legacy_reviewed_session();
    let mut current = base.clone();
    let latest = base.clone();
    current
        .get_file_mut(&path)
        .unwrap()
        .toggle_diff_reviewed(SOME_HASH + 1);

    App::merge_external_session_changes(&mut current, &base, &latest);

    assert!(current.is_file_reviewed(&path));
    assert!(current.files[&path].is_diff_reviewed(SOME_HASH + 1));
}

/// #1028 review: the legacy mark must also survive a per-diff mark that
/// arrives through an external edit, not only through `r`.
#[test]
fn should_keep_a_legacy_whole_review_mark_after_an_external_narrowed_mark() {
    let path = PathBuf::from("src/main.rs");
    let base = legacy_reviewed_session();
    let mut current = base.clone();
    let mut latest = base.clone();
    latest
        .files
        .get_mut(&path)
        .unwrap()
        .reviewed_diffs
        .insert(SOME_HASH + 1);

    App::merge_external_session_changes(&mut current, &base, &latest);

    assert!(current.is_file_reviewed(&path));
}

/// `test_session` as read from a file saved before content hashes existed,
/// which leaves `reviewed` nothing to be derived from.
fn hashless_session(reviewed: bool) -> ReviewSession {
    let mut json = serde_json::to_value(test_session()).unwrap();
    for file in json["files"].as_object_mut().unwrap().values_mut() {
        let file = file.as_object_mut().unwrap();
        file.insert("reviewed".to_string(), reviewed.into());
        file.remove("content_hash");
        file.remove("reviewed_diffs");
    }
    serde_json::from_value(json).unwrap()
}

#[test]
fn should_apply_an_external_clear_to_a_file_saved_without_a_content_hash() {
    let path = PathBuf::from("src/main.rs");
    let base = hashless_session(true);
    let mut current = base.clone();
    let mut latest = base.clone();
    latest.clear_comments(ClearScope::CommentsAndReviewed);

    App::merge_external_session_changes(&mut current, &base, &latest);

    assert!(!current.is_file_reviewed(&path));
}

#[test]
fn should_adopt_an_external_mark_on_a_file_saved_without_a_content_hash() {
    let path = PathBuf::from("src/main.rs");
    let base = ReviewSession::new(
        PathBuf::from("/repo"),
        "abc1234".to_string(),
        Some("main".to_string()),
        SessionDiffSource::WorkingTree,
    );
    let mut current = hashless_session(false);
    let latest = hashless_session(true);

    App::merge_external_session_changes(&mut current, &base, &latest);

    assert!(current.is_file_reviewed(&path));
}
