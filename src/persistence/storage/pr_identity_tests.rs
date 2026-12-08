//! Host-aware identity of NEW PR sessions (T-cases of the p_pr_identity_store
//! design). Legacy fixtures are written as raw JSON at the real legacy hash.

use super::*;
use crate::forge::traits::{ForgeRepository, PrSessionKey};
use crate::model::{Comment, CommentType};
use crate::persistence::manifest::Manifest;

struct Dir {
    path: PathBuf,
}

impl Drop for Dir {
    fn drop(&mut self) {
        set_test_reviews_dir(None);
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn reviews() -> Dir {
    let path = std::env::temp_dir().join(format!("tuicr-identity-test-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&path).unwrap();
    set_test_reviews_dir(Some(path.clone()));
    Dir { path }
}

fn key_on(host: &str, head: &str) -> PrSessionKey {
    PrSessionKey::new(ForgeRepository::github(host, "o", "r"), 42, head)
}

fn session_with(key: &PrSessionKey, note: &str) -> ReviewSession {
    let mut s = ReviewSession::new(
        PathBuf::from(format!(
            "forge:{}/{}/{}",
            key.repository.host, key.repository.owner, key.repository.name
        )),
        key.head_sha.clone(),
        Some("reviews".to_string()),
        SessionDiffSource::PullRequest,
    );
    s.pr_session_key = Some(key.clone());
    s.review_comments.push(Comment::new(
        note.to_string(),
        CommentType::from_id("note"),
        None,
    ));
    s
}

fn dir_of(g: &Dir) -> PathBuf {
    g.path.clone()
}

fn legacy_file(g: &Dir, key: &PrSessionKey) -> PathBuf {
    g.path.join(legacy_pr_target(key).relative)
}

fn new_file(g: &Dir, key: &PrSessionKey) -> PathBuf {
    g.path.join(new_pr_target(key).relative)
}

/// What an old binary leaves behind: a session at the hostless hash plus a
/// hostless manifest entry.
fn write_legacy(g: &Dir, key: &PrSessionKey, note: &str) -> PathBuf {
    let target = legacy_pr_target(key);
    let path = g.path.join(&target.relative);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let session = session_with(key, note);
    fs::write(&path, serde_json::to_string_pretty(&session).unwrap()).unwrap();
    let entry = manifest::entry_from_session(&session, target.relative, target.anchor);
    let mut m = manifest::load_manifest(&g.path).unwrap_or_default();
    m.upsert(target.manifest_slug, entry);
    manifest::save_manifest(&g.path, &m).unwrap();
    path
}

fn manifest_of(g: &Dir) -> Manifest {
    manifest::load_manifest(&g.path).unwrap()
}

fn hosts_in(m: &Manifest, bucket: &str) -> Vec<Option<String>> {
    m.entries
        .get(bucket)
        .map(|b| {
            b.iter()
                .map(|e| match &e.kind {
                    ManifestKind::Pr { host, .. } => host.clone(),
                    ManifestKind::Local => panic!("local entry"),
                })
                .collect()
        })
        .unwrap_or_default()
}

fn file_count(g: &Dir) -> usize {
    fs::read_dir(g.path.join(SESSIONS_DIRNAME))
        .map(|d| d.count())
        .unwrap_or(0)
}

#[cfg(unix)]
fn legacy_deletion_alias(g: &Dir) -> (PathBuf, PathBuf, PathBuf, PrSessionKey) {
    let key = key_on("ghe-a.example", HEAD);
    let alias = write_legacy(g, &key, "checked review");
    let backing = g.path.join("sessions/checked-backing.json");
    fs::rename(&alias, &backing).unwrap();
    std::os::unix::fs::symlink(&backing, &alias).unwrap();
    let other = save_session(&session_with(
        &key_on("ghe-b.example", HEAD),
        "other repository",
    ))
    .unwrap();
    (alias, backing, other, key)
}

#[cfg(unix)]
#[test]
fn should_keep_legacy_prune_scope_bound_to_its_verified_backing() {
    let g = reviews();
    let (alias, backing, other, _) = legacy_deletion_alias(&g);
    let other_before = fs::read(&other).unwrap();
    let mut manifest = manifest_of(&g);
    let selector_path = Path::new("forge:ghe-a.example/o/r");
    let selector = PruneRepoSelector::resolve(selector_path).unwrap();
    let mut deletion_targets = HashMap::new();
    let scoped = selector
        .scope(&g.path, &manifest, selector_path, &mut deletion_targets)
        .unwrap();
    assert_eq!(scoped.len(), 1);
    assert_eq!(g.path.join(&scoped[0].1.path), alias);
    fs::remove_file(&alias).unwrap();
    std::os::unix::fs::symlink(&other, &alias).unwrap();

    let target = SessionDeletionTarget::resolve_cached(&alias, &mut deletion_targets).unwrap();
    assert!(load_session_for_deletion(&target).unwrap().is_some());
    remove_sessions_unlocked(
        &g.path,
        &mut manifest,
        std::slice::from_ref(&target),
        ManifestWriteOrder::AfterUnlink,
    )
    .unwrap();

    assert_eq!(
        fs::read(&other).ok(),
        Some(other_before),
        "legacy scope verification must not redirect deletion to another host"
    );
    assert!(!backing.exists());
}

#[cfg(unix)]
#[test]
fn should_derive_cleanup_slug_from_the_checked_legacy_session() {
    let g = reviews();
    let (alias, _, other, key) = legacy_deletion_alias(&g);
    let target = SessionDeletionTarget::resolve(&alias).unwrap();
    let checked = load_session_for_deletion(&target).unwrap().unwrap();
    let manifest = manifest_of(&g);
    let (slug, entry) = manifest
        .iter()
        .find(|(_, entry)| g.path.join(&entry.path) == alias)
        .unwrap();
    fs::remove_file(&alias).unwrap();
    std::os::unix::fs::symlink(&other, &alias).unwrap();

    let emitted = session_slug_from_loaded(slug.clone(), &entry.kind, Some(&checked));

    assert_eq!(
        emitted,
        Slug::from(&key).to_string(),
        "cleanup slug must identify the already checked legacy session"
    );
    assert_eq!(checked.pr_session_key.as_ref(), Some(&key));
}

#[test]
fn should_reject_ambiguous_prune_before_preview_or_deletion() {
    let g = reviews();
    let paths: Vec<_> = ["github.com", GHE]
        .into_iter()
        .map(|host| save_session(&session_with(&key_on(host, HEAD), "draft")).unwrap())
        .collect();
    let before: Vec<_> = paths.iter().map(|path| fs::read(path).unwrap()).collect();
    let index = fs::read(g.path.join("index.json")).unwrap();
    assert_eq!(manifest_of(&g).iter().count(), 2);

    let past = Utc::now() - chrono::Duration::days(1);
    let future = Utc::now() + chrono::Duration::days(1);
    assert!(
        manifest_of(&g)
            .iter()
            .all(|(_, entry)| entry.updated_at > past && entry.updated_at < future)
    );
    assert!(
        paths
            .iter()
            .all(|path| load_session(path).unwrap().has_comments())
    );
    for active in [false, true] {
        if active {
            mark_session_active_in_dir(&load_session(&paths[1]).unwrap(), &paths[1], &g.path)
                .unwrap();
            assert!(
                active_session_paths_in_dir(&g.path)
                    .unwrap()
                    .contains(&normalize_active_path(&paths[1]))
            );
        }
        for criterion in [
            PruneCriterion::Empty,
            PruneCriterion::UpdatedBefore(past),
            PruneCriterion::UpdatedBefore(future),
        ] {
            for dry_run in [true, false] {
                let result = prune_review_sessions_in_dir(
                    &g.path,
                    Some(Path::new("o/r")),
                    criterion.clone(),
                    dry_run,
                );
                assert!(
                    matches!(&result, Err(TuicrError::InvalidInput(message))
                        if message == "Repository selector 'o/r' is ambiguous. It matches: gh forge:ghe.internal/o/r, gh forge:github.com/o/r. Use a more specific selector to disambiguate."),
                    "ambiguous repository selector must fail before any deletion: {result:?}"
                );
                assert_eq!(fs::read(g.path.join("index.json")).unwrap(), index);
                for (path, bytes) in paths.iter().zip(&before) {
                    assert_eq!(fs::read(path).unwrap(), *bytes);
                }
            }
        }
    }
    clear_active_session_for_pid_in_dir(&g.path).unwrap();
    let removed =
        prune_review_sessions_in_dir(&g.path, None, PruneCriterion::UpdatedBefore(future), false)
            .unwrap();
    assert_eq!(removed.len(), 2, "--all explicitly spans repositories");
    assert!(paths.iter().all(|path| !path.exists()));
}

fn empty_pr(key: &PrSessionKey) -> ReviewSession {
    let mut session = session_with(key, "");
    session.review_comments.clear();
    session
}

fn checkout(origin: Option<&str>) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let repo = git2::Repository::init(dir.path()).unwrap();
    if let Some(url) = origin {
        repo.remote("origin", url).unwrap();
    }
    dir
}

fn local_review(path: &Path) -> ReviewSession {
    ReviewSession::new(
        path.to_path_buf(),
        HEAD.to_string(),
        Some("main".to_string()),
        SessionDiffSource::WorkingTree,
    )
}

fn cleanup_paths(entries: Vec<SessionCleanupEntry>) -> HashSet<PathBuf> {
    entries.into_iter().map(|entry| entry.path).collect()
}

#[test]
fn should_prune_many_pr_reviews_as_one_normalized_repository_identity() {
    let g = reviews();
    let legacy_key = key_on("GHE.INTERNAL.", "old-head");
    let legacy = write_legacy(&g, &legacy_key, "legacy draft");
    let mut paths = HashSet::from([legacy]);
    for (number, host) in [(42, GHE), (43, "GHE.INTERNAL."), (44, GHE)] {
        let mut key = key_on(host, HEAD);
        key.number = number;
        paths.insert(save_session(&empty_pr(&key)).unwrap());
    }
    assert_eq!(manifest_of(&g).len(), 4);
    let cutoff = Utc::now() + chrono::Duration::days(1);
    for dry_run in [true, false] {
        let result = prune_review_sessions_in_dir(
            &g.path,
            Some(Path::new("O/R")),
            PruneCriterion::UpdatedBefore(cutoff),
            dry_run,
        )
        .unwrap();
        assert_eq!(cleanup_paths(result), paths);
        assert!(paths.iter().all(|path| path.exists() == dry_run));
    }
    assert!(manifest_of(&g).is_empty());
}

#[test]
fn should_distinguish_forge_owner_and_name_when_resolving_prune_ambiguity() {
    use crate::forge::traits::ForgeKind;
    let base = ForgeRepository::github(GHE, "o", "r");
    for (other, selector) in [
        (
            ForgeRepository {
                kind: ForgeKind::GitLab,
                ..base.clone()
            },
            "forge:ghe.internal/o/r",
        ),
        (ForgeRepository::github(GHE, "O", "r"), "o/r"),
        (ForgeRepository::github(GHE, "o", "R"), "o/r"),
        (ForgeRepository::github(GHE, "another", "r"), "r"),
    ] {
        let g = reviews();
        let paths: Vec<_> = [base.clone(), other.clone()]
            .into_iter()
            .map(|repository| {
                save_session(&empty_pr(&PrSessionKey::new(repository, 42, HEAD))).unwrap()
            })
            .collect();
        assert_ne!(paths[0], paths[1]);
        for dry_run in [true, false] {
            let result = prune_review_sessions_in_dir(
                &g.path,
                Some(Path::new(selector)),
                PruneCriterion::Empty,
                dry_run,
            );
            let Err(TuicrError::InvalidInput(message)) = result else {
                panic!("distinct repository identities must be ambiguous: {result:?}");
            };
            for repo in [&base, &other] {
                assert!(
                    message.contains(&format!(
                        "{} forge:{}/{}/{}",
                        forge_code(repo.kind),
                        GHE,
                        repo.owner,
                        repo.name
                    )),
                    "{message}"
                );
            }
            assert!(paths.iter().all(|path| path.exists()));
            assert_eq!(manifest_of(&g).len(), 2);
        }
    }
}

#[test]
fn should_scope_checkout_prune_physically_and_prs_by_identified_origin() {
    let g = reviews();
    let a = checkout(Some("https://github.com/o/r"));
    let b = checkout(Some("https://github.com/o/r"));
    let a_path = save_session(&local_review(a.path())).unwrap();
    let b_path = save_session(&local_review(b.path())).unwrap();
    let public = save_session(&empty_pr(&key_on("github.com", HEAD))).unwrap();
    let enterprise = save_session(&empty_pr(&key_on(GHE, HEAD))).unwrap();
    assert_eq!(manifest_of(&g).len(), 4);

    // Several physical checkouts of one identified remote do not create ambiguity.
    let result = prune_review_sessions_in_dir(
        &g.path,
        Some(Path::new("https://github.com/o/r")),
        PruneCriterion::Empty,
        true,
    )
    .unwrap();
    assert_eq!(
        cleanup_paths(result),
        HashSet::from([a_path.clone(), b_path.clone(), public.clone(),])
    );
    for dry_run in [true, false] {
        let result = prune_review_sessions_in_dir(
            &g.path,
            Some(&a.path().join(".")),
            PruneCriterion::Empty,
            dry_run,
        )
        .unwrap();
        assert_eq!(
            cleanup_paths(result),
            HashSet::from([a_path.clone(), public.clone()])
        );
        assert_eq!(a_path.exists(), dry_run);
        assert_eq!(public.exists(), dry_run);
        assert!(b_path.exists() && enterprise.exists());
    }
}

#[test]
fn should_not_guess_pr_identity_from_originless_checkout_names() {
    let g = reviews();
    let roots = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
    let checkouts: Vec<_> = roots
        .iter()
        .map(|root| {
            let path = root.path().join("r");
            git2::Repository::init(&path)
                .unwrap()
                .remote("upstream", "https://github.com/o/r")
                .unwrap();
            path
        })
        .collect();
    let locals: Vec<_> = checkouts
        .iter()
        .map(|path| save_session(&local_review(path)).unwrap())
        .collect();
    let pr = save_session(&empty_pr(&key_on("github.com", HEAD))).unwrap();
    assert_eq!(manifest_of(&g).len(), 3);
    let result =
        prune_review_sessions_in_dir(&g.path, Some(Path::new("r")), PruneCriterion::Empty, true);
    let Err(TuicrError::InvalidInput(message)) = result else {
        panic!("originless physical checkouts are distinct identities: {result:?}");
    };
    for path in &checkouts {
        assert!(message.contains(&fs::canonicalize(path).unwrap().display().to_string()));
    }
    for dry_run in [true, false] {
        let result = prune_review_sessions_in_dir(
            &g.path,
            Some(&checkouts[0].join(".")),
            PruneCriterion::Empty,
            dry_run,
        )
        .unwrap();
        assert_eq!(cleanup_paths(result), HashSet::from([locals[0].clone()]));
        assert_eq!(locals[0].exists(), dry_run);
        assert!(locals[1].exists() && pr.exists());
    }
}

#[test]
fn should_use_existing_remote_resolution_for_prune() {
    for (url, repository) in [
        (
            "ssh://git@altssh.bitbucket.org:443/o/r.git",
            ForgeRepository::bitbucket("bitbucket.org", "o", "r"),
        ),
        (
            "ssh://git@ssh.github.com:443/o/r.git",
            ForgeRepository::github("github.com", "o", "r"),
        ),
        (
            "https://gitlab.com/org/team/r.git",
            ForgeRepository::gitlab("gitlab.com", "org/team", "r"),
        ),
        (
            "git@gitlab.com:1234/team/r.git",
            ForgeRepository::gitlab("gitlab.com", "1234/team", "r"),
        ),
        (
            "https://dev.azure.com/org/project/_git/r",
            ForgeRepository::azure("dev.azure.com", "org/project", "r"),
        ),
    ] {
        let g = reviews();
        let checkout = checkout(Some(url));
        let local = save_session(&local_review(checkout.path())).unwrap();
        let pr = save_session(&empty_pr(&PrSessionKey::new(repository, 42, HEAD))).unwrap();
        let expected = HashSet::from([local.clone(), pr.clone()]);
        assert_eq!(manifest_of(&g).len(), 2);
        for selector in [Path::new(url), checkout.path()] {
            let result =
                prune_review_sessions_in_dir(&g.path, Some(selector), PruneCriterion::Empty, true)
                    .unwrap();
            assert_eq!(cleanup_paths(result), expected, "{url}");
        }
        assert!(local.exists() && pr.exists());
    }
}

#[test]
fn should_not_infer_a_pr_repository_from_a_lossy_origin() {
    for url in [
        "https://ghe.internal:8443/o/r",
        "https://ghe.internal:65536/o/r",
        "https://ghe.internal:8443/o/r?x=a b",
    ] {
        let g = reviews();
        let checkout = checkout(Some(url));
        let local = save_session(&local_review(checkout.path())).unwrap();
        let without_port = save_session(&empty_pr(&key_on("ghe.internal", HEAD))).unwrap();
        let with_port = save_session(&empty_pr(&key_on("ghe.internal:8443", HEAD))).unwrap();
        assert_eq!(manifest_of(&g).len(), 3);
        for dry_run in [true, false] {
            let result = prune_review_sessions_in_dir(
                &g.path,
                Some(checkout.path()),
                PruneCriterion::Empty,
                dry_run,
            )
            .unwrap();
            assert_eq!(
                cleanup_paths(result),
                HashSet::from([local.clone()]),
                "{url}"
            );
            assert_eq!(local.exists(), dry_run);
            assert!(without_port.exists() && with_port.exists(), "{url}");
        }
    }
}

#[test]
fn should_keep_literal_canonical_forge_namespaces_and_recorded_ports() {
    let g = reviews();
    let literal = save_session(&empty_pr(&PrSessionKey::new(
        ForgeRepository::gerrit("gerrit.example.test", "a/tools"),
        42,
        HEAD,
    )))
    .unwrap();
    let transport = save_session(&empty_pr(&PrSessionKey::new(
        ForgeRepository::gerrit("gerrit.example.test", "tools"),
        42,
        HEAD,
    )))
    .unwrap();
    let port = save_session(&empty_pr(&key_on("ghe.internal:8443", HEAD))).unwrap();
    let no_port = save_session(&empty_pr(&key_on(GHE, HEAD))).unwrap();
    assert_eq!(manifest_of(&g).len(), 4);
    for (selector, expected) in [
        ("forge:gerrit.example.test/a/tools", literal),
        ("https://gerrit.example.test/a/tools", transport),
        ("forge:GHE.INTERNAL:8443/o/r", port),
        ("forge:GHE.INTERNAL./o/r", no_port),
    ] {
        for dry_run in [true, false] {
            let result = prune_review_sessions_in_dir(
                &g.path,
                Some(Path::new(selector)),
                PruneCriterion::Empty,
                dry_run,
            )
            .unwrap();
            assert_eq!(
                cleanup_paths(result),
                HashSet::from([expected.clone()]),
                "{selector}"
            );
            assert_eq!(expected.exists(), dry_run);
        }
    }
    assert!(manifest_of(&g).is_empty());
}

#[test]
fn should_not_broaden_qualified_prune_with_unverifiable_legacy_records() {
    let g = reviews();
    let mut paths = Vec::new();
    for number in 42..47 {
        let mut key = key_on(GHE, HEAD);
        key.number = number;
        paths.push(write_legacy(&g, &key, "legacy"));
    }
    fs::remove_file(&paths[1]).unwrap();
    fs::write(&paths[2], "{corrupt").unwrap();
    fs::write(&paths[4], [0xff]).unwrap();
    fs::write(
        &paths[3],
        serde_json::to_string(&empty_pr(&PrSessionKey::new(
            ForgeRepository::github(GHE, "other", "r"),
            45,
            HEAD,
        )))
        .unwrap(),
    )
    .unwrap();
    let corrupt = fs::read(&paths[2]).unwrap();
    let foreign = fs::read(&paths[3]).unwrap();
    let fast_key = key_on(GHE, "new");
    let fast = save_session(&empty_pr(&fast_key)).unwrap();
    fs::remove_file(&fast).unwrap();
    assert_eq!(manifest_of(&g).len(), 6);

    for dry_run in [true, false] {
        let result = prune_review_sessions_in_dir(
            &g.path,
            Some(Path::new("forge:ghe.internal/o/r")),
            PruneCriterion::UpdatedBefore(Utc::now() + chrono::Duration::days(1)),
            dry_run,
        )
        .unwrap();
        assert_eq!(
            cleanup_paths(result),
            HashSet::from([paths[0].clone(), fast.clone()])
        );
        assert_eq!(fs::read(&paths[2]).unwrap(), corrupt);
        assert_eq!(fs::read(&paths[3]).unwrap(), foreign);
        assert!(!paths[1].exists());
        assert_eq!(fs::read(&paths[4]).unwrap(), [0xff]);
        assert_eq!(manifest_of(&g).len(), if dry_run { 6 } else { 4 });
    }
}

#[test]
fn should_leave_no_match_prune_unchanged() {
    let g = reviews();
    let legacy = write_legacy(&g, &key_on(GHE, HEAD), "draft");
    let public = save_session(&empty_pr(&key_on("github.com", HEAD))).unwrap();
    fs::remove_file(&legacy).unwrap();
    fs::create_dir(&legacy).unwrap();
    let bytes = fs::read(&public).unwrap();
    let mut index = fs::read(g.path.join(MANIFEST_FILENAME)).unwrap();
    index.extend_from_slice(b" \n");
    fs::write(g.path.join(MANIFEST_FILENAME), &index).unwrap();
    for selector in ["other/repository", "forge:other.host/other/repository"] {
        for dry_run in [true, false] {
            let result = prune_review_sessions_in_dir(
                &g.path,
                Some(Path::new(selector)),
                PruneCriterion::Empty,
                dry_run,
            )
            .unwrap();
            assert!(result.is_empty());
            assert_eq!(fs::read(&public).unwrap(), bytes);
            assert_eq!(fs::read(g.path.join(MANIFEST_FILENAME)).unwrap(), index);
            assert!(legacy.is_dir());
        }
    }
}

#[test]
fn should_reject_malformed_qualified_prune_before_storage_migration() {
    for legacy in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let reviews_dir = root.path().join("reviews");
        fs::create_dir(&reviews_dir).unwrap();
        if legacy {
            fs::write(reviews_dir.join("old-session.json"), "legacy contents").unwrap();
        }
        assert!(!reviews_dir.join(SESSIONS_DIRNAME).exists());
        for selector in ["forge:tuicr", "https://tuicr"] {
            for dry_run in [true, false] {
                let result = prune_review_sessions_in_dir(
                    &reviews_dir,
                    Some(Path::new(selector)),
                    PruneCriterion::Empty,
                    dry_run,
                );
                assert!(
                    matches!(result, Err(TuicrError::InvalidInput(_))),
                    "{result:?}"
                );
                assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
                assert_eq!(
                    fs::read_dir(&reviews_dir).unwrap().count(),
                    usize::from(legacy)
                );
                if legacy {
                    assert_eq!(
                        fs::read(reviews_dir.join("old-session.json")).unwrap(),
                        b"legacy contents"
                    );
                }
            }
        }
    }
}

#[test]
fn should_match_qualified_repository_names_exactly() {
    for selector in [
        "https://gerrit.example.test/platform/tools",
        "forge:gerrit.example.test/platform/tools",
    ] {
        let g = reviews();
        let upper = save_session(&empty_pr(&PrSessionKey::new(
            ForgeRepository::gerrit("gerrit.example.test", "platform/Tools"),
            42,
            HEAD,
        )))
        .unwrap();
        for dry_run in [true, false] {
            assert!(
                prune_review_sessions_in_dir(
                    &g.path,
                    Some(Path::new(selector)),
                    PruneCriterion::Empty,
                    dry_run,
                )
                .unwrap()
                .is_empty(),
                "{selector} selected a different repository"
            );
            assert!(upper.exists());
        }
        let lower = save_session(&empty_pr(&PrSessionKey::new(
            ForgeRepository::gerrit("gerrit.example.test", "platform/tools"),
            42,
            HEAD,
        )))
        .unwrap();
        assert_ne!(upper, lower);
        for dry_run in [true, false] {
            assert_eq!(
                cleanup_paths(
                    prune_review_sessions_in_dir(
                        &g.path,
                        Some(Path::new(selector)),
                        PruneCriterion::Empty,
                        dry_run,
                    )
                    .unwrap()
                ),
                HashSet::from([lower.clone()])
            );
            assert!(upper.exists());
        }
    }
}

#[test]
fn should_reject_remote_selector_when_resolution_drops_its_service_port() {
    let g = reviews();
    let paths: Vec<_> = [GHE, "ghe.internal:8443"]
        .into_iter()
        .map(|host| save_session(&empty_pr(&key_on(host, HEAD))).unwrap())
        .collect();
    assert_ne!(paths[0], paths[1]);
    let index = fs::read(g.path.join(MANIFEST_FILENAME)).unwrap();
    for selector in [
        "https://ghe.internal:8443/o/r",
        "ghe.internal:8443/o/r",
        "https://ghe.internal:65536/o/r",
        "https://ghe.internal:8443/o/r?x=a b",
    ] {
        for dry_run in [true, false] {
            assert!(
                matches!(
                    prune_review_sessions_in_dir(
                        &g.path,
                        Some(Path::new(selector)),
                        PruneCriterion::Empty,
                        dry_run,
                    ),
                    Err(TuicrError::InvalidInput(_))
                ),
                "{selector} lost its service port"
            );
            assert_eq!(fs::read(g.path.join(MANIFEST_FILENAME)).unwrap(), index);
            assert!(paths.iter().all(|path| path.exists()));
        }
    }
}

#[test]
fn should_not_use_an_out_of_scope_alias_to_make_a_review_eligible() {
    let g = reviews();
    let path = save_session(&empty_pr(&key_on("github.com", HEAD))).unwrap();
    let mut manifest = manifest_of(&g);
    let current = manifest.entries["gh:o/r/pr/42"][0].clone();
    let cutoff = current.updated_at - chrono::Duration::days(1);
    let mut alias = current.clone();
    alias.updated_at = cutoff - chrono::Duration::days(1);
    assert!(current.updated_at > cutoff && alias.updated_at < cutoff);
    assert_eq!(current.path, alias.path);
    manifest.upsert("gh:elsewhere/other/pr/42".into(), alias);
    manifest::save_manifest(&g.path, &manifest).unwrap();
    let index = fs::read(g.path.join(MANIFEST_FILENAME)).unwrap();
    for dry_run in [true, false] {
        assert!(
            prune_review_sessions_in_dir(
                &g.path,
                Some(Path::new("forge:github.com/o/r")),
                PruneCriterion::UpdatedBefore(cutoff),
                dry_run,
            )
            .unwrap()
            .is_empty()
        );
        assert!(path.exists());
        assert_eq!(fs::read(g.path.join(MANIFEST_FILENAME)).unwrap(), index);
    }
}

const HEAD: &str = "abc";
const GHE: &str = "ghe.internal";

#[test]
fn should_pin_new_and_legacy_hash_inputs() {
    let g = reviews();
    let key = key_on(GHE, HEAD);
    assert!(legacy_file(&g, &key).ends_with("sessions/34408a3899b90ad6.json"));
    assert!(new_file(&g, &key).ends_with("sessions/0f4734d2a724a5a3.json"));
    assert!(new_file(&g, &key_on("github.com", HEAD)).ends_with("sessions/3e72591c6bebb1b0.json"));
}

// T1
#[test]
fn should_give_two_hosts_two_files_and_two_buckets() {
    let g = reviews();
    let ghe = key_on(GHE, HEAD);
    let public = key_on("github.com", HEAD);
    let a = save_session(&session_with(&ghe, "ghe")).unwrap();
    let b = save_session(&session_with(&public, "public")).unwrap();
    assert_ne!(a, b);
    assert_eq!(a, new_file(&g, &ghe));
    assert_eq!(b, new_file(&g, &public));
    let m = manifest_of(&g);
    assert_eq!(
        hosts_in(&m, "gh:o/r/pr/42@ghe.internal"),
        vec![Some(GHE.into())]
    );
    assert_eq!(
        hosts_in(&m, "gh:o/r/pr/42"),
        vec![Some("github.com".into())]
    );
    assert_eq!(load_session(&a).unwrap().review_comments[0].content, "ghe");
}

// T2
#[test]
fn should_not_overwrite_legacy_ghe_file_with_public_save() {
    let g = reviews();
    let legacy = write_legacy(&g, &key_on(GHE, HEAD), "ghe draft");
    let before = fs::read(&legacy).unwrap();
    let public = key_on("github.com", HEAD);
    let saved = save_session(&session_with(&public, "public")).unwrap();
    assert_eq!(saved, new_file(&g, &public));
    assert_ne!(saved, legacy);
    assert_eq!(fs::read(&legacy).unwrap(), before);
    let m = manifest_of(&g);
    assert_eq!(
        hosts_in(&m, "gh:o/r/pr/42"),
        vec![None, Some("github.com".into())]
    );
}

// T3
#[test]
fn should_not_overwrite_legacy_public_file_with_ghe_save() {
    let g = reviews();
    let legacy = write_legacy(&g, &key_on("github.com", HEAD), "public draft");
    let before = fs::read(&legacy).unwrap();
    let ghe = key_on(GHE, HEAD);
    let saved = save_session(&session_with(&ghe, "ghe")).unwrap();
    assert_eq!(saved, new_file(&g, &ghe));
    assert_eq!(fs::read(&legacy).unwrap(), before);
}

// T4
#[test]
fn should_reopen_legacy_ghe_session_at_its_own_path_and_slug() {
    let g = reviews();
    let key = key_on(GHE, HEAD);
    let legacy = write_legacy(&g, &key, "old");
    assert_eq!(session_path(&session_with(&key, "x")).unwrap(), legacy);
    let (path, found) = load_pr_session(&key).unwrap().unwrap();
    assert_eq!(path, legacy);
    assert_eq!(found.review_comments[0].content, "old");
    save_session(&session_with(&key, "newer")).unwrap();
    assert_eq!(file_count(&g), 1);
    let m = manifest_of(&g);
    assert_eq!(hosts_in(&m, "gh:o/r/pr/42"), vec![None]);
    assert_eq!(m.len(), 1);
}

// T5
#[test]
fn should_keep_cached_path_stable_over_saves_and_ref_updates() {
    let g = reviews();
    for legacy in [false, true] {
        let key = key_on(GHE, if legacy { "legacyhead" } else { "newhead" });
        let first = if legacy {
            write_legacy(&g, &key, "old")
        } else {
            save_session(&session_with(&key, "one")).unwrap()
        };
        let second = save_session(&session_with(&key, "two")).unwrap();
        let third = save_session(&session_with(&key, "three")).unwrap();
        assert_eq!(first, second);
        assert_eq!(second, third);
        let (updated, ()) = update_session_in_dir(&first, &dir_of(&g), |s| {
            s.review_comments.clear();
            Ok(())
        })
        .unwrap();
        assert!(updated.review_comments.is_empty());
        assert!(load_session(&first).unwrap().review_comments.is_empty());
    }
}

// T6
#[test]
fn should_keep_active_registry_entry_across_saves_and_refuse_delete() {
    let g = reviews();
    let key = key_on(GHE, HEAD);
    let path = write_legacy(&g, &key, "old");
    let session = session_with(&key, "x");
    mark_session_active_in_dir(&session, &path, &g.path).unwrap();
    save_session(&session_with(&key, "again")).unwrap();
    assert!(
        active_session_paths_in_dir(&g.path)
            .unwrap()
            .contains(&normalize_active_path(&path))
    );
    assert_eq!(
        delete_inactive_session_in_dir(&path, &g.path).unwrap(),
        DeleteOutcome::Active
    );
    assert!(path.exists());
}

// T7
#[test]
fn should_never_touch_corrupt_legacy_file_and_error_on_corrupt_new_file() {
    let g = reviews();
    let key = key_on(GHE, HEAD);
    let legacy = legacy_file(&g, &key);
    fs::create_dir_all(legacy.parent().unwrap()).unwrap();
    fs::write(&legacy, "{not json").unwrap();
    let saved = save_session(&session_with(&key, "mine")).unwrap();
    assert_eq!(saved, new_file(&g, &key));
    assert_eq!(fs::read_to_string(&legacy).unwrap(), "{not json");

    // a corrupt NEW file is never overwritten
    let other = key_on(GHE, "otherhead");
    let n = new_file(&g, &other);
    fs::write(&n, "garbage").unwrap();
    assert!(save_session(&session_with(&other, "x")).is_err());
    assert_eq!(fs::read_to_string(&n).unwrap(), "garbage");
}

// T8
#[test]
fn should_let_legacy_and_host_entries_coexist_and_prefer_host_entry() {
    let g = reviews();
    let legacy_key = key_on(GHE, "a");
    write_legacy(&g, &legacy_key, "ghe");
    save_session(&session_with(&key_on("github.com", "b"), "pub")).unwrap();
    let mut m = manifest_of(&g);
    assert_eq!(
        hosts_in(&m, "gh:o/r/pr/42"),
        vec![None, Some("github.com".into())]
    );
    let host_entry = m.get_pr_for("gh:o/r/pr/42", Some("github.com")).unwrap();
    assert!(matches!(
        &host_entry.kind,
        ManifestKind::Pr { host: Some(_), .. }
    ));
    // another host only finds the legacy entry (callers verify content)
    let fallback = m.get_pr_for("gh:o/r/pr/42", Some(GHE)).unwrap();
    assert!(matches!(
        &fallback.kind,
        ManifestKind::Pr { host: None, .. }
    ));
    // a legacy write replaces the legacy entry only
    let legacy_entry = fallback.clone();
    let mut newer = legacy_entry.clone();
    newer.path = PathBuf::from("sessions/other.json");
    m.upsert("gh:o/r/pr/42".into(), newer);
    assert_eq!(m.entries["gh:o/r/pr/42"].len(), 2);
    assert!(m.get_pr_for("gh:o/r/pr/42", Some("github.com")).is_some());
}

// T10
#[test]
fn should_not_surface_previous_head_of_another_host() {
    let g = reviews();
    save_session(&session_with(&key_on(GHE, "old"), "ghe")).unwrap();
    assert!(
        load_previous_head_pr_session(&key_on("github.com", "new"))
            .unwrap()
            .is_none()
    );
    assert!(
        load_previous_head_pr_session(&key_on(GHE, "new"))
            .unwrap()
            .is_some()
    );
    drop(g);

    // legacy bucket fallback: host mismatch is rejected, match is found
    let _g = reviews();
    write_legacy(&_g, &key_on(GHE, "old"), "ghe");
    assert!(
        load_previous_head_pr_session(&key_on("github.com", "new"))
            .unwrap()
            .is_none()
    );
    assert!(
        load_previous_head_pr_session(&key_on(GHE, "new"))
            .unwrap()
            .is_some()
    );
}

// T11
#[test]
fn should_resolve_selectors_and_markers_without_crossing_hosts() {
    let g = reviews();
    let dir = dir_of(&g);
    // new sessions: marker == manifest key
    let public = key_on("github.com", HEAD);
    let ghe = key_on(GHE, HEAD);
    let p = save_session(&session_with(&public, "p")).unwrap();
    let h = save_session(&session_with(&ghe, "h")).unwrap();
    assert_eq!(
        session_marker_slug(&session_with(&public, "x")).unwrap(),
        "gh:o/r/pr/42"
    );
    assert_eq!(
        session_marker_slug(&session_with(&ghe, "x")).unwrap(),
        "gh:o/r/pr/42@ghe.internal"
    );
    assert_eq!(
        pr_session_path_in_dir(&dir, "gh:o/r/pr/42").unwrap(),
        Some(p)
    );
    assert_eq!(
        pr_session_path_in_dir(&dir, "gh:o/r/pr/42@ghe.internal").unwrap(),
        Some(h)
    );
    drop(g);

    // legacy default-host session: marker stays hostless and resolves
    let g = reviews();
    let dir = dir_of(&g);
    let legacy_pub = write_legacy(&g, &public, "p");
    assert_eq!(
        session_marker_slug(&session_with(&public, "x")).unwrap(),
        "gh:o/r/pr/42"
    );
    assert_eq!(
        pr_session_path_in_dir(&dir, "gh:o/r/pr/42").unwrap(),
        Some(legacy_pub)
    );
    drop(g);

    // legacy non-default session: host-qualified marker resolves to its file,
    // a hostless selector never does (no Some entry present at all)
    let g = reviews();
    let dir = dir_of(&g);
    let legacy_ghe = write_legacy(&g, &ghe, "h");
    let marker = session_marker_slug(&session_with(&ghe, "x")).unwrap();
    assert_eq!(marker, "gh:o/r/pr/42@ghe.internal");
    assert_eq!(
        pr_session_path_in_dir(&dir, &marker).unwrap(),
        Some(legacy_ghe)
    );
    assert_eq!(pr_session_path_in_dir(&dir, "gh:o/r/pr/42").unwrap(), None);
}

// T12
#[test]
fn should_leave_local_session_identity_untouched() {
    let g = reviews();
    let repo = std::env::temp_dir().join(format!("tuicr-repo-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&repo).unwrap();
    let session = ReviewSession::new(
        repo,
        "abc1234".to_string(),
        Some("main".to_string()),
        SessionDiffSource::WorkingTree,
    );
    let slug = slug_for_session(&session).unwrap();
    let target = target_for_session(&session, &g.path).unwrap();
    assert_eq!(target.relative, relative_path_for_local(&slug, &session));
    assert_eq!(target.manifest_slug, slug.to_string());
    assert_eq!(target.host, None);
    let path = save_session(&session).unwrap();
    assert_eq!(path, g.path.join(target.relative));
    assert_eq!(session_marker_slug(&session).unwrap(), slug.to_string());
}

// T13
#[test]
fn should_find_session_file_when_crash_left_it_unindexed() {
    let g = reviews();
    let key = key_on(GHE, HEAD);
    let saved = save_session(&session_with(&key, "n")).unwrap();
    fs::remove_file(g.path.join(MANIFEST_FILENAME)).unwrap();
    let (path, found) = load_pr_session(&key).unwrap().unwrap();
    assert_eq!(path, saved);
    assert_eq!(found.review_comments[0].content, "n");
    // reindexed
    assert!(
        manifest_of(&g)
            .get_pr_for("gh:o/r/pr/42@ghe.internal", Some(GHE))
            .is_some()
    );

    // same for a legacy file without manifest entry
    let legacy_key = key_on("ghe2.internal", HEAD);
    let legacy = write_legacy(&g, &legacy_key, "old");
    fs::remove_file(g.path.join(MANIFEST_FILENAME)).unwrap();
    let (path, _) = load_pr_session(&legacy_key).unwrap().unwrap();
    assert_eq!(path, legacy);
}

// T14
#[test]
fn should_not_write_to_repaired_legacy_ref_once_new_file_exists() {
    let g = reviews();
    let key = key_on(GHE, HEAD);
    let legacy = legacy_file(&g, &key);
    fs::create_dir_all(legacy.parent().unwrap()).unwrap();
    fs::write(&legacy, "{broken").unwrap();
    let n = save_session(&session_with(&key, "n-only draft")).unwrap();
    assert_eq!(n, new_file(&g, &key));
    // L becomes readable again
    let repaired = serde_json::to_string_pretty(&session_with(&key, "legacy")).unwrap();
    fs::write(&legacy, &repaired).unwrap();
    let err = update_session_in_dir(&legacy, &g.path, |s| {
        s.review_comments.clear();
        Ok(())
    })
    .unwrap_err();
    assert!(matches!(err, TuicrError::SessionTargetChanged(_)), "{err}");
    assert_eq!(fs::read_to_string(&legacy).unwrap(), repaired);
    assert_eq!(
        load_session(&n).unwrap().review_comments[0].content,
        "n-only draft"
    );
}

// T15
#[test]
fn should_not_cross_hosts_between_coexisting_legacy_ghe_and_new_public() {
    let g = reviews();
    let dir = dir_of(&g);
    let legacy_ghe = write_legacy(&g, &key_on(GHE, "a"), "ghe");
    let public = save_session(&session_with(&key_on("github.com", "b"), "pub")).unwrap();
    // hostless selector (new public marker, CLI) -> public only
    assert_eq!(
        pr_session_path_in_dir(&dir, "gh:o/r/pr/42").unwrap(),
        Some(public.clone())
    );
    assert_eq!(
        pr_session_path_in_dir(&dir, "gh:o/r/pr/42@github.com").unwrap(),
        Some(public)
    );
    // legacy GHE marker -> GHE only
    assert_eq!(
        pr_session_path_in_dir(&dir, "gh:o/r/pr/42@ghe.internal").unwrap(),
        Some(legacy_ghe)
    );
    // manifest reset: the Some(github.com) entry is gone, hostless selector
    // must still never reach the legacy GHE None entry
    let mut m = manifest_of(&g);
    m.entries
        .get_mut("gh:o/r/pr/42")
        .unwrap()
        .retain(|e| matches!(&e.kind, ManifestKind::Pr { host: None, .. }));
    manifest::save_manifest(&g.path, &m).unwrap();
    assert_eq!(pr_session_path_in_dir(&dir, "gh:o/r/pr/42").unwrap(), None);
}

// T16
#[test]
fn should_prune_legacy_bucket_and_register_resolved_marker() {
    let g = reviews();
    let key = key_on(GHE, HEAD);
    let legacy = write_legacy(&g, &key, "old");
    let public = save_session(&session_with(&key_on("github.com", "b"), "pub")).unwrap();
    mark_session_active_in_dir(&session_with(&key, "x"), &legacy, &g.path).unwrap();
    let active = load_active_sessions_unlocked(&g.path).unwrap();
    assert_eq!(active.sessions[0].slug, "gh:o/r/pr/42@ghe.internal");
    clear_active_session_for_pid_in_dir(&g.path).unwrap();

    assert!(delete_session_in_dir(&legacy, &g.path).unwrap());
    assert!(!legacy.exists());
    let m = manifest_of(&g);
    assert_eq!(
        hosts_in(&m, "gh:o/r/pr/42"),
        vec![Some("github.com".into())]
    );
    assert!(public.exists());
}

// T17
#[test]
fn should_fail_closed_on_occupied_foreign_new_file() {
    let g = reviews();
    let key = key_on(GHE, HEAD);
    let n = new_file(&g, &key);
    fs::create_dir_all(n.parent().unwrap()).unwrap();
    let foreign = serde_json::to_string_pretty(&session_with(&key_on(GHE, "zzz"), "f")).unwrap();
    fs::write(&n, &foreign).unwrap();
    assert!(save_session(&session_with(&key, "mine")).is_err());
    assert_eq!(fs::read_to_string(&n).unwrap(), foreign);
}

// T18
#[test]
fn should_round_trip_ports_and_ipv6_hosts() {
    let g = reviews();
    for host in ["ghe.internal:443", "[::1]:443"] {
        let key = key_on(host, HEAD);
        let saved = save_session(&session_with(&key, host)).unwrap();
        let bucket = format!("gh:o/r/pr/42@{host}");
        assert_eq!(hosts_in(&manifest_of(&g), &bucket), vec![Some(host.into())]);
        assert_eq!(
            pr_session_path_in_dir(&g.path, &bucket).unwrap(),
            Some(saved.clone())
        );
        assert_eq!(load_pr_session(&key).unwrap().unwrap().0, saved);
        // the host never reaches a path component
        assert!(
            !saved
                .strip_prefix(&g.path)
                .unwrap()
                .to_string_lossy()
                .contains(':')
        );
    }
    assert_eq!(file_count(&g), 2);
}

// T19
#[test]
fn should_normalize_host_for_hash_slug_field_and_comparisons() {
    let g = reviews();
    let raw = key_on("GHE.Internal", HEAD);
    let lower = key_on("ghe.internal", HEAD);
    let dotted = key_on("ghe.internal.", HEAD);
    for k in [&lower, &dotted] {
        assert_eq!(new_pr_target(k).relative, new_pr_target(&raw).relative);
        assert_eq!(new_pr_target(k).manifest_slug, "gh:o/r/pr/42@ghe.internal");
        assert_eq!(new_pr_target(k).host.as_deref(), Some("ghe.internal"));
    }
    let saved = save_session(&session_with(&raw, "raw")).unwrap();
    assert_eq!(
        hosts_in(&manifest_of(&g), "gh:o/r/pr/42@ghe.internal"),
        vec![Some("ghe.internal".into())]
    );
    // reopen through another spelling: no foreign-key error, same file
    assert_eq!(load_pr_session(&lower).unwrap().unwrap().0, saved);
    assert_eq!(
        save_session(&session_with(&dotted, "again")).unwrap(),
        saved
    );
    assert_eq!(
        pr_session_path_in_dir(&g.path, "gh:o/r/pr/42@ghe.internal").unwrap(),
        Some(saved)
    );
    assert_eq!(file_count(&g), 1);
    // www.github.com is a distinct host
    assert_ne!(
        new_pr_target(&key_on("www.github.com", HEAD)).relative,
        new_pr_target(&key_on("github.com", HEAD)).relative
    );
    assert_eq!(
        new_pr_target(&key_on("www.github.com", HEAD)).manifest_slug,
        "gh:o/r/pr/42@www.github.com"
    );
    // legacy file persisted with a raw host is found by a normalized key
    let legacy_raw = key_on("GHE2.Internal", HEAD);
    let legacy = write_legacy(&g, &legacy_raw, "old");
    assert_eq!(
        session_path(&session_with(&key_on("ghe2.internal.", HEAD), "x")).unwrap(),
        legacy
    );
    assert_eq!(
        pr_session_path_in_dir(&g.path, "gh:o/r/pr/42@ghe2.internal").unwrap(),
        Some(legacy)
    );
    assert!(
        load_previous_head_pr_session(&key_on("ghe2.internal", "newer"))
            .unwrap()
            .is_some()
    );
}

// T20
#[test]
fn should_split_unreadable_legacy_file_into_absent_corrupt_and_io_error() {
    let g = reviews();
    let key = key_on(GHE, HEAD);
    let legacy = legacy_file(&g, &key);
    fs::create_dir_all(legacy.parent().unwrap()).unwrap();

    // NotFound -> N
    assert_eq!(
        resolve_pr_target(&g.path, &key).unwrap().relative,
        new_pr_target(&key).relative
    );
    // parse error -> N, L untouched, lookups skip it
    fs::write(&legacy, "{").unwrap();
    assert_eq!(
        resolve_pr_target(&g.path, &key).unwrap().relative,
        new_pr_target(&key).relative
    );
    assert!(load_pr_session(&key).unwrap().is_none());
    // a corrupt legacy manifest entry is skipped, not an error
    let mut m = Manifest::new();
    let t = legacy_pr_target(&key);
    m.upsert(
        t.manifest_slug.clone(),
        manifest::entry_from_session(&session_with(&key, "x"), t.relative.clone(), t.anchor),
    );
    manifest::save_manifest(&g.path, &m).unwrap();
    assert!(load_pr_session(&key).unwrap().is_none());
    assert!(
        load_previous_head_pr_session(&key_on(GHE, "new"))
            .unwrap()
            .is_none()
    );
    assert_eq!(
        pr_session_path_in_dir(&g.path, "gh:o/r/pr/42@ghe.internal").unwrap(),
        None
    );
    assert_eq!(fs::read_to_string(&legacy).unwrap(), "{");

    // other I/O error (a directory at L) -> error everywhere, no N created
    fs::remove_file(&legacy).unwrap();
    fs::create_dir(&legacy).unwrap();
    assert!(resolve_pr_target(&g.path, &key).is_err());
    assert!(save_session(&session_with(&key, "x")).is_err());
    assert!(!new_file(&g, &key).exists());
    assert!(load_pr_session(&key).is_err());
    assert!(load_previous_head_pr_session(&key_on(GHE, "new")).is_err());
    assert!(pr_session_path_in_dir(&g.path, "gh:o/r/pr/42@ghe.internal").is_err());
    assert!(session_path(&session_with(&key, "x")).is_err());
}

#[test]
fn should_verify_legacy_host_before_pruning_but_preserve_list_discovery() {
    for io_error in [false, true] {
        let g = reviews();
        let legacy = write_legacy(&g, &key_on(GHE, HEAD), "enterprise draft");
        let legacy_bytes = fs::read(&legacy).unwrap();
        let public =
            save_session(&session_with(&key_on("github.com", HEAD), "public draft")).unwrap();
        let public_bytes = fs::read(&public).unwrap();
        assert_ne!(legacy, public);
        assert_eq!(
            hosts_in(&manifest_of(&g), "gh:o/r/pr/42")
                .into_iter()
                .collect::<HashSet<_>>(),
            HashSet::from([None, Some("github.com".into())])
        );
        let selector = Path::new("https://github.com/o/r");
        if io_error {
            fs::remove_file(&legacy).unwrap();
            fs::create_dir(&legacy).unwrap();
            assert!(legacy.is_dir());
        }
        // List remains host-agnostic and does not read legacy holders.
        for selector in [selector, Path::new("forge:ghe.internal/o/r")] {
            let selected = list_sessions_for_selector_in_dir(&g.path, selector).unwrap();
            assert_eq!(selected.len(), 2);
            assert_eq!(
                selected
                    .into_iter()
                    .map(|(_, entry)| g.path.join(entry.path))
                    .collect::<HashSet<_>>(),
                HashSet::from([public.clone(), legacy.clone()])
            );
        }
        let cutoff = Utc::now() + chrono::Duration::days(1);
        assert!(
            manifest_of(&g)
                .iter()
                .all(|(_, entry)| entry.updated_at < cutoff)
        );

        for dry_run in [true, false] {
            let result = prune_review_sessions_in_dir(
                &g.path,
                Some(selector),
                PruneCriterion::UpdatedBefore(cutoff),
                dry_run,
            );
            if io_error {
                assert!(matches!(result, Err(TuicrError::Io(_))));
                assert_eq!(fs::read(&public).unwrap(), public_bytes);
                assert_eq!(manifest_of(&g).len(), 2);
            } else {
                let selected = result.unwrap();
                assert_eq!(selected.len(), 1);
                assert_eq!(selected[0].path, public);
                assert_eq!(public.exists(), dry_run);
                assert_eq!(fs::read(&legacy).unwrap(), legacy_bytes);
                assert_eq!(manifest_of(&g).len(), if dry_run { 2 } else { 1 });
            }
        }
    }
}

#[test]
fn should_render_and_parse_host_qualified_slugs() {
    // T9 (storage-facing half; grammar tests live in slug.rs)
    for (key, expected) in [
        (key_on("github.com", HEAD), "gh:o/r/pr/42"),
        (key_on("GitHub.com.", HEAD), "gh:o/r/pr/42"),
        (key_on(GHE, HEAD), "gh:o/r/pr/42@ghe.internal"),
        (key_on("[::1]:443", HEAD), "gh:o/r/pr/42@[::1]:443"),
    ] {
        let slug = Slug::from(&key);
        assert_eq!(slug.to_string(), expected);
        assert_eq!(expected.parse::<Slug>().unwrap(), slug);
    }
}

// Activation reindexes both possible PR files and refuses a foreign occupant.
#[test]
fn should_activate_and_reindex_legacy_and_new_files_and_refuse_foreign_occupant() {
    let g = reviews();
    let key = key_on(GHE, HEAD);
    let legacy = write_legacy(&g, &key, "old");
    fs::remove_file(g.path.join(MANIFEST_FILENAME)).unwrap();
    activate_session_in_dir(
        &session_with(&key, "x"),
        Some(&legacy),
        None,
        ActivationMode::Open,
        &g.path,
        |_| unreachable!(),
    )
    .unwrap();
    assert_eq!(hosts_in(&manifest_of(&g), "gh:o/r/pr/42"), vec![None]);

    let other = key_on("ghe3.internal", HEAD);
    let n = new_file(&g, &other);
    fs::write(
        &n,
        serde_json::to_string_pretty(&session_with(&key_on("ghe3.internal", "zzz"), "f")).unwrap(),
    )
    .unwrap();
    assert!(
        activate_session_in_dir(
            &session_with(&other, "x"),
            Some(&n),
            None,
            ActivationMode::Open,
            &g.path,
            |_| unreachable!()
        )
        .is_err()
    );
    assert!(
        activate_session_in_dir(
            &session_with(&other, "x"),
            Some(&legacy),
            None,
            ActivationMode::Open,
            &g.path,
            |_| unreachable!()
        )
        .is_err()
    );
}

#[test]
fn should_prefer_outgoing_legacy_head_over_competing_host_aware_head_on_new_head_activation() {
    let g = reviews();
    let legacy_key = key_on(GHE, "head-legacy");
    let legacy_path = write_legacy(&g, &legacy_key, "from-outgoing-legacy");
    let competing_key = key_on(GHE, "head-competing");
    save_session_in_dir(&session_with(&competing_key, "from-competing-new"), &g.path).unwrap();

    let incoming_key = key_on(GHE, "head-incoming");
    let incoming = session_with(&incoming_key, "fresh");
    let mut carried_from = None;
    let active = activate_session_in_dir(
        &incoming,
        None,
        Some(PreferredPreviousPr {
            path: &legacy_path,
            key: &legacy_key,
        }),
        ActivationMode::Open,
        &g.path,
        |previous| {
            carried_from = previous.map(|p| p.review_comments[0].content.clone());
            incoming.clone()
        },
    )
    .unwrap();
    assert!(active.created);
    assert_eq!(carried_from.as_deref(), Some("from-outgoing-legacy"));
}

#[test]
fn should_keep_newer_head_manifest_slot_on_delayed_same_head_refresh() {
    let g = reviews();
    let older_key = key_on(GHE, "head-older");
    let newer_key = key_on(GHE, "head-newer");
    let older_session = session_with(&older_key, "older");
    let newer_session = session_with(&newer_key, "newer");
    let older_path = save_session_in_dir(&older_session, &g.path).unwrap();
    let newer_path = save_session_in_dir(&newer_session, &g.path).unwrap();

    // TUI A finishes a same-head refresh for older_key after TUI B saved newer_key.
    let active = activate_session_in_dir(
        &older_session,
        None,
        None,
        ActivationMode::Refresh,
        &g.path,
        |_| unreachable!(),
    )
    .unwrap();
    assert_eq!(active.path, older_path);

    let bucket = format!("gh:o/r/pr/42@{GHE}");
    let slot = manifest_of(&g)
        .get_pr_for(&bucket, Some(GHE))
        .expect("PR manifest entry")
        .clone();
    assert_eq!(
        g.path.join(&slot.path),
        newer_path,
        "delayed same-head refresh must not redirect the PR slug back to an older head"
    );
}

// A manifest entry never vouches for a file of another PR: the file's own key
// decides (number, repo, forge, host).
#[test]
fn should_validate_headless_lookup_against_file_content() {
    let g = reviews();
    let key = key_on(GHE, HEAD);
    let saved = save_session(&session_with(&key, "x")).unwrap();
    let relative = new_pr_target(&key).relative;
    let mut m = manifest_of(&g);
    let entry = m.entries["gh:o/r/pr/42@ghe.internal"][0].clone();
    for lie in [
        "gh:o/r/pr/43@ghe.internal",
        "gh:o/other/pr/42@ghe.internal",
        "gh:p/r/pr/42@ghe.internal",
        "gl:o/r/pr/42@ghe.internal",
    ] {
        m.entries.insert(lie.to_string(), vec![entry.clone()]);
    }
    manifest::save_manifest(&g.path, &m).unwrap();
    for lie in [
        "gh:o/r/pr/43@ghe.internal",
        "gh:o/other/pr/42@ghe.internal",
        "gh:p/r/pr/42@ghe.internal",
        "gl:o/r/pr/42@ghe.internal",
    ] {
        assert_eq!(pr_session_path_in_dir(&g.path, lie).unwrap(), None, "{lie}");
    }
    assert_eq!(
        pr_session_path_in_dir(&g.path, "gh:o/r/pr/42@ghe.internal").unwrap(),
        Some(saved)
    );
    let _ = relative;
}

// A cached path spelled differently (`..`, symlinked temp dirs) is still the
// same file, not a changed target.
#[test]
fn should_treat_equivalent_spellings_of_cached_path_as_same_file() {
    let g = reviews();
    let key = key_on(GHE, HEAD);
    let saved = save_session(&session_with(&key, "one")).unwrap();
    let name = saved.file_name().unwrap().to_owned();
    let spelled = g
        .path
        .join("sessions")
        .join("..")
        .join("sessions")
        .join(name);
    let (path, _, ()) = save_session_by_identity_in_dir(
        &session_with(&key, "two"),
        &g.path,
        Some(&spelled),
        |persisted| Ok((persisted.unwrap(), ())),
    )
    .unwrap();
    assert_eq!(path, saved);
}
