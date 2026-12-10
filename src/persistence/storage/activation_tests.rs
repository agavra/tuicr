use super::*;
use crate::model::{Comment, CommentType};

fn fixture() -> (tempfile::TempDir, PathBuf, ReviewSession) {
    let temp = tempfile::tempdir().unwrap();
    let repo = temp.path().join("repo");
    fs::create_dir(&repo).unwrap();
    let reviews = temp.path().join("reviews");
    let fresh = ReviewSession::new(
        repo,
        "abc1234".into(),
        Some("main".into()),
        SessionDiffSource::WorkingTree,
    );
    (temp, reviews, fresh)
}

fn commented(fresh: &ReviewSession) -> ReviewSession {
    let mut session = fresh.clone();
    session.review_comments.push(Comment::new(
        "do not resurrect".into(),
        CommentType::from_id("note"),
        None,
    ));
    session
}

#[test]
fn activation_wins_cleanup_uses_the_authoritative_contents() {
    let (_temp, reviews, fresh) = fixture();
    let stale = commented(&fresh);
    let path = save_session_in_dir(&stale, &reviews).unwrap();
    // An external edit landed during diff preparation.
    save_session_in_dir(&fresh, &reviews).unwrap();
    let active =
        activate_session_in_dir(&fresh, None, None, ActivationMode::Open, &reviews, |_| {
            panic!("existing sessions must be read, not seeded from a prepared copy")
        })
        .unwrap();
    assert_eq!(active.path, path);
    assert!(!active.created && !active.session.has_comments());
    assert_eq!(
        delete_inactive_session_in_dir(&path, &reviews).unwrap(),
        DeleteOutcome::Active
    );
    assert!(!load_session(&path).unwrap().has_comments());
}

#[test]
fn deletion_wins_context_open_creates_fresh_but_exact_resume_fails() {
    for selected in [false, true] {
        let (_temp, reviews, fresh) = fixture();
        let stale = commented(&fresh);
        let path = save_session_in_dir(&stale, &reviews).unwrap();
        assert!(load_session(&path).unwrap().has_comments());
        assert_eq!(
            delete_inactive_session_in_dir(&path, &reviews).unwrap(),
            DeleteOutcome::Deleted
        );
        assert!(!path.exists());
        let active = activate_session_in_dir(
            &fresh,
            selected.then_some(path.as_path()),
            None,
            ActivationMode::Open,
            &reviews,
            |_| {
                // The fresh-create callback is inside the same storage lock
                // that cleanup and registration use.
                assert!(reviews.join(STORAGE_LOCK_FILENAME).exists());
                fresh.clone()
            },
        );
        if selected {
            assert!(
                active.is_err(),
                "an explicit resume must not recreate a deleted review"
            );
            assert!(!path.exists());
        } else {
            let active = active.unwrap();
            assert!(active.created && !active.session.has_comments());
            assert_eq!(
                delete_inactive_session_in_dir(&active.path, &reviews).unwrap(),
                DeleteOutcome::Active
            );
            assert!(!load_session(&active.path).unwrap().has_comments());
        }
    }
}

#[test]
fn exact_resume_rejects_a_replaced_identity_without_registering_it() {
    for same_context in [false, true] {
        let (_temp, reviews, selected) = fixture();
        let path = save_session_in_dir(&selected, &reviews).unwrap();
        let mut replacement = selected.clone();
        if same_context {
            replacement.id = "recreated-id".into();
        } else {
            replacement.diff_source = SessionDiffSource::Staged;
        }
        fs::write(&path, serde_json::to_vec(&replacement).unwrap()).unwrap();

        assert!(matches!(
            activate_session_in_dir(
                &selected,
                Some(&path),
                None,
                ActivationMode::Open,
                &reviews,
                |_| unreachable!()
            ),
            Err(TuicrError::SessionTargetChanged(_))
        ));
        assert!(!active_sessions_path(&reviews).exists());
        assert_eq!(load_session(&path).unwrap().id, replacement.id);
    }
}

#[test]
fn failed_activation_preserves_the_outgoing_registration() {
    for failure in ["read", "registry-read", "index-read"] {
        let (_temp, reviews, outgoing) = fixture();
        let active = activate_session_in_dir(
            &outgoing,
            None,
            None,
            ActivationMode::Open,
            &reviews,
            |_| outgoing.clone(),
        )
        .unwrap();
        let registry = active_sessions_path(&reviews);
        let before = fs::read(&registry).unwrap();
        let mut incoming = outgoing.clone();
        incoming.base_commit = "incoming".into();
        let incoming_path = session_path_in_dir(&incoming, &reviews).unwrap();
        match failure {
            "read" => {
                fs::create_dir(&incoming_path).unwrap();
            }
            "registry-read" => {
                // The registry cannot be read as JSON on Unix or Windows.
                fs::remove_file(&registry).unwrap();
                fs::create_dir(&registry).unwrap();
                fs::write(registry.join("keep"), b"keep").unwrap();
            }
            "index-read" => {
                fs::remove_file(reviews.join(MANIFEST_FILENAME)).unwrap();
                fs::create_dir(reviews.join(MANIFEST_FILENAME)).unwrap();
            }
            _ => unreachable!(),
        }
        assert!(
            activate_session_in_dir(
                &incoming,
                None,
                None,
                ActivationMode::Open,
                &reviews,
                |_| incoming.clone()
            )
            .is_err(),
            "{failure}"
        );
        assert_eq!(load_session(&active.path).unwrap().id, outgoing.id);
        if failure == "registry-read" {
            assert_eq!(fs::read(registry.join("keep")).unwrap(), b"keep");
            fs::remove_file(registry.join("keep")).unwrap();
            fs::remove_dir(&registry).unwrap();
            fs::write(&registry, &before).unwrap();
        }
        assert_eq!(fs::read(&registry).unwrap(), before, "{failure}");
        assert!(
            active_session_paths_in_dir(&reviews)
                .unwrap()
                .contains(&normalize_active_path(&active.path))
        );
    }
}

#[cfg(target_os = "linux")]
#[test]
fn registry_write_failure_does_not_replace_the_outgoing_owner() {
    let (temp, _, outgoing) = fixture();
    // Linux permits the registry and lock paths here, but not the longer
    // atomic-write temporary name. Unlike a read-only directory, this lets
    // activation acquire its lock and read every input before registration.
    let mut reviews = temp.path().to_path_buf();
    while reviews.as_os_str().as_encoded_bytes().len() < 4064 {
        let remaining = 4065 - reviews.as_os_str().as_encoded_bytes().len() - 1;
        reviews.push("d".repeat(remaining.min(200)));
    }
    fs::create_dir_all(reviews.join(SESSIONS_DIRNAME)).unwrap();
    let outgoing_path = reviews.join("out.json");
    fs::write(&outgoing_path, serde_json::to_vec(&outgoing).unwrap()).unwrap();
    let mut incoming = outgoing.clone();
    incoming.base_commit = "incoming".into();
    let incoming_path = reviews.join("in.json");
    fs::write(&incoming_path, serde_json::to_vec(&incoming).unwrap()).unwrap();
    let entry = ActiveSessionEntry {
        pid: std::process::id(),
        slug: session_marker_slug(&outgoing).unwrap(),
        path: outgoing_path.clone(),
        last_seen_at: Utc::now(),
    };
    let registry_path = active_sessions_path(&reviews);
    fs::write(
        &registry_path,
        serde_json::to_vec(&ActiveSessionsFile {
            sessions: vec![entry],
            ..ActiveSessionsFile::default()
        })
        .unwrap(),
    )
    .unwrap();
    let registry = fs::read(&registry_path).unwrap();
    assert!(load_active_sessions_unlocked(&reviews).unwrap().sessions[0].is_fresh());
    assert!(!reviews.join(STORAGE_LOCK_FILENAME).exists());

    let error = activate_session_in_dir(
        &incoming,
        Some(&incoming_path),
        None,
        ActivationMode::Open,
        &reviews,
        |_| unreachable!(),
    )
    .err()
    .expect("registry temporary path must exceed Linux PATH_MAX");
    assert!(
        matches!(error, TuicrError::Io(ref e) if e.raw_os_error() == Some(36)),
        "final registry write must fail with ENAMETOOLONG, not a setup or lock failure: {error}"
    );
    assert_eq!(fs::read(&registry_path).unwrap(), registry);
    assert_eq!(
        load_session(&outgoing_path).unwrap().base_commit,
        outgoing.base_commit
    );
    assert!(!reviews.join(STORAGE_LOCK_FILENAME).exists());
}

#[test]
fn stale_manifest_local_path_falls_back_to_derived_path_for_create_and_read() {
    for derived_exists in [false, true] {
        let (_temp, reviews, fresh) = fixture();
        let target = target_for_session(&fresh, &reviews).unwrap();
        let derived_path = reviews.join(&target.relative);
        let stale_rel = PathBuf::from(SESSIONS_DIRNAME).join("missing-stale-file.json");
        let stale_path = reviews.join(&stale_rel);
        assert!(!stale_path.exists());

        fs::create_dir_all(reviews.join(SESSIONS_DIRNAME)).unwrap();
        if derived_exists {
            let existing = commented(&fresh);
            save_session_in_dir(&existing, &reviews).unwrap();
            assert!(derived_path.exists());
        }

        let mut manifest = manifest_for_update(&reviews).unwrap();
        let mut stale_target = target.clone();
        stale_target.relative = stale_rel;
        remove_path_entries(&mut manifest, &target.relative);
        insert_session_entry(&mut manifest, &fresh, &stale_target);
        manifest::save_manifest(&reviews, &manifest).unwrap();

        let active =
            activate_session_in_dir(&fresh, None, None, ActivationMode::Open, &reviews, |_| {
                assert!(
                    !derived_exists,
                    "must read existing derived file instead of overwriting it"
                );
                fresh.clone()
            })
            .unwrap();

        assert_eq!(active.path, derived_path);
        assert_eq!(active.created, !derived_exists);
        assert_eq!(active.session.has_comments(), derived_exists);
        assert!(derived_path.exists());
        let repaired = manifest_for_update(&reviews).unwrap();
        let canonical = fs::canonicalize(&fresh.repo_path).unwrap();
        assert_eq!(
            reviews.join(
                &repaired
                    .get_local(&target.manifest_slug, &canonical)
                    .expect("repaired local manifest entry")
                    .path
            ),
            derived_path
        );
        assert!(
            active_session_paths_in_dir(&reviews)
                .unwrap()
                .contains(&normalize_active_path(&derived_path))
        );
    }
}

#[test]
fn context_activation_refreshes_local_branch_base_and_range_metadata() {
    let (_temp, reviews, mut base) = fixture();
    base.diff_source = SessionDiffSource::Pristine;
    save_session_in_dir(&base, &reviews).unwrap();

    // Branch HEAD moved on the same branch-scoped slug: context open refreshes base_commit.
    let mut moved = base.clone();
    moved.base_commit = "def5678".into();
    let active = activate_session_in_dir(
        &moved,
        None,
        None,
        ActivationMode::Open,
        &reviews,
        |_| unreachable!(),
    )
    .unwrap();
    assert!(!active.created);
    assert_eq!(active.session.base_commit, "def5678");

    // Legacy range session missing commit_range: context open backfills it.
    let mut range_identity = base.clone();
    range_identity.diff_source = SessionDiffSource::CommitRange;
    range_identity.base_commit = "c2".into();
    range_identity.commit_range = Some(vec!["c1".into(), "c2".into()]);
    let range_path = save_session_in_dir(&range_identity, &reviews).unwrap();
    let mut legacy_range = load_session(&range_path).unwrap();
    legacy_range.commit_range = None;
    fs::write(&range_path, serde_json::to_vec(&legacy_range).unwrap()).unwrap();

    let active_range = activate_session_in_dir(
        &range_identity,
        None,
        None,
        ActivationMode::Open,
        &reviews,
        |_| unreachable!(),
    )
    .unwrap();
    assert!(!active_range.created);
    assert_eq!(
        active_range.session.commit_range,
        Some(vec!["c1".into(), "c2".into()])
    );
}

#[test]
fn cached_local_save_rejects_a_replaced_session_identity() {
    let (_temp, reviews, original) = fixture();
    let path = save_session_in_dir(&original, &reviews).unwrap();
    let mut replacement = original.clone();
    replacement.diff_source = SessionDiffSource::Staged;
    replacement.review_comments.push(Comment::new(
        "replacement-owner".into(),
        CommentType::from_id("note"),
        None,
    ));
    fs::write(&path, serde_json::to_vec(&replacement).unwrap()).unwrap();

    let result = save_session_by_identity_in_dir::<()>(&original, &reviews, Some(&path), |_| {
        unreachable!("must reject mismatched identity before running merge callback")
    });
    assert!(matches!(result, Err(TuicrError::SessionTargetChanged(_))));
    let on_disk = load_session(&path).unwrap();
    assert_eq!(on_disk.diff_source, SessionDiffSource::Staged);
    assert_eq!(on_disk.review_comments[0].content, "replacement-owner");
}

#[test]
fn concurrent_cleanup_cannot_delete_between_creation_and_registration() {
    let (_temp, reviews, fresh) = fixture();
    fs::create_dir_all(reviews.join(SESSIONS_DIRNAME)).unwrap();
    let derived_path = session_path_in_dir(&fresh, &reviews).unwrap();
    let (entered_tx, entered_rx) = std::sync::mpsc::channel();
    let (deleter_ready_tx, deleter_ready_rx) = std::sync::mpsc::channel();

    std::thread::scope(|scope| {
        let reviews_ref = &reviews;
        let path_ref = &derived_path;
        let deleter = scope.spawn(move || {
            if entered_rx.recv().is_err() {
                return None;
            }
            // Probe that the storage lock is actively held before entering the
            // blocking delete call so cleanup must wait for activation to finish.
            assert!(
                fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(reviews_ref.join(STORAGE_LOCK_FILENAME))
                    .is_err(),
                "activation must hold the storage lock during creation"
            );
            let _ = deleter_ready_tx.send(());
            Some(delete_inactive_session_in_dir(path_ref, reviews_ref).unwrap())
        });

        let active =
            activate_session_in_dir(&fresh, None, None, ActivationMode::Open, &reviews, |_| {
                let _ = entered_tx.send(());
                let _ = deleter_ready_rx.recv();
                fresh.clone()
            });
        drop(entered_tx);
        let active = active.unwrap();

        let outcome = deleter.join().unwrap().expect("deleter ran");
        assert_eq!(outcome, DeleteOutcome::Active);
        assert!(active.path.exists());
    });
}
