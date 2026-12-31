use super::*;
use crate::model::{Comment, CommentType, FileStatus};
use tempfile::tempdir;

fn test_session(repo_path: PathBuf) -> ReviewSession {
    let mut session = ReviewSession::new(
        repo_path,
        "abc1234".to_string(),
        Some("main".to_string()),
        SessionDiffSource::WorkingTree,
    );
    session.add_file(PathBuf::from("src/main.rs"), FileStatus::Modified, 0);
    session
}

struct ConfiguredReviewsDir;

impl ConfiguredReviewsDir {
    fn new(path: &Path) -> Self {
        set_test_reviews_dir(Some(path.to_path_buf()));
        Self
    }
}

impl Drop for ConfiguredReviewsDir {
    fn drop(&mut self) {
        set_test_reviews_dir(None);
    }
}

fn checkout_with_origin(url: &str) -> tempfile::TempDir {
    let checkout = tempdir().unwrap();
    git2::Repository::init(checkout.path())
        .unwrap()
        .remote("origin", url)
        .unwrap();
    checkout
}

#[cfg(unix)]
struct SymlinkReviewFixture {
    _temp: tempfile::TempDir,
    reviews_dir: PathBuf,
    alias_repo: PathBuf,
    backing: PathBuf,
    kept: PathBuf,
    links: [PathBuf; 2],
    candidate_paths: Vec<PathBuf>,
}

#[cfg(unix)]
impl SymlinkReviewFixture {
    fn new() -> Self {
        let temp = tempdir().unwrap();
        let repo = temp.path().join("repo");
        let alias_repo = temp.path().join("alias-repo");
        fs::create_dir_all(&repo).unwrap();
        fs::create_dir_all(&alias_repo).unwrap();
        let reviews_dir = temp.path().join("reviews");

        let session = test_session(repo);
        assert!(!session.has_comments() && !session.has_reviewed_state());
        let backing = save_session_in_dir(&session, &reviews_dir).unwrap();
        let mut kept_session = session.clone();
        kept_session.base_commit = "kept".to_string();
        kept_session.review_comments.push(Comment::new(
            "keep this review".to_string(),
            CommentType::from_id("note"),
            None,
        ));
        let kept = save_session_in_dir(&kept_session, &reviews_dir).unwrap();
        let links = [
            reviews_dir.join("sessions/direct.json"),
            reviews_dir.join("sessions/chained.json"),
        ];
        std::os::unix::fs::symlink(&backing, &links[0]).unwrap();
        std::os::unix::fs::symlink(&links[0], &links[1]).unwrap();
        let candidate_paths = vec![
            links[0].clone(),
            links[1].clone(),
            reviews_dir.join("sessions/../sessions/chained.json"),
        ];
        let mut manifest = manifest::load_manifest(&reviews_dir).unwrap();
        let backing_entry = manifest
            .iter()
            .find(|(_, entry)| reviews_dir.join(&entry.path) == backing)
            .unwrap()
            .1
            .clone();
        for (index, path) in candidate_paths.iter().enumerate() {
            assert_eq!(
                fs::canonicalize(path).unwrap(),
                fs::canonicalize(&backing).unwrap()
            );
            let mut alias = backing_entry.clone();
            alias.path = path.strip_prefix(&reviews_dir).unwrap().to_path_buf();
            // Prune selects the aliases, so the backing record must be cleaned
            // even when its own repository and age exclude it from candidates.
            alias.canonical_repo_path = Some(fs::canonicalize(&alias_repo).unwrap());
            alias.updated_at = Utc::now() - chrono::Duration::days(2);
            manifest
                .entries
                .insert(format!("alias-{index}"), vec![alias]);
        }
        manifest::save_manifest(&reviews_dir, &manifest).unwrap();
        assert_eq!(manifest.len(), 5);
        Self {
            _temp: temp,
            reviews_dir,
            alias_repo,
            backing,
            kept,
            links,
            candidate_paths,
        }
    }

    fn assert_backing_removed(&self, kept_before: &[u8]) {
        assert!(
            !self.backing.exists(),
            "deleting through a symlink must delete the backing review JSON"
        );
        for path in &self.links {
            assert!(
                fs::symlink_metadata(path).unwrap().is_symlink(),
                "deletion must leave the symlink itself in place: {}",
                path.display()
            );
            assert!(!path.exists(), "the retained symlink must now dangle");
        }
        assert_eq!(fs::read(&self.kept).unwrap(), kept_before);
        let manifest = manifest::load_manifest(&self.reviews_dir).unwrap();
        assert_eq!(
            manifest.len(),
            1,
            "all matching backing and alias records must be removed"
        );
        assert_eq!(
            self.reviews_dir
                .join(&manifest.iter().next().unwrap().1.path),
            self.kept
        );
    }
}

// ---- TUI and automatic cleanup ----

#[test]
fn should_keep_an_empty_session_a_live_tuicr_has_open() {
    // An agent emptying a session through `tuicr review delete` must not
    // pull the file out from under the TUI polling it (#769).
    let temp = tempdir().unwrap();
    let reviews_dir = temp.path().join("reviews");
    let repo = temp.path().join("repo");
    fs::create_dir_all(&repo).unwrap();
    let session = test_session(repo.clone());
    let path = save_session_in_dir(&session, &reviews_dir).unwrap();
    mark_session_active_in_dir(&session, &path, &reviews_dir).unwrap();

    assert!(!delete_session_if_empty_and_inactive_in_dir(&path, &reviews_dir).unwrap());
    assert!(path.exists(), "the open session must survive");

    // Once the TUI is gone, an empty session is cleaned up as before.
    clear_active_session_for_pid_in_dir(&reviews_dir).unwrap();
    assert!(delete_session_if_empty_and_inactive_in_dir(&path, &reviews_dir).unwrap());
    assert!(!path.exists());
}

#[test]
fn should_delete_empty_session_and_manifest_entry() {
    let temp = tempdir().unwrap();
    let reviews_dir = temp.path().join("reviews");
    let repo = temp.path().join("repo");
    fs::create_dir_all(&repo).unwrap();
    let _configured = ConfiguredReviewsDir::new(&reviews_dir);
    let session = test_session(repo.clone());
    let path = save_session_in_dir(&session, &reviews_dir).unwrap();
    assert!(path.exists());

    assert!(delete_session_if_empty(&path).unwrap());

    assert!(!path.exists());
    let sessions = load_latest_session_for_context(
        &repo,
        Some("main"),
        "abc1234",
        SessionDiffSource::WorkingTree,
        None,
    )
    .unwrap();
    assert!(sessions.is_none());
}

#[test]
fn should_keep_reviewed_only_session_on_empty_delete() {
    let temp = tempdir().unwrap();
    let reviews_dir = temp.path().join("reviews");
    let repo = temp.path().join("repo");
    fs::create_dir_all(&repo).unwrap();
    let _configured = ConfiguredReviewsDir::new(&reviews_dir);
    let mut session = test_session(repo.clone());
    session
        .get_file_mut(&PathBuf::from("src/main.rs"))
        .unwrap()
        .mark_reviewed();
    let path = save_session_in_dir(&session, &reviews_dir).unwrap();
    assert!(path.exists());

    assert!(!delete_session_if_empty(&path).unwrap());
    assert!(path.exists(), "reviewed session must survive empty-delete");
}

#[test]
fn should_report_false_when_deleting_missing_session() {
    let temp = tempdir().unwrap();
    let reviews_dir = temp.path().join("reviews");
    let _configured = ConfiguredReviewsDir::new(&reviews_dir);
    let missing = reviews_dir.join("does-not-exist.json");
    assert!(!delete_session_if_empty(&missing).unwrap());
}

#[test]
fn should_remove_manifest_entry_after_checkout_is_deleted() {
    let temp = tempdir().unwrap();
    let reviews_dir = temp.path().join("reviews");
    let checkout = checkout_with_origin("https://github.com/agavra/tuicr");
    let session = test_session(checkout.path().to_path_buf());
    let path = save_session_in_dir(&session, &reviews_dir).unwrap();
    drop(checkout);

    assert_eq!(
        delete_inactive_session_in_dir(&path, &reviews_dir).unwrap(),
        DeleteOutcome::Deleted
    );
    let manifest = manifest::load_manifest(&reviews_dir).unwrap();
    assert!(
        manifest.is_empty(),
        "deleting a stale worktree session must not leave an orphaned manifest entry"
    );
}

#[test]
fn should_refuse_to_delete_a_session_marked_active_after_listing() {
    let temp = tempdir().unwrap();
    let reviews_dir = temp.path().join("reviews");
    let repo = temp.path().join("repo");
    fs::create_dir_all(&repo).unwrap();
    let session = test_session(repo.clone());
    let path = save_session_in_dir(&session, &reviews_dir).unwrap();
    // Registered only now, as if another tuicr opened it after a caller
    // took its listing snapshot.
    mark_session_active_in_dir(&session, &path, &reviews_dir).unwrap();

    let outcome = delete_inactive_session_in_dir(&path, &reviews_dir).unwrap();

    assert_eq!(outcome, DeleteOutcome::Active);
    assert!(path.exists());

    clear_active_session_for_pid_in_dir(&reviews_dir).unwrap();
    let outcome = delete_inactive_session_in_dir(&path, &reviews_dir).unwrap();
    assert_eq!(outcome, DeleteOutcome::Deleted);
    assert!(!path.exists());
}

#[test]
fn should_refuse_own_pid_delete_while_another_process_has_it_open() {
    struct LiveOwner(std::process::Child);
    impl Drop for LiveOwner {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    #[cfg(windows)]
    let mut command = {
        let mut command = std::process::Command::new("powershell.exe");
        command.args([
            "-NoProfile",
            "-Command",
            "[Console]::In.ReadToEnd() | Out-Null",
        ]);
        command
    };
    #[cfg(not(windows))]
    let mut command = std::process::Command::new("cat");
    // Holding stdin open keeps the owner alive until this test drops it.
    let mut owner = LiveOwner(
        command
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap(),
    );
    assert!(owner.0.try_wait().unwrap().is_none());

    let temp = tempdir().unwrap();
    let reviews_dir = temp.path().join("reviews");
    let repo = temp.path().join("repo");
    fs::create_dir_all(&repo).unwrap();
    let session = test_session(repo.clone());
    let path = save_session_in_dir(&session, &reviews_dir).unwrap();
    mark_session_active_in_dir(&session, &path, &reviews_dir).unwrap();
    mark_session_active_for_pid_in_dir(&session, &path, &reviews_dir, owner.0.id()).unwrap();

    let outcome = delete_inactive_session_except_own_pid_in_dir(&path, &reviews_dir).unwrap();

    assert_eq!(outcome, DeleteOutcome::Active);
    assert!(path.exists());
}

#[test]
fn should_remove_own_pid_entry_from_active_sessions_when_deleting_open_session() {
    let temp = tempdir().unwrap();
    let reviews_dir = temp.path().join("reviews");
    let repo = temp.path().join("repo");
    fs::create_dir_all(&repo).unwrap();
    let session = test_session(repo.clone());
    let path = save_session_in_dir(&session, &reviews_dir).unwrap();
    mark_session_active_in_dir(&session, &path, &reviews_dir).unwrap();

    let outcome = delete_inactive_session_except_own_pid_in_dir(&path, &reviews_dir).unwrap();
    assert_eq!(outcome, DeleteOutcome::Deleted);

    // Recreate a session at the same deterministic path while this process is still alive:
    // a stale own-PID entry in active_sessions.json must not resurrect and block deletion.
    let recreated = save_session_in_dir(&session, &reviews_dir).unwrap();
    assert_eq!(recreated, path);
    let active = active_session_paths_in_dir(&reviews_dir).unwrap();
    assert!(
        !active.contains(&normalize_path_for_comparison(&path)),
        "deleted session path should not remain in active_sessions.json"
    );
    assert_eq!(
        delete_inactive_session_in_dir(&path, &reviews_dir).unwrap(),
        DeleteOutcome::Deleted
    );
}

#[test]
fn should_keep_own_pid_active_entry_when_deleting_a_different_session() {
    let temp = tempdir().unwrap();
    let reviews_dir = temp.path().join("reviews");
    let repo = temp.path().join("repo");
    fs::create_dir_all(&repo).unwrap();
    let open_session = test_session(repo.clone());
    let other_session = ReviewSession::new(
        repo,
        "abc1234".to_string(),
        Some("main".to_string()),
        SessionDiffSource::Staged,
    );
    let open_path = save_session_in_dir(&open_session, &reviews_dir).unwrap();
    let other_path = save_session_in_dir(&other_session, &reviews_dir).unwrap();
    mark_session_active_in_dir(&open_session, &open_path, &reviews_dir).unwrap();

    let outcome = delete_inactive_session_except_own_pid_in_dir(&other_path, &reviews_dir).unwrap();
    assert_eq!(outcome, DeleteOutcome::Deleted);

    let active = active_session_paths_in_dir(&reviews_dir).unwrap();
    assert!(
        active.contains(&normalize_path_for_comparison(&open_path)),
        "deleting a different session must keep the currently open session active"
    );
}

#[test]
fn should_not_delete_corrupt_session_through_tui_cleanup_path() {
    let temp = tempdir().unwrap();
    let reviews_dir = temp.path().join("reviews");
    let repo = temp.path().join("repo");
    fs::create_dir_all(&repo).unwrap();
    let session = test_session(repo);
    let path = save_session_in_dir(&session, &reviews_dir).unwrap();
    fs::write(&path, "{ invalid json").unwrap();

    let err = delete_inactive_session_in_dir(&path, &reviews_dir).unwrap_err();

    assert!(matches!(err, TuicrError::CorruptedSession(_)));
    assert!(path.exists());
}

#[test]
fn should_keep_session_when_automatic_cleanup_manifest_write_fails() {
    for inactive_only in [false, true] {
        let temp = tempdir().unwrap();
        let reviews_dir = temp.path().join("reviews");
        let repo = temp.path().join("repo");
        fs::create_dir_all(&repo).unwrap();
        let _configured = ConfiguredReviewsDir::new(&reviews_dir);
        let session = test_session(repo.clone());
        let path = save_session_in_dir(&session, &reviews_dir).unwrap();
        assert!(!session.has_comments() && !session.has_reviewed_state());
        let session_before = fs::read(&path).unwrap();
        let index_before = fs::read(reviews_dir.join(MANIFEST_FILENAME)).unwrap();
        fs::create_dir(reviews_dir.join("index.json.tmp")).unwrap();

        let result = if inactive_only {
            delete_session_if_empty_and_inactive_in_dir(&path, &reviews_dir)
        } else {
            delete_session_if_empty(&path)
        };

        assert!(matches!(result, Err(TuicrError::Io(_))));
        assert_eq!(
            fs::read(&path).ok(),
            Some(session_before),
            "automatic cleanup must keep the session when the manifest write fails"
        );
        assert_eq!(
            fs::read(reviews_dir.join(MANIFEST_FILENAME)).unwrap(),
            index_before
        );
    }
}

#[test]
fn should_keep_session_and_index_when_tui_manifest_write_fails() {
    for own_pid in [false, true] {
        let temp = tempdir().unwrap();
        let reviews_dir = temp.path().join("reviews");

        let mut session = test_session(temp.path().to_path_buf());
        session.review_comments.push(Comment::new(
            "saved comment".to_string(),
            CommentType::from_id("note"),
            None,
        ));
        let session_path = save_session_in_dir(&session, &reviews_dir).unwrap();
        if own_pid {
            mark_session_active_in_dir(&session, &session_path, &reviews_dir).unwrap();
        }
        assert!(load_session(&session_path).unwrap().has_comments());
        let session_before = fs::read(&session_path).unwrap();
        let index = reviews_dir.join("index.json");
        let index_before = fs::read(&index).unwrap();
        fs::create_dir(reviews_dir.join("index.json.tmp")).unwrap();

        let result = if own_pid {
            delete_inactive_session_except_own_pid_in_dir(&session_path, &reviews_dir)
        } else {
            delete_inactive_session_in_dir(&session_path, &reviews_dir)
        };

        assert!(matches!(result, Err(TuicrError::Io(_))));
        assert_eq!(
            fs::read(&session_path).ok(),
            Some(session_before),
            "TUI deletion must keep the saved review when the manifest write fails (own_pid={own_pid})"
        );
        assert_eq!(fs::read(&index).unwrap(), index_before);
    }
}

// ---- CLI removal and index recovery ----

#[test]
fn should_refuse_to_remove_active_session_without_changing_storage() {
    for (if_empty, corrupt_index) in [(false, false), (true, false), (false, true)] {
        let temp = tempdir().unwrap();
        let repo = temp.path().join("repo");
        fs::create_dir_all(&repo).unwrap();
        let reviews_dir = temp.path().join("reviews");

        let session = test_session(repo.clone());
        let session_path = save_session_in_dir(&session, &reviews_dir).unwrap();
        mark_session_active_in_dir(&session, &session_path, &reviews_dir).unwrap();
        assert!(
            active_session_paths_in_dir(&reviews_dir)
                .unwrap()
                .contains(&normalize_active_path(&session_path))
        );
        let session_before = fs::read(&session_path).unwrap();
        let index = reviews_dir.join("index.json");
        if corrupt_index {
            fs::write(&index, b"{ invalid json").unwrap();
        }
        let manifest_before = fs::read(&index).unwrap();
        let active_before = fs::read(reviews_dir.join("active_sessions.json")).unwrap();

        let outcome = remove_review_session_in_dir(&session_path, &reviews_dir, if_empty).unwrap();

        assert_eq!(outcome, RemoveSessionOutcome::Active);
        assert_eq!(fs::read(&session_path).unwrap(), session_before);
        assert_eq!(fs::read(index).unwrap(), manifest_before);
        assert!(!reviews_dir.join("index.json.corrupt").exists());
        assert_eq!(
            fs::read(reviews_dir.join("active_sessions.json")).unwrap(),
            active_before
        );
    }
}

#[test]
fn should_require_readable_session_for_removal() {
    for if_empty in [false, true] {
        for index_state in ["healthy", "missing", "corrupt"] {
            let temp = tempdir().unwrap();
            let repo = temp.path().join("repo");
            fs::create_dir_all(&repo).unwrap();
            let reviews_dir = temp.path().join("reviews");

            let session_path =
                save_session_in_dir(&test_session(repo.clone()), &reviews_dir).unwrap();
            let mut healthy = test_session(repo.clone());
            healthy.base_commit = "healthy".to_string();
            let healthy_path = save_session_in_dir(&healthy, &reviews_dir).unwrap();
            let healthy_before = fs::read(&healthy_path).unwrap();
            fs::write(&session_path, b"{ invalid json").unwrap();
            assert!(matches!(
                load_session(&session_path),
                Err(TuicrError::CorruptedSession(_))
            ));
            let session_before = fs::read(&session_path).unwrap();
            let index = reviews_dir.join("index.json");
            let index_before = fs::read(&index).unwrap();
            match index_state {
                "corrupt" => fs::write(&index, b"{ invalid index").unwrap(),
                "missing" => fs::remove_file(&index).unwrap(),
                _ => {}
            }

            let result = remove_review_session_in_dir(&session_path, &reviews_dir, if_empty);

            assert!(
                matches!(result, Err(TuicrError::CorruptedSession(_))),
                "rm (if_empty={if_empty}, index_state={index_state}) must refuse corrupt session JSON: {result:?}"
            );
            assert_eq!(fs::read(&session_path).unwrap(), session_before);
            assert_eq!(fs::read(&healthy_path).unwrap(), healthy_before);
            let listed = list_sessions_for_selector_in_dir(&reviews_dir, &repo).unwrap();
            assert_eq!(listed.len(), if index_state == "healthy" { 2 } else { 1 });
            assert!(
                listed
                    .iter()
                    .any(|(_, entry)| reviews_dir.join(&entry.path) == healthy_path)
            );
            if index_state == "healthy" {
                assert_eq!(fs::read(&index).unwrap(), index_before);
            }
            if index_state == "corrupt" {
                assert_eq!(
                    fs::read(reviews_dir.join("index.json.corrupt")).unwrap(),
                    b"{ invalid index"
                );
            }
        }
    }
}

#[test]
fn should_recover_the_index_when_removing_a_session() {
    for if_empty in [false, true] {
        for corrupt_index in [false, true] {
            let temp = tempdir().unwrap();
            let repo = temp.path().join("repo");
            fs::create_dir_all(&repo).unwrap();
            let reviews_dir = temp.path().join("reviews");

            let session_path =
                save_session_in_dir(&test_session(repo.clone()), &reviews_dir).unwrap();
            let mut kept = test_session(repo.clone());
            kept.base_commit = "kept".to_string();
            let kept_path = save_session_in_dir(&kept, &reviews_dir).unwrap();
            let kept_before = fs::read(&kept_path).unwrap();
            assert!(load_session(&session_path).is_ok());
            let index = reviews_dir.join("index.json");
            if corrupt_index {
                fs::write(&index, b"{ invalid index").unwrap();
            } else {
                fs::remove_file(&index).unwrap();
            }

            let removed =
                remove_review_session_in_dir(&session_path, &reviews_dir, if_empty).unwrap();

            assert!(matches!(
                removed,
                RemoveSessionOutcome::Removed(entry) if entry.path == session_path
            ));
            assert!(!session_path.exists());
            assert_eq!(fs::read(&kept_path).unwrap(), kept_before);
            let manifest = manifest::load_manifest(&reviews_dir).unwrap();
            assert_eq!(manifest.len(), 1);
            assert_eq!(
                reviews_dir.join(&manifest.iter().next().unwrap().1.path),
                kept_path
            );
            // Exercise the TUI's index-before-unlink entry point on the same recovery fixture.
            let recreated = save_session_in_dir(&test_session(repo.clone()), &reviews_dir).unwrap();
            if corrupt_index {
                fs::write(&index, b"{ invalid index").unwrap();
            } else {
                fs::remove_file(&index).unwrap();
            }
            assert_eq!(
                delete_inactive_session_in_dir(&recreated, &reviews_dir).unwrap(),
                DeleteOutcome::Deleted
            );
            assert!(!recreated.exists());
            assert_eq!(fs::read(&kept_path).unwrap(), kept_before);
            let manifest = manifest::load_manifest(&reviews_dir).unwrap();
            assert_eq!(manifest.len(), 1);
            assert_eq!(
                reviews_dir.join(&manifest.iter().next().unwrap().1.path),
                kept_path
            );
            if corrupt_index {
                assert_eq!(
                    fs::read(reviews_dir.join("index.json.corrupt")).unwrap(),
                    b"{ invalid index"
                );
            }
        }
    }
}

#[test]
fn should_prune_manifest_entry_when_deleting_a_session_whose_file_is_gone() {
    for if_empty in [false, true] {
        let temp = tempdir().unwrap();
        let reviews_dir = temp.path().join("reviews");
        let repo = temp.path().join("repo");
        fs::create_dir_all(&repo).unwrap();

        let session_path = save_session_in_dir(&test_session(repo.clone()), &reviews_dir).unwrap();
        fs::remove_file(&session_path).unwrap();
        assert!(!session_path.exists());
        assert_eq!(
            list_sessions_for_selector_in_dir(&reviews_dir, &repo)
                .unwrap()
                .len(),
            1
        );

        let removed = remove_review_session_in_dir(&session_path, &reviews_dir, if_empty).unwrap();

        assert!(matches!(removed, RemoveSessionOutcome::Removed(_)));
        assert!(
            list_sessions_for_selector_in_dir(&reviews_dir, &repo)
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            remove_review_session_in_dir(&session_path, &reviews_dir, if_empty).unwrap(),
            RemoveSessionOutcome::NotFound
        );

        let recreated = save_session_in_dir(&test_session(repo.clone()), &reviews_dir).unwrap();
        fs::remove_file(&recreated).unwrap();
        assert_eq!(
            list_sessions_for_selector_in_dir(&reviews_dir, &repo)
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            delete_inactive_session_in_dir(&recreated, &reviews_dir).unwrap(),
            DeleteOutcome::Missing
        );
        assert!(
            list_sessions_for_selector_in_dir(&reviews_dir, &repo)
                .unwrap()
                .is_empty()
        );
    }
}

#[test]
fn should_remove_manifestless_session_when_slug_cannot_be_derived() {
    let temp = tempdir().unwrap();
    let reviews_dir = temp.path().join("reviews");

    let session = test_session(PathBuf::from(std::path::MAIN_SEPARATOR.to_string()));
    let path = temp.path().join("external-session.json");
    fs::write(&path, serde_json::to_vec_pretty(&session).unwrap()).unwrap();

    let removed = remove_review_session_in_dir(&path, &reviews_dir, false).unwrap();

    assert!(matches!(
        removed,
        RemoveSessionOutcome::Removed(SessionCleanupEntry { slug, .. }) if slug == session.id
    ));
    assert!(!path.exists());
}

#[test]
fn should_fail_closed_when_cli_cleanup_cannot_read_the_active_registry() {
    let temp = tempdir().unwrap();
    let repo = temp.path().join("repo");
    fs::create_dir_all(&repo).unwrap();
    let reviews_dir = temp.path().join("reviews");
    let path = save_session_in_dir(&test_session(repo), &reviews_dir).unwrap();
    let before = fs::read(&path).unwrap();
    let index_before = fs::read(reviews_dir.join(MANIFEST_FILENAME)).unwrap();
    fs::write(active_sessions_path(&reviews_dir), b"{ invalid registry").unwrap();
    assert!(matches!(
        load_active_sessions_unlocked(&reviews_dir, ActiveRegistryAccess::Read),
        Err(TuicrError::CorruptedSession(_))
    ));

    assert!(matches!(
        remove_review_session_in_dir(&path, &reviews_dir, false),
        Err(TuicrError::CorruptedSession(_))
    ));
    for dry_run in [true, false] {
        assert!(matches!(
            prune_review_sessions_in_dir(&reviews_dir, None, PruneCriterion::Empty, dry_run),
            Err(TuicrError::CorruptedSession(_))
        ));
    }
    assert_eq!(fs::read(&path).unwrap(), before);
    assert_eq!(
        fs::read(reviews_dir.join(MANIFEST_FILENAME)).unwrap(),
        index_before
    );
    assert_eq!(
        fs::read(active_sessions_path(&reviews_dir)).unwrap(),
        b"{ invalid registry"
    );
}

// ---- Prune eligibility and preflight ----

#[test]
fn should_prune_only_sessions_without_comments_or_reviewed_state() {
    let temp = tempdir().unwrap();
    let repo = temp.path().join("repo");
    fs::create_dir_all(&repo).unwrap();
    let reviews_dir = temp.path().join("reviews");

    let empty = test_session(repo.clone());
    let empty_path = save_session_in_dir(&empty, &reviews_dir).unwrap();

    let _configured = ConfiguredReviewsDir::new(&reviews_dir);
    let mut protected_paths = Vec::new();
    for state in ["comment", "reviewed-file", "reviewed-hunk"] {
        let mut protected = test_session(repo.clone());
        protected.branch_name = Some(state.to_string());
        let file = protected
            .get_file_mut(&PathBuf::from("src/main.rs"))
            .unwrap();
        match state {
            "comment" => protected.review_comments.push(Comment::new(
                "keep me".to_string(),
                CommentType::from_id("note"),
                None,
            )),
            "reviewed-file" => file.mark_reviewed(),
            "reviewed-hunk" => {
                file.toggle_hunk_reviewed("hunk".to_string());
            }
            _ => unreachable!(),
        }
        assert!(protected.has_comments() || protected.has_reviewed_state());
        let path = save_session_in_dir(&protected, &reviews_dir).unwrap();
        assert!(
            !protected_paths.contains(&path),
            "each content state needs its own file"
        );
        let before = fs::read(&path).unwrap();
        assert!(!delete_session_if_empty(&path).unwrap());
        assert_eq!(
            remove_review_session_in_dir(&path, &reviews_dir, true).unwrap(),
            RemoveSessionOutcome::NotEmpty
        );
        assert_eq!(fs::read(&path).unwrap(), before);
        protected_paths.push(path);
    }

    let mut missing = test_session(repo.clone());
    missing.base_commit = "missing".to_string();
    let missing_path = save_session_in_dir(&missing, &reviews_dir).unwrap();
    fs::remove_file(&missing_path).unwrap();

    let preview =
        prune_review_sessions_in_dir(&reviews_dir, Some(&repo), PruneCriterion::Empty, true)
            .unwrap();
    assert_eq!(preview.len(), 2);
    assert!(empty_path.exists(), "dry-run must not delete files");

    let removed =
        prune_review_sessions_in_dir(&reviews_dir, Some(&repo), PruneCriterion::Empty, false)
            .unwrap();
    assert_eq!(
        removed
            .iter()
            .map(|entry| entry.path.as_path())
            .collect::<std::collections::HashSet<_>>(),
        std::collections::HashSet::from([empty_path.as_path(), missing_path.as_path()])
    );
    assert!(!empty_path.exists());
    assert!(protected_paths.iter().all(|path| path.exists()));

    let listed = list_sessions_for_selector_in_dir(&reviews_dir, &repo).unwrap();
    assert_eq!(listed.len(), protected_paths.len());
}

#[test]
fn should_match_a_payload_scan_for_empty_prune_after_external_edits() {
    let temp = tempdir().unwrap();
    let repo = temp.path().join("repo");
    fs::create_dir_all(&repo).unwrap();
    let reviews_dir = temp.path().join("reviews");

    let with_comment = |branch: &str| {
        let mut session = test_session(repo.clone());
        session.branch_name = Some(branch.into());
        session.review_comments.push(Comment::new(
            "keep me".into(),
            CommentType::from_id("note"),
            None,
        ));
        session
    };
    let mut cleared = with_comment("cleared-externally");
    let cleared_path = save_session_in_dir(&cleared, &reviews_dir).unwrap();
    cleared.review_comments.clear();

    let commented = with_comment("commented-externally");
    let mut initially_empty = commented.clone();
    initially_empty.review_comments.clear();
    let commented_path = save_session_in_dir(&initially_empty, &reviews_dir).unwrap();

    let protected = with_comment("existing-comment");
    let protected_path = save_session_in_dir(&protected, &reviews_dir).unwrap();
    let mut marked = test_session(repo.clone());
    marked.branch_name = Some("marked-hunk".into());
    marked
        .get_file_mut(&PathBuf::from("src/main.rs"))
        .unwrap()
        .toggle_hunk_reviewed("hunk".into());
    let marked_path = save_session_in_dir(&marked, &reviews_dir).unwrap();

    // An interrupted manifest write can leave either side of the empty
    // decision stale. Exercise an external edit in both directions.
    fs::write(&cleared_path, serde_json::to_vec(&cleared).unwrap()).unwrap();
    fs::write(&commented_path, serde_json::to_vec(&commented).unwrap()).unwrap();

    // Even a current stamp and cached zero count cannot authorize deletion.
    let mut indexed = manifest::load_manifest(&reviews_dir).unwrap();
    for entry in indexed.entries.values_mut().flatten() {
        if reviews_dir.join(&entry.path) == protected_path {
            entry.display.comment_count = 0;
        }
    }
    manifest::save_manifest(&reviews_dir, &indexed).unwrap();

    let prune = |dry_run| {
        prune_review_sessions_in_dir(&reviews_dir, None, PruneCriterion::Empty, dry_run)
            .unwrap()
            .into_iter()
            .map(|entry| entry.path)
            .collect::<Vec<_>>()
    };
    let expected = vec![cleared_path.clone()];
    assert_eq!(prune(true), expected);
    let mut old_manifest = indexed.clone();
    for entry in old_manifest.entries.values_mut().flatten() {
        entry.indexed = None;
    }
    manifest::save_manifest(&reviews_dir, &old_manifest).unwrap();
    assert_eq!(prune(true), expected);
    manifest::save_manifest(&reviews_dir, &indexed).unwrap();
    assert_eq!(prune(false), expected);
    assert!(!cleared_path.exists());
    for path in [commented_path, protected_path, marked_path] {
        assert!(path.is_file(), "prune removed {}", path.display());
    }
}

#[test]
fn should_skip_active_sessions_during_prune_and_dry_run() {
    for dry_run in [true, false] {
        let temp = tempdir().unwrap();
        let repo = temp.path().join("repo");
        fs::create_dir_all(&repo).unwrap();
        let reviews_dir = temp.path().join("reviews");

        let mut active_session = test_session(repo.clone());
        active_session.updated_at = Utc::now() - chrono::Duration::days(30);
        let active_path = save_session_in_dir(&active_session, &reviews_dir).unwrap();
        mark_session_active_in_dir(&active_session, &active_path, &reviews_dir).unwrap();
        let mut inactive_session = active_session.clone();
        inactive_session.base_commit = "inactive".to_string();
        let inactive_path = save_session_in_dir(&inactive_session, &reviews_dir).unwrap();
        assert!(
            active_session_paths_in_dir(&reviews_dir)
                .unwrap()
                .contains(&normalize_active_path(&active_path))
        );
        assert!(!active_session.has_comments() && !active_session.has_reviewed_state());
        fs::write(&active_path, b"{ invalid active session").unwrap();
        assert!(matches!(
            load_session(&active_path),
            Err(TuicrError::CorruptedSession(_))
        ));
        let session_before = fs::read(&active_path).unwrap();
        let manifest_before = fs::read(reviews_dir.join("index.json")).unwrap();
        let active_before = fs::read(reviews_dir.join("active_sessions.json")).unwrap();

        let results =
            prune_review_sessions_in_dir(&reviews_dir, Some(&repo), PruneCriterion::Empty, dry_run)
                .unwrap();

        assert_eq!(results.len(), 1);
        assert_eq!(results[0].path, inactive_path);
        assert!(!results[0].active);
        assert_eq!(fs::read(&active_path).unwrap(), session_before);
        assert_eq!(
            fs::read(reviews_dir.join("active_sessions.json")).unwrap(),
            active_before
        );
        if dry_run {
            assert!(inactive_path.exists());
            assert_eq!(
                fs::read(reviews_dir.join("index.json")).unwrap(),
                manifest_before
            );
        } else {
            assert!(!inactive_path.exists());
            let listed = list_sessions_for_selector_in_dir(&reviews_dir, &repo).unwrap();
            assert_eq!(listed.len(), 1);
            assert_eq!(reviews_dir.join(&listed[0].1.path), active_path);
            assert!(
                active_session_paths_in_dir(&reviews_dir)
                    .unwrap()
                    .contains(&normalize_active_path(&active_path))
            );
        }
    }
}

#[test]
fn should_validate_only_inactive_age_eligible_sessions_in_prune_scope() {
    for dry_run in [true, false] {
        let temp = tempdir().unwrap();
        let repo = temp.path().join("repo");
        let other_repo = temp.path().join("other");
        fs::create_dir_all(&repo).unwrap();
        fs::create_dir_all(&other_repo).unwrap();
        let reviews_dir = temp.path().join("reviews");

        let cutoff = Utc::now() - chrono::Duration::days(30);
        let mut eligible = test_session(repo.clone());
        eligible.updated_at = cutoff - chrono::Duration::days(1);
        let eligible_path = save_session_in_dir(&eligible, &reviews_dir).unwrap();
        let mut kept_paths = Vec::new();
        for (branch, root, updated_at, active) in [
            ("active", repo.clone(), eligible.updated_at, true),
            ("recent", repo.clone(), cutoff, false),
            ("other", other_repo, eligible.updated_at, false),
        ] {
            let mut session = test_session(root);
            session.branch_name = Some(branch.to_string());
            session.updated_at = updated_at;
            let session_path = save_session_in_dir(&session, &reviews_dir).unwrap();
            if active {
                mark_session_active_in_dir(&session, &session_path, &reviews_dir).unwrap();
            }
            fs::write(&session_path, b"{ invalid json").unwrap();
            assert!(matches!(
                load_session(&session_path),
                Err(TuicrError::CorruptedSession(_))
            ));
            kept_paths.push(session_path);
        }
        let listed = list_all_sessions_in_dir(&reviews_dir).unwrap();
        assert_eq!(listed.len(), 4);
        assert_eq!(active_session_paths_in_dir(&reviews_dir).unwrap().len(), 1);
        assert!(eligible.updated_at < cutoff);
        let index = reviews_dir.join("index.json");
        let manifest_before = fs::read(&index).unwrap();

        let removed = prune_review_sessions_in_dir(
            &reviews_dir,
            Some(&repo),
            PruneCriterion::UpdatedBefore(cutoff),
            dry_run,
        )
        .unwrap();

        assert_eq!(removed.len(), 1);
        assert_eq!(removed[0].path, eligible_path);
        assert_eq!(eligible_path.exists(), dry_run);
        for session_path in &kept_paths {
            assert_eq!(fs::read(session_path).unwrap(), b"{ invalid json");
        }
        if dry_run {
            assert_eq!(fs::read(&index).unwrap(), manifest_before);
        } else {
            let listed = list_all_sessions_in_dir(&reviews_dir).unwrap();
            assert_eq!(listed.len(), kept_paths.len());
            assert!(kept_paths.iter().all(|session_path| {
                listed
                    .iter()
                    .any(|(_, entry)| reviews_dir.join(&entry.path) == *session_path)
            }));
        }
    }
}

#[test]
fn should_prune_empty_reviews_when_index_is_missing_or_corrupt() {
    for corrupt in [false, true] {
        let temp = tempdir().unwrap();
        let repo = temp.path().join("repo");
        fs::create_dir_all(&repo).unwrap();
        let reviews_dir = temp.path().join("reviews");

        let empty = save_session_in_dir(&test_session(repo.clone()), &reviews_dir).unwrap();
        let mut commented = test_session(repo.clone());
        commented.base_commit = "commented".to_string();
        commented.review_comments.push(Comment::new(
            "keep me".to_string(),
            CommentType::from_id("note"),
            None,
        ));
        let kept = save_session_in_dir(&commented, &reviews_dir).unwrap();

        let index = reviews_dir.join("index.json");
        if corrupt {
            fs::write(&index, b"{ invalid json").unwrap();
        } else {
            fs::remove_file(&index).unwrap();
        }

        let preview =
            prune_review_sessions_in_dir(&reviews_dir, Some(&repo), PruneCriterion::Empty, true)
                .unwrap();
        assert_eq!(
            fs::read(&index).ok().as_deref(),
            corrupt.then_some(b"{ invalid json".as_slice())
        );
        assert!(!reviews_dir.join("index.json.corrupt").exists());
        assert!(empty.exists());
        assert_eq!(preview.len(), 1);
        assert_eq!(preview[0].path, empty);

        let removed =
            prune_review_sessions_in_dir(&reviews_dir, Some(&repo), PruneCriterion::Empty, false)
                .unwrap();
        assert_eq!(removed, preview);
        if corrupt {
            assert_eq!(
                fs::read(reviews_dir.join("index.json.corrupt")).unwrap(),
                b"{ invalid json"
            );
        }
        assert!(!empty.exists());
        assert!(kept.exists());
        let listed = list_sessions_for_selector_in_dir(&reviews_dir, &repo).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(reviews_dir.join(&listed[0].1.path), kept);
        assert_eq!(listed[0].1.display.comment_count, 1);
    }
}

#[test]
fn should_preflight_every_prune_candidate_before_preview_or_apply() {
    for directory in [false, true] {
        for dry_run in [true, false] {
            let cutoff = Utc::now() - chrono::Duration::days(30);
            for criterion in [PruneCriterion::Empty, PruneCriterion::UpdatedBefore(cutoff)] {
                let temp = tempdir().unwrap();
                let reviews_dir = temp.path().join("reviews");
                let paths: Vec<_> = (1..=3)
                    .map(|age| {
                        let repo = temp.path().join(age.to_string()).join("repo");
                        fs::create_dir_all(&repo).unwrap();
                        let mut session = test_session(repo);
                        session.updated_at = cutoff - chrono::Duration::days(age);
                        assert!(session.updated_at < cutoff);
                        assert!(!session.has_comments() && !session.has_reviewed_state());
                        save_session_in_dir(&session, &reviews_dir).unwrap()
                    })
                    .collect();

                // A single bucket fixes a healthy-before-invalid traversal for partial-apply regressions.
                let manifest = manifest::load_manifest(&reviews_dir).unwrap();
                assert_eq!(manifest.entries.len(), 1);
                assert_eq!(
                    manifest
                        .iter()
                        .map(|(_, entry)| reviews_dir.join(&entry.path))
                        .collect::<Vec<_>>(),
                    paths
                );
                assert!(
                    active_session_paths_in_dir(&reviews_dir)
                        .unwrap()
                        .is_empty()
                );
                if directory {
                    fs::remove_file(&paths[1]).unwrap();
                    fs::create_dir(&paths[1]).unwrap();
                    assert!(paths[1].is_dir());
                } else {
                    fs::write(&paths[1], b"{ invalid json").unwrap();
                    assert!(matches!(
                        load_session(&paths[1]),
                        Err(TuicrError::CorruptedSession(_))
                    ));
                }
                assert!(load_session(&paths[0]).is_ok() && load_session(&paths[2]).is_ok());
                let first_before = fs::read(&paths[0]).unwrap();
                let last_before = fs::read(&paths[2]).unwrap();
                let index = reviews_dir.join("index.json");
                let index_before = fs::read(&index).unwrap();

                let result =
                    prune_review_sessions_in_dir(&reviews_dir, None, criterion.clone(), dry_run);

                assert!(
                    matches!(
                        (directory, &result),
                        (true, Err(TuicrError::Io(_)))
                            | (false, Err(TuicrError::CorruptedSession(_)))
                    ),
                    "prune {criterion:?} (dry_run={dry_run}, directory={directory}) must preflight every candidate: {result:?}"
                );
                assert_eq!(
                    fs::read(&paths[0]).ok(),
                    Some(first_before),
                    "preflight failure must preserve earlier healthy candidates"
                );
                assert_eq!(fs::read(&paths[2]).unwrap(), last_before);
                if directory {
                    assert!(paths[1].is_dir());
                } else {
                    assert_eq!(fs::read(&paths[1]).unwrap(), b"{ invalid json");
                }
                assert_eq!(fs::read(&index).unwrap(), index_before);
            }
        }
    }
}

#[cfg(unix)]
#[test]
fn should_reject_fifo_deletion_without_blocking() {
    const CHILD_ENV: &str = "TUICR_TEST_FIFO_DELETION_CHILD";
    if let Some(root) = std::env::var_os(CHILD_ENV) {
        use std::os::unix::ffi::OsStrExt;
        use std::os::unix::fs::FileTypeExt;

        for caller in ["rm", "age-preview", "age-apply"] {
            let repo = PathBuf::from(&root).join(caller);
            fs::create_dir_all(&repo).unwrap();
            let reviews_dir = repo.join("reviews");

            let mut session = test_session(repo);
            let cutoff = Utc::now();
            session.updated_at = cutoff - chrono::Duration::days(1);
            let session_path = save_session_in_dir(&session, &reviews_dir).unwrap();
            fs::remove_file(&session_path).unwrap();
            let path = std::ffi::CString::new(session_path.as_os_str().as_bytes()).unwrap();
            assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
            assert!(fs::metadata(&session_path).unwrap().file_type().is_fifo());
            let index = reviews_dir.join("index.json");
            let index_before = fs::read(&index).unwrap();

            let result = if caller == "rm" {
                remove_review_session_in_dir(&session_path, &reviews_dir, false).map(|_| ())
            } else {
                prune_review_sessions_in_dir(
                    &reviews_dir,
                    None,
                    PruneCriterion::UpdatedBefore(cutoff),
                    caller == "age-preview",
                )
                .map(|_| ())
            };

            assert!(
                matches!(result, Err(TuicrError::Io(_))),
                "cleanup must reject a FIFO before opening it ({caller}): {result:?}"
            );
            assert!(fs::metadata(&session_path).unwrap().file_type().is_fifo());
            assert_eq!(fs::read(index).unwrap(), index_before);
        }
        return;
    }

    let temp = tempdir().unwrap();
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "persistence::storage::cleanup_tests::should_reject_fifo_deletion_without_blocking",
            "--nocapture",
        ])
        .env(CHILD_ENV, temp.path())
        .spawn()
        .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            assert!(status.success(), "FIFO deletion child failed: {status}");
            break;
        }
        if std::time::Instant::now() >= deadline {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("FIFO deletion must reject non-regular files without blocking on open");
        }
        // Watchdog polling bounds a broken implementation; it does not synchronize the fixture.
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

#[cfg(windows)]
#[test]
fn should_persist_successful_prune_removals_after_a_later_delete_fails() {
    use std::os::windows::fs::OpenOptionsExt;

    let temp = tempdir().unwrap();
    let repo = temp.path().join("repo");
    fs::create_dir_all(&repo).unwrap();
    let reviews_dir = temp.path().join("reviews");

    let cutoff = Utc::now();
    let paths: Vec<_> = (1..=3)
        .map(|age| {
            let mut session = test_session(repo.clone());
            session.branch_name = Some(format!("branch-{age}"));
            session.updated_at = cutoff - chrono::Duration::days(age);
            save_session_in_dir(&session, &reviews_dir).unwrap()
        })
        .collect();
    let mut manifest = manifest::load_manifest(&reviews_dir).unwrap();
    let originals: Vec<_> = manifest.iter().map(|(_, entry)| entry.clone()).collect();
    for bucket in manifest.entries.values_mut() {
        for entry in bucket {
            entry.updated_at = cutoff;
        }
    }
    let mut aliases = Vec::new();
    for (index, session_path) in paths.iter().enumerate() {
        let entry = originals
            .iter()
            .find(|entry| reviews_dir.join(&entry.path) == *session_path)
            .unwrap();
        let paths = [
            PathBuf::from("sessions/..").join(&entry.path),
            PathBuf::from("sessions/../sessions/..").join(&entry.path),
        ];
        for (duplicate, path) in paths.iter().enumerate() {
            let mut alias = entry.clone();
            alias.path = path.clone();
            alias.updated_at -= chrono::Duration::hours(duplicate as i64);
            assert!(alias.updated_at < cutoff);
            assert_eq!(
                fs::canonicalize(reviews_dir.join(path)).unwrap(),
                fs::canonicalize(session_path).unwrap()
            );
            manifest
                .entries
                .insert(format!("alias-{index}-{duplicate}"), vec![alias]);
        }
        aliases.push(paths);
    }
    manifest::save_manifest(&reviews_dir, &manifest).unwrap();
    assert_eq!(manifest.len(), 9);
    let preview = prune_review_sessions_in_dir(
        &reviews_dir,
        Some(&repo),
        PruneCriterion::UpdatedBefore(cutoff),
        true,
    )
    .unwrap();
    assert_eq!(
        preview
            .iter()
            .map(|entry| entry.path.clone())
            .collect::<std::collections::HashSet<_>>(),
        aliases
            .iter()
            .flatten()
            .map(|path| reviews_dir.join(path))
            .collect()
    );

    // FILE_SHARE_READ permits preflight reads but denies delete sharing.
    let guard = fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(paths[1].as_path())
        .unwrap();
    for session_path in &paths {
        assert!(load_session(session_path).is_ok());
    }
    let failed_before = fs::read(&paths[1]).unwrap();
    let last_before = fs::read(&paths[2]).unwrap();
    assert_eq!(
        list_sessions_for_selector_in_dir(&reviews_dir, &repo)
            .unwrap()
            .len(),
        9
    );

    let err = prune_review_sessions_in_dir(
        &reviews_dir,
        Some(&repo),
        PruneCriterion::UpdatedBefore(cutoff),
        false,
    )
    .unwrap_err();

    // Both aliases of the first file are gone; the cause is the denied unlink.
    let first_aliases: Vec<_> = aliases[0].iter().map(|p| reviews_dir.join(p)).collect();
    assert!(
        matches!(
            &err,
            TuicrError::PartialCleanup { cause, deleted }
                if matches!(**cause, TuicrError::Io(_)) && *deleted == first_aliases
        ),
        "{err:?}"
    );
    assert!(!paths[0].exists());
    assert_eq!(fs::read(&paths[1]).unwrap(), failed_before);
    assert_eq!(fs::read(&paths[2]).unwrap(), last_before);
    drop(guard);
    let remaining = manifest::load_manifest(&reviews_dir).unwrap();
    let remaining_paths: std::collections::HashSet<_> = remaining
        .iter()
        .map(|(_, entry)| reviews_dir.join(&entry.path))
        .collect();
    assert_eq!(
        remaining_paths,
        paths[1..]
            .iter()
            .cloned()
            .chain(
                aliases[1..]
                    .iter()
                    .flatten()
                    .map(|path| reviews_dir.join(path))
            )
            .collect()
    );
}

// ---- Deletion identity and aliases ----

#[test]
fn should_remove_only_the_selected_path_when_local_slugs_collide() {
    let temp = tempdir().unwrap();
    let reviews_dir = temp.path().join("reviews");
    let repo_a = temp.path().join("a").join("repo");
    let repo_b = temp.path().join("b").join("repo");
    fs::create_dir_all(&repo_a).unwrap();
    fs::create_dir_all(&repo_b).unwrap();

    let path_a = save_session_in_dir(&test_session(repo_a.clone()), &reviews_dir).unwrap();
    let path_b = save_session_in_dir(&test_session(repo_b.clone()), &reviews_dir).unwrap();
    let slug_a = list_sessions_for_selector_in_dir(&reviews_dir, &repo_a).unwrap()[0]
        .0
        .clone();
    let slug_b = list_sessions_for_selector_in_dir(&reviews_dir, &repo_b).unwrap()[0]
        .0
        .clone();
    assert_eq!(slug_a, slug_b, "precondition: the local slugs collide");

    let removed = remove_review_session_in_dir(&path_a, &reviews_dir, false).unwrap();

    assert!(matches!(removed, RemoveSessionOutcome::Removed(_)));
    assert!(!path_a.exists());
    assert!(path_b.exists());
    assert!(
        list_sessions_for_selector_in_dir(&reviews_dir, &repo_a)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        list_sessions_for_selector_in_dir(&reviews_dir, &repo_b)
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn should_remove_manifest_entry_for_non_normalized_direct_path() {
    let temp = tempdir().unwrap();
    let reviews_dir = temp.path().join("reviews");
    let repo = temp.path().join("repo");
    fs::create_dir_all(&repo).unwrap();

    let session_path = save_session_in_dir(&test_session(repo.clone()), &reviews_dir).unwrap();
    let sessions_dir = session_path.parent().unwrap();
    let aliased_path = sessions_dir
        .join("..")
        .join("sessions")
        .join(session_path.file_name().unwrap());
    assert!(
        aliased_path.exists(),
        "precondition: the aliased path resolves before deletion"
    );

    let removed = remove_review_session_in_dir(&aliased_path, &reviews_dir, false).unwrap();

    assert!(matches!(removed, RemoveSessionOutcome::Removed(entry) if entry.path == aliased_path));
    assert!(
        list_sessions_for_selector_in_dir(&reviews_dir, &repo)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn should_prune_the_manifest_by_path_when_the_slug_drifted() {
    let temp = tempdir().unwrap();
    let reviews_dir = temp.path().join("reviews");
    let checkout = checkout_with_origin("https://github.com/a/one.git");
    let session = test_session(checkout.path().to_path_buf());
    let path = save_session_in_dir(&session, &reviews_dir).unwrap();
    git2::Repository::open(checkout.path())
        .unwrap()
        .remote_set_url("origin", "https://github.com/b/two.git")
        .unwrap();

    let mut manifest = manifest::load_manifest(&reviews_dir).unwrap();
    let mut alias = manifest.iter().next().unwrap().1.clone();
    alias.path = PathBuf::from("sessions/..").join(&alias.path);
    assert!(reviews_dir.join(&alias.path).exists());
    manifest.entries.insert("alias".to_string(), vec![alias]);
    manifest::save_manifest(&reviews_dir, &manifest).unwrap();
    assert_eq!(manifest.len(), 2);

    assert_eq!(
        delete_inactive_session_in_dir(&path, &reviews_dir).unwrap(),
        DeleteOutcome::Deleted
    );
    assert!(!path.exists());

    assert!(manifest::load_manifest(&reviews_dir).unwrap().is_empty());
}

#[test]
fn should_prune_all_manifest_aliases_for_a_removed_file() {
    let temp = tempdir().unwrap();
    let repo = temp.path().join("repo");
    let other_repo = temp.path().join("other");
    fs::create_dir_all(&repo).unwrap();
    fs::create_dir_all(&other_repo).unwrap();
    let reviews_dir = temp.path().join("reviews");

    let removed_path = save_session_in_dir(&test_session(repo.clone()), &reviews_dir).unwrap();
    let kept_path = save_session_in_dir(&test_session(other_repo.clone()), &reviews_dir).unwrap();
    let mut manifest = manifest::load_manifest(&reviews_dir).unwrap();
    let mut alias = manifest
        .iter()
        .find(|(_, entry)| reviews_dir.join(&entry.path) == removed_path)
        .unwrap()
        .1
        .clone();
    alias.path = PathBuf::from("sessions").join("..").join(alias.path);
    alias.canonical_repo_path = Some(fs::canonicalize(&other_repo).unwrap());
    assert!(reviews_dir.join(&alias.path).exists());
    manifest
        .entries
        .insert("other@alias/worktree".to_string(), vec![alias]);
    manifest::save_manifest(&reviews_dir, &manifest).unwrap();
    assert_eq!(manifest.len(), 3);

    let removed =
        prune_review_sessions_in_dir(&reviews_dir, Some(&repo), PruneCriterion::Empty, false)
            .unwrap();

    assert_eq!(removed.len(), 1);
    assert_eq!(removed[0].path, removed_path);
    assert!(!removed_path.exists());
    assert!(kept_path.exists());
    let remaining = manifest::load_manifest(&reviews_dir).unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(
        reviews_dir.join(&remaining.iter().next().unwrap().1.path),
        kept_path.as_path()
    );
}

#[cfg(unix)]
#[test]
fn should_remove_all_known_parent_aliases_of_a_missing_review() {
    let temp = tempdir().unwrap();
    let repo = temp.path().join("repo");
    fs::create_dir_all(&repo).unwrap();
    let reviews_dir = temp.path().join("reviews");

    let session = test_session(repo.clone());
    let missing = save_session_in_dir(&session, &reviews_dir).unwrap();
    let mut unrelated = session.clone();
    unrelated.base_commit = "unrelated".to_string();
    let kept = save_session_in_dir(&unrelated, &reviews_dir).unwrap();
    let kept_before = fs::read(&kept).unwrap();
    let alias_dir = reviews_dir.join("aliased-sessions");
    std::os::unix::fs::symlink(missing.parent().unwrap(), &alias_dir).unwrap();
    let alias = alias_dir.join(missing.file_name().unwrap());
    let mut manifest = manifest::load_manifest(&reviews_dir).unwrap();
    let mut entry = manifest
        .iter()
        .find(|(_, entry)| reviews_dir.join(&entry.path) == missing)
        .unwrap()
        .1
        .clone();
    entry.path = alias.strip_prefix(&reviews_dir).unwrap().to_path_buf();
    manifest
        .entries
        .insert("parent-alias".to_string(), vec![entry]);
    manifest::save_manifest(&reviews_dir, &manifest).unwrap();
    assert_eq!(manifest.len(), 3);
    fs::remove_file(&missing).unwrap();
    assert!(!missing.exists() && !alias.exists());
    assert_eq!(
        fs::canonicalize(alias.parent().unwrap()).unwrap(),
        fs::canonicalize(missing.parent().unwrap()).unwrap()
    );

    let removed = remove_review_session_in_dir(&alias, &reviews_dir, false).unwrap();

    assert!(matches!(removed, RemoveSessionOutcome::Removed(entry) if entry.path == alias));
    let listed = list_sessions_for_selector_in_dir(&reviews_dir, &repo).unwrap();
    assert_eq!(
        listed.len(),
        1,
        "removing a missing review through a known parent alias must clean every matching index row"
    );
    assert_eq!(reviews_dir.join(&listed[0].1.path), kept);
    assert_eq!(fs::read(&kept).unwrap(), kept_before);
    assert!(fs::symlink_metadata(&alias_dir).unwrap().is_symlink());
}

#[cfg(unix)]
#[test]
fn should_apply_only_the_backing_review_checked_before_alias_retargeting() {
    let temp = tempdir().unwrap();
    let reviews_dir = temp.path().join("reviews");
    let repo = temp.path().join("repo");
    fs::create_dir_all(&repo).unwrap();
    let empty = test_session(repo.clone());
    let empty_path = save_session_in_dir(&empty, &reviews_dir).unwrap();
    let mut protected = empty.clone();
    protected.base_commit = "protected".to_string();
    protected.id = "protected".to_string();
    protected.review_comments.push(Comment::new(
        "keep this review".to_string(),
        CommentType::from_id("note"),
        None,
    ));
    let protected_path = save_session_in_dir(&protected, &reviews_dir).unwrap();
    assert_ne!(empty_path, protected_path);
    mark_session_active_in_dir(&protected, &protected_path, &reviews_dir).unwrap();
    assert!(is_session_active_for_other_pid_unlocked(&reviews_dir, &protected_path, None).unwrap());
    assert!(load_session(&protected_path).unwrap().has_comments());
    let protected_before = fs::read(&protected_path).unwrap();
    let active_before = fs::read(active_sessions_path(&reviews_dir)).unwrap();
    let alias = reviews_dir.join("sessions/selected-alias.json");
    std::os::unix::fs::symlink(&empty_path, &alias).unwrap();

    with_reviews_dir_lock(&reviews_dir, || {
        let mut manifest = manifest_for_update(&reviews_dir)?;
        let target = SessionDeletionTarget::resolve(&alias)?;
        assert!(!is_session_active_for_other_pid_unlocked(
            &reviews_dir,
            target.identity(),
            None
        )?);
        let checked = load_session_for_deletion(&target)?.unwrap();
        assert_eq!(checked.id, empty.id);
        assert!(!checked.has_comments() && !checked.has_reviewed_state());
        fs::remove_file(&alias)?;
        std::os::unix::fs::symlink(&protected_path, &alias)?;
        let (_, registered) =
            manifest_entry_for_deletion_target(&manifest, &reviews_dir, &target).unwrap();
        assert_eq!(
            reviews_dir.join(&registered.path),
            empty_path,
            "cleanup metadata must identify the checked backing review"
        );

        remove_sessions_unlocked(
            &reviews_dir,
            &mut manifest,
            std::slice::from_ref(&target),
            ManifestWriteOrder::AfterUnlink,
        )
    })
    .unwrap();

    assert_eq!(
        fs::read(&protected_path).ok(),
        Some(protected_before),
        "retargeting the logical alias must not delete the unchecked protected backing review"
    );
    assert!(
        !empty_path.exists(),
        "apply must delete the backing review validated during preflight"
    );
    assert_eq!(
        fs::read(active_sessions_path(&reviews_dir)).unwrap(),
        active_before
    );
    let manifest = manifest::load_manifest(&reviews_dir).unwrap();
    assert_eq!(manifest.len(), 1);
    assert_eq!(
        reviews_dir.join(&manifest.iter().next().unwrap().1.path),
        protected_path
    );
    assert_eq!(
        fs::canonicalize(&alias).unwrap(),
        fs::canonicalize(&protected_path).unwrap()
    );
}

#[cfg(unix)]
#[test]
fn should_delete_backing_review_through_tui_with_own_pid_registration() {
    let fixture = SymlinkReviewFixture::new();
    let kept_before = fs::read(&fixture.kept).unwrap();
    let session = load_session(&fixture.backing).unwrap();
    mark_session_active_in_dir(&session, &fixture.backing, &fixture.reviews_dir).unwrap();
    assert!(
        active_session_paths_in_dir(&fixture.reviews_dir)
            .unwrap()
            .contains(&normalize_active_path(&fixture.backing))
    );
    let alias = &fixture.links[1];

    assert_eq!(
        delete_inactive_session_except_own_pid_in_dir(alias, &fixture.reviews_dir).unwrap(),
        DeleteOutcome::Deleted
    );

    fixture.assert_backing_removed(&kept_before);
}

#[cfg(unix)]
#[test]
fn should_remove_backing_review_through_symlink_after_index_rebuild() {
    let fixture = SymlinkReviewFixture::new();
    let kept_before = fs::read(&fixture.kept).unwrap();
    let index = fixture.reviews_dir.join("index.json");
    fs::remove_file(&index).unwrap();
    assert!(!index.exists());
    let alias = &fixture.links[1];

    let outcome = remove_review_session_in_dir(alias, &fixture.reviews_dir, false).unwrap();

    assert!(
        matches!(outcome, RemoveSessionOutcome::Removed(entry) if entry.path == *alias),
        "cleanup must retain the selected logical path"
    );
    fixture.assert_backing_removed(&kept_before);
}

#[cfg(unix)]
#[test]
fn should_prune_backing_review_through_duplicate_symlinks() {
    let fixture = SymlinkReviewFixture::new();
    let kept_before = fs::read(&fixture.kept).unwrap();
    let backing_before = fs::read(&fixture.backing).unwrap();
    let index_before = fs::read(fixture.reviews_dir.join("index.json")).unwrap();
    let criterion = PruneCriterion::UpdatedBefore(Utc::now() - chrono::Duration::days(1));

    let preview = prune_review_sessions_in_dir(
        &fixture.reviews_dir,
        Some(&fixture.alias_repo),
        criterion.clone(),
        true,
    )
    .unwrap();
    let paths: std::collections::HashSet<_> =
        preview.iter().map(|entry| entry.path.clone()).collect();
    assert_eq!(paths, fixture.candidate_paths.iter().cloned().collect());
    assert_eq!(fs::read(&fixture.backing).unwrap(), backing_before);
    assert_eq!(
        fs::read(fixture.reviews_dir.join("index.json")).unwrap(),
        index_before
    );

    let removed = prune_review_sessions_in_dir(
        &fixture.reviews_dir,
        Some(&fixture.alias_repo),
        criterion,
        false,
    )
    .unwrap();
    assert_eq!(
        removed, preview,
        "apply must report the previewed candidates"
    );
    fixture.assert_backing_removed(&kept_before);
}

#[cfg(unix)]
#[test]
fn should_protect_active_backing_review_through_symlink() {
    let fixture = SymlinkReviewFixture::new();
    let session = load_session(&fixture.backing).unwrap();
    mark_session_active_in_dir(&session, &fixture.backing, &fixture.reviews_dir).unwrap();
    assert!(
        active_session_paths_in_dir(&fixture.reviews_dir)
            .unwrap()
            .contains(&normalize_active_path(&fixture.backing))
    );
    let before = fs::read(&fixture.backing).unwrap();
    let index_before = fs::read(fixture.reviews_dir.join("index.json")).unwrap();
    let active_before = fs::read(fixture.reviews_dir.join("active_sessions.json")).unwrap();
    let alias = &fixture.links[1];

    assert_eq!(
        remove_review_session_in_dir(alias, &fixture.reviews_dir, false).unwrap(),
        RemoveSessionOutcome::Active
    );

    assert_eq!(fs::read(&fixture.backing).unwrap(), before);
    assert_eq!(
        fs::read(fixture.reviews_dir.join("index.json")).unwrap(),
        index_before
    );
    assert_eq!(
        fs::read(fixture.reviews_dir.join("active_sessions.json")).unwrap(),
        active_before
    );
    assert!(fixture.links.iter().all(|path| path.is_symlink()));
}

#[cfg(unix)]
#[test]
fn should_protect_nonempty_backing_review_through_symlink() {
    let fixture = SymlinkReviewFixture::new();
    let mut session = load_session(&fixture.backing).unwrap();
    session
        .get_file_mut(&PathBuf::from("src/main.rs"))
        .unwrap()
        .mark_reviewed();
    assert!(session.has_reviewed_state() && !session.has_comments());
    // Leave the index unchanged so emptiness is checked from the backing file.
    fs::write(
        &fixture.backing,
        serde_json::to_vec_pretty(&session).unwrap(),
    )
    .unwrap();
    let before = fs::read(&fixture.backing).unwrap();
    let index_before = fs::read(fixture.reviews_dir.join("index.json")).unwrap();
    let alias = &fixture.links[1];

    assert_eq!(
        remove_review_session_in_dir(alias, &fixture.reviews_dir, true).unwrap(),
        RemoveSessionOutcome::NotEmpty
    );

    assert_eq!(fs::read(&fixture.backing).unwrap(), before);
    assert_eq!(
        fs::read(fixture.reviews_dir.join("index.json")).unwrap(),
        index_before
    );
    assert!(fixture.links.iter().all(|path| path.is_symlink()));
}

#[cfg(unix)]
#[test]
fn should_clean_registered_dangling_symlink_without_deleting_unrelated_review() {
    let fixture = SymlinkReviewFixture::new();
    let kept_before = fs::read(&fixture.kept).unwrap();
    fs::remove_file(&fixture.backing).unwrap();
    assert!(fixture.links.iter().all(|path| !path.exists()));
    let alias = &fixture.links[0];

    assert!(
        matches!(remove_review_session_in_dir(alias, &fixture.reviews_dir, false).unwrap(), RemoveSessionOutcome::Removed(entry) if entry.path == *alias)
    );
    let manifest = manifest::load_manifest(&fixture.reviews_dir).unwrap();
    assert!(
        manifest
            .iter()
            .all(|(_, entry)| fixture.reviews_dir.join(&entry.path) != *alias)
    );
    assert_eq!(fs::read(&fixture.kept).unwrap(), kept_before);
    assert!(fixture.links.iter().all(|path| path.is_symlink()));
}

#[cfg(unix)]
#[test]
fn should_reject_symlink_resolution_errors_without_deleting_any_review() {
    let fixture = SymlinkReviewFixture::new();
    fs::remove_file(&fixture.links[0]).unwrap();
    std::os::unix::fs::symlink(&fixture.links[1], &fixture.links[0]).unwrap();
    assert!(fs::canonicalize(&fixture.links[0]).is_err());
    let before = fs::read(&fixture.backing).unwrap();
    let kept_before = fs::read(&fixture.kept).unwrap();
    let index_before = fs::read(fixture.reviews_dir.join("index.json")).unwrap();
    let alias = &fixture.links[0];

    assert!(matches!(
        remove_review_session_in_dir(alias, &fixture.reviews_dir, false),
        Err(TuicrError::Io(_))
    ));
    assert_eq!(fs::read(&fixture.backing).unwrap(), before);
    assert_eq!(fs::read(&fixture.kept).unwrap(), kept_before);
    assert_eq!(
        fs::read(fixture.reviews_dir.join("index.json")).unwrap(),
        index_before
    );
    assert_eq!(fs::read_link(&fixture.links[0]).unwrap(), fixture.links[1]);
    assert_eq!(fs::read_link(&fixture.links[1]).unwrap(), fixture.links[0]);
}

#[cfg(unix)]
#[test]
fn should_remove_review_with_an_unrelated_symlink_loop_in_the_index() {
    let fixture = SymlinkReviewFixture::new();
    fs::remove_file(&fixture.links[0]).unwrap();
    std::os::unix::fs::symlink(&fixture.links[1], &fixture.links[0]).unwrap();
    assert!(fs::canonicalize(&fixture.links[0]).is_err());
    let kept_before = fs::read(&fixture.kept).unwrap();

    let result = remove_review_session_in_dir(&fixture.backing, &fixture.reviews_dir, false);

    assert!(
        matches!(result, Ok(RemoveSessionOutcome::Removed(_))),
        "an unrelated unresolvable index entry must not block deletion: {result:?}"
    );
    assert!(!fixture.backing.exists());
    assert_eq!(fs::read(&fixture.kept).unwrap(), kept_before);
    assert_eq!(fs::read_link(&fixture.links[0]).unwrap(), fixture.links[1]);
    assert_eq!(fs::read_link(&fixture.links[1]).unwrap(), fixture.links[0]);
}

#[test]
fn failed_index_write_reports_the_deleted_session() {
    let temp = tempfile::tempdir().unwrap();
    let reviews_dir = temp.path().join("reviews");
    let session = ReviewSession::new(
        temp.path().join("repo"),
        "deadbeef".to_string(),
        Some("main".to_string()),
        SessionDiffSource::WorkingTree,
    );
    let path = save_session_in_dir(&session, &reviews_dir).unwrap();

    // A directory in place of the temporary index file makes the save fail.
    fs::create_dir(reviews_dir.join("index.json.tmp")).unwrap();
    let err = remove_review_session_in_dir(&path, &reviews_dir, false).unwrap_err();
    assert!(
        matches!(&err, TuicrError::PartialCleanup { deleted, .. } if *deleted == [path.clone()]),
        "{err:?}"
    );
    assert!(!path.exists());
}
