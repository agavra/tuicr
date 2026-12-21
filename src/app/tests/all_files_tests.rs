//! `--all-files` path enumeration and session key, reached through
//! `vcs::detect_tracked_paths_vcs` and `VcsBackend::list_tracked_paths`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::app::init::pristine_paths_and_session_key;
use crate::app::*;
use crate::error::TuicrError;
use crate::model::{FileStatus, ReviewSession, SessionDiffSource};
use crate::review_store::ReviewStore;
use crate::syntax::SyntaxHighlighter;
use crate::theme::Theme;
use crate::vcs::{FileBackend, GitBackendPreference, VcsBackend, VcsDiffOptions};

const PREFERENCES: [GitBackendPreference; 2] =
    [GitBackendPreference::Libgit2, GitBackendPreference::Cli];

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

fn run(program: &str, dir: &Path, args: &[&str]) -> String {
    let output = Command::new(program)
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap_or_else(|err| panic!("failed to run {program}: {err}"));
    assert!(
        output.status.success(),
        "{program} {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

fn git(dir: &Path, args: &[&str]) -> String {
    let mut full = vec![
        "-c",
        "commit.gpgsign=false",
        "-c",
        "user.name=Tuicr Test",
        "-c",
        "user.email=tuicr@example.com",
    ];
    full.extend_from_slice(args);
    run("git", dir, &full)
}

fn available(program: &str) -> bool {
    Command::new(program)
        .arg("--version")
        .output()
        .is_ok_and(|output| output.status.success())
}

/// The key the pre-`VcsBackend` code built: `git rev-parse --short HEAD` and
/// FNV-1a over each absolute path plus a newline.
fn legacy_key(head_dir: &Path, paths: &[PathBuf]) -> String {
    let mut joined = Vec::new();
    for path in paths {
        joined.extend_from_slice(path.as_os_str().as_encoded_bytes());
        joined.push(b'\n');
    }
    let head = git(head_dir, &["rev-parse", "--short", "HEAD"]);
    format!("pristine:{head}:{:016x}", crate::hash::fnv1a_64(&joined))
}

fn write(root: &Path, rel: &str, contents: &str) {
    let path = root.join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, contents).unwrap();
}

fn key_for(
    cwd: &Path,
    preference: GitBackendPreference,
) -> crate::error::Result<(Vec<PathBuf>, String, PathBuf)> {
    pristine_paths_and_session_key(cwd, preference, VcsDiffOptions::default())
}

#[test]
fn should_key_a_subdirectory_launch_by_its_own_tracked_paths() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    git(&root, &["init", "-q"]);
    write(&root, "README.md", "readme\n");
    write(&root, "src/lib.rs", "pub fn f() {}\n");
    write(&root, "src/nested/mod.rs", "// mod\n");
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-q", "-m", "init"]);
    write(&root, "src/untracked.rs", "// untracked\n");
    let src = root.join("src");

    let expected_paths = vec![src.join("lib.rs"), src.join("nested/mod.rs")];
    let expected_key = legacy_key(&root, &expected_paths);
    for preference in PREFERENCES {
        let (paths, key, repo_root) = key_for(&src, preference).expect("subdirectory launch");
        assert_eq!(paths, expected_paths, "{preference:?}");
        assert_eq!(key, expected_key, "{preference:?}");
        assert_eq!(repo_root, root, "{preference:?}");
    }

    let root_paths = vec![
        root.join("README.md"),
        root.join("src/lib.rs"),
        root.join("src/nested/mod.rs"),
    ];
    for preference in PREFERENCES {
        let (paths, key, repo_root) = key_for(&root, preference).expect("root launch");
        assert_eq!(paths, root_paths, "{preference:?}");
        assert_eq!(key, legacy_key(&root, &root_paths), "{preference:?}");
        assert_eq!(repo_root, root, "{preference:?}");
        assert_ne!(key, expected_key, "a subdirectory keys its own session");
    }
}

#[test]
fn should_filter_a_subdirectory_launch_with_repository_root_rules() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    git(&root, &["init", "-q"]);
    write(&root, "README.md", "readme\n");
    write(&root, "src/lib.rs", "pub fn f() {}\n");
    write(&root, "src/main.rs", "fn main() {}\n");
    write(&root, "src/generated/drop.rs", "// drop\n");
    write(&root, "src/generated/keep.rs", "// keep\n");
    write(&root, "src/scratch.log", "log\n");
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-q", "-m", "init"]);
    write(
        &root,
        ".tuicrignore",
        "src/generated/\n!src/generated/keep.rs\n",
    );
    write(&root, ".gitignore", "*.log\n");
    let src = root.join("src");
    let highlighter = SyntaxHighlighter::default();

    for preference in PREFERENCES {
        let (paths, _, repo_root) = key_for(&src, preference).expect("subdirectory launch");
        let vcs = FileBackend::new_pristine(paths, src.clone()).expect("pristine backend");
        let diff_files = vcs
            .get_working_tree_diff(&highlighter)
            .expect("pristine diff");
        let filtered = App::filter_ignored_diff_files(&vcs, &repo_root, diff_files);
        let mut kept: Vec<PathBuf> = filtered
            .iter()
            .map(|file| file.display_path().to_path_buf())
            .collect();
        kept.sort();
        assert_eq!(
            kept,
            [
                PathBuf::from("generated").join("keep.rs"),
                PathBuf::from("lib.rs"),
                PathBuf::from("main.rs"),
            ],
            "{preference:?}"
        );
    }
}

/// A saved `--file <dir>` review (directory review) is keyed to that
/// directory and listed in `:sessions` from inside a subdirectory `-A`
/// launch. Resuming it keeps the pristine backend, so its loader must match
/// ignore rules against the repository root rather than the launch directory.
#[test]
fn should_filter_a_resumed_directory_review_with_repository_root_rules() {
    let _reviews = TestReviewsDir::new();
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    git(&root, &["init", "-q"]);
    write(&root, "README.md", "readme\n");
    write(&root, "src/lib.rs", "pub fn f() {}\n");
    write(&root, "src/main.rs", "fn main() {}\n");
    write(&root, "src/generated/drop.rs", "// drop\n");
    write(&root, "src/generated/keep.rs", "// keep\n");
    write(&root, "src/scratch.log", "log\n");
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-q", "-m", "init"]);
    write(
        &root,
        ".tuicrignore",
        "src/generated/\n!src/generated/keep.rs\n",
    );
    write(&root, ".gitignore", "*.log\n");
    let src = root.join("src");

    for preference in PREFERENCES {
        let (paths, base_commit, repo_root) =
            key_for(&src, preference).expect("subdirectory launch");
        let vcs = FileBackend::new_pristine(paths, src.clone()).expect("pristine backend");
        let mut vcs_info = vcs.info().clone();
        vcs_info.head_commit = base_commit;
        let session = ReviewSession::new(
            vcs_info.root_path.clone(),
            vcs_info.head_commit.clone(),
            vcs_info.branch_name.clone(),
            SessionDiffSource::Pristine,
        );
        let mut app = App::build(
            Box::new(vcs),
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
        .expect("build pristine app");
        app.is_pristine_mode = true;
        app.pristine_repo_root = Some(repo_root);

        // The directory review a `tuicr --file src` run persists: its
        // repo_path is the launch directory, and a reviewed file puts it on
        // the Sessions tab.
        let mut saved = ReviewSession::new(
            src.clone(),
            "file".to_string(),
            None,
            SessionDiffSource::WorkingTree,
        );
        saved.add_file(PathBuf::from("main.rs"), FileStatus::Added, 0);
        saved
            .files
            .get_mut(Path::new("main.rs"))
            .expect("registered main.rs")
            .mark_reviewed();
        ReviewStore::new()
            .save_review(&saved)
            .expect("persist directory review");

        app.load_sessions_tab();
        assert_eq!(app.sessions_tab.rows().len(), 1, "{preference:?}");
        app.sessions_tab_select().expect("resume directory review");

        let mut kept: Vec<PathBuf> = app
            .diff_files
            .iter()
            .map(|file| file.display_path().to_path_buf())
            .collect();
        kept.sort();
        assert_eq!(
            kept,
            [
                PathBuf::from("generated").join("keep.rs"),
                PathBuf::from("lib.rs"),
                PathBuf::from("main.rs"),
            ],
            "{preference:?}"
        );
        assert_eq!(app.session.diff_source, SessionDiffSource::WorkingTree);
    }
}

#[test]
fn should_keep_git_paths_and_key_in_a_colocated_jj_repository() {
    if !available("jj") {
        eprintln!("Skipping test: jj command not available");
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let jj = |args: &[&str]| {
        let mut full = vec![
            "--config",
            "signing.behavior=drop",
            "--config",
            "user.name=Tuicr Test",
            "--config",
            "user.email=tuicr@example.com",
        ];
        full.extend_from_slice(args);
        run("jj", &root, &full)
    };
    jj(&["git", "init", "--colocate"]);
    write(&root, "hello.txt", "hello\n");
    write(&root, "src/lib.rs", "pub fn f() {}\n");
    jj(&["commit", "-m", "init"]);
    assert!(root.join(".jj").is_dir() && root.join(".git").exists());

    // The tracked set is whatever Git's index holds, as before.
    let ls_files = git(&root, &["ls-files"]);
    let expected_paths: Vec<PathBuf> = ls_files.lines().map(|line| root.join(line)).collect();
    assert_eq!(
        expected_paths,
        vec![root.join("hello.txt"), root.join("src/lib.rs")]
    );
    let expected_key = legacy_key(&root, &expected_paths);

    for preference in PREFERENCES {
        let (paths, key, repo_root) = key_for(&root, preference).expect("colocated jj+git launch");
        assert_eq!(paths, expected_paths, "{preference:?}");
        assert_eq!(key, expected_key, "{preference:?}");
        assert_eq!(repo_root, root, "{preference:?}");
    }
}

#[test]
fn should_report_not_a_repository_outside_git() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().canonicalize().unwrap();
    write(&dir, "file.txt", "x\n");
    for preference in PREFERENCES {
        assert!(
            matches!(key_for(&dir, preference), Err(TuicrError::NotARepository)),
            "{preference:?}"
        );
    }
}

#[test]
fn should_report_not_a_repository_in_a_non_colocated_jj_repository() {
    if !available("jj") {
        eprintln!("Skipping test: jj command not available");
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    run(
        "jj",
        &root,
        &[
            "--config",
            "git.colocate=false",
            "--config",
            "user.name=Tuicr Test",
            "--config",
            "user.email=tuicr@example.com",
            "git",
            "init",
        ],
    );
    assert!(
        !root.join(".git").exists(),
        "repository must not be colocated"
    );
    write(&root, "hello.txt", "hello\n");
    for preference in PREFERENCES {
        assert!(
            matches!(key_for(&root, preference), Err(TuicrError::NotARepository)),
            "{preference:?}"
        );
    }
}

#[test]
fn should_report_not_a_repository_in_a_mercurial_repository() {
    if !available("hg") {
        eprintln!("Skipping test: hg command not available");
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    run("hg", &root, &["init"]);
    write(&root, "hello.txt", "hello\n");
    run("hg", &root, &["add", "hello.txt"]);
    for preference in PREFERENCES {
        assert!(
            matches!(key_for(&root, preference), Err(TuicrError::NotARepository)),
            "{preference:?}"
        );
    }
}
