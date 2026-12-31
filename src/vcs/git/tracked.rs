//! Git's `--all-files` path enumeration ([`VcsBackend::list_tracked_paths`]
//! and [`VcsBackend::short_head_id`]).
//!
//! Whole-repo review mode (`tuicr --all-files`) needs a list of every file
//! the user can annotate. Both Git backend variants (libgit2 and CLI) shell
//! out to `git ls-files -z` to enumerate the tracked set, so untracked build
//! artifacts (`target/`, `node_modules/`, etc.) are excluded without having
//! to maintain a deny-list and without depending on the absence of a
//! `.gitignore`.
//!
//! [`VcsBackend::list_tracked_paths`]: crate::vcs::VcsBackend::list_tracked_paths
//! [`VcsBackend::short_head_id`]: crate::vcs::VcsBackend::short_head_id

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::error::{Result, TuicrError};
use crate::vcs::traits::NO_HEAD_ID;

/// Enumerate every tracked file under `cwd`, returning sorted absolute paths.
/// `git ls-files` lists only the part of the repository below `cwd`, so the
/// review keeps the launch directory's scope.
///
/// The list is taken from `git ls-files -z`, so it reflects exactly what
/// git considers tracked (post-`.gitignore`, post-`.git/info/exclude`,
/// untracked files excluded). Deleted-but-tracked entries are filtered out
/// at the boundary: a path that no longer exists on disk is dropped.
///
/// # Errors
///
/// Returns [`TuicrError::NotARepository`] if `git ls-files` cannot find a
/// repository at `cwd` (or git is not on `PATH`). Returns
/// [`TuicrError::NoChanges`] when the repository exists but has no tracked
/// files on disk.
pub fn collect_tracked_paths(cwd: &Path) -> Result<Vec<PathBuf>> {
    let output = Command::new("git")
        .arg("-C")
        .arg(cwd)
        .arg("ls-files")
        .arg("-z")
        .output()
        .map_err(|_| TuicrError::NotARepository)?;

    if !output.status.success() {
        return Err(TuicrError::NotARepository);
    }

    let mut paths: Vec<PathBuf> = decode_nul_tracked_paths(cwd, &output.stdout)
        .into_iter()
        .filter(|path| {
            std::fs::symlink_metadata(path)
                .map(|metadata| metadata.file_type().is_file())
                .unwrap_or(false)
        })
        .collect();

    paths.sort();
    // A conflicted path is listed once per index stage.
    paths.dedup();

    if paths.is_empty() {
        return Err(TuicrError::NoChanges);
    }

    Ok(paths)
}

fn decode_nul_tracked_paths(cwd: &Path, stdout: &[u8]) -> Vec<PathBuf> {
    stdout
        .split(|byte| *byte == 0)
        .filter(|part| !part.is_empty())
        .map(|part| cwd.join(super::raw::path_buf_from_bytes(part)))
        .collect()
}

/// Return the short SHA of HEAD for the git repo at `repo_root`, or the
/// `"none"` sentinel if HEAD is unborn (e.g. a freshly-initialized repo
/// with no commits) or any subprocess error occurs.
///
/// The result is used as a component of pristine session keys; an
/// advancing HEAD changes the key but the persistence-layer prefix-match
/// keeps comments attached across `git pull`.
#[must_use]
pub fn head_short_sha(repo_root: &Path) -> String {
    let output = match Command::new("git")
        .arg("-C")
        .arg(repo_root)
        .args(["rev-parse", "--short", "HEAD"])
        .output()
    {
        Ok(out) if out.status.success() => out,
        _ => return NO_HEAD_ID.to_string(),
    };
    let trimmed = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if trimmed.is_empty() {
        NO_HEAD_ID.to_string()
    } else {
        trimmed
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::process::Command;

    use super::*;

    fn init_git_repo(dir: &Path) {
        Command::new("git")
            .args(["-C"])
            .arg(dir)
            .arg("init")
            .arg("-q")
            .output()
            .expect("git init");
        Command::new("git")
            .args(["-C"])
            .arg(dir)
            .args(["config", "user.email", "tester@example.com"])
            .output()
            .expect("git config email");
        Command::new("git")
            .args(["-C"])
            .arg(dir)
            .args(["config", "user.name", "Tester"])
            .output()
            .expect("git config name");
    }

    fn git_add_commit(dir: &Path) {
        Command::new("git")
            .args(["-C"])
            .arg(dir)
            .args(["add", "-A"])
            .output()
            .expect("git add");
        // `-c commit.gpgsign=false` overrides any global signing config so
        // contributors with commit signing enabled aren't prompted to sign
        // this throwaway commit in the temp repo.
        Command::new("git")
            .args(["-C"])
            .arg(dir)
            .args(["-c", "commit.gpgsign=false", "commit", "-q", "-m", "init"])
            .output()
            .expect("git commit");
    }

    #[test]
    fn errors_when_not_a_git_repo() {
        let dir = tempfile::tempdir().unwrap();
        let result = collect_tracked_paths(dir.path());
        assert!(matches!(result, Err(TuicrError::NotARepository)));
    }

    #[test]
    fn errors_when_repo_has_no_tracked_files() {
        let dir = tempfile::tempdir().unwrap();
        init_git_repo(dir.path());
        let result = collect_tracked_paths(dir.path());
        assert!(matches!(result, Err(TuicrError::NoChanges)));
    }

    #[test]
    fn lists_only_tracked_files() {
        let dir = tempfile::tempdir().unwrap();
        init_git_repo(dir.path());
        fs::write(dir.path().join("kept.txt"), "hello\n").unwrap();
        fs::write(dir.path().join(".gitignore"), "ignored.txt\n").unwrap();
        fs::write(dir.path().join("ignored.txt"), "skip me\n").unwrap();
        git_add_commit(dir.path());
        // Add an untracked file after the commit -- must NOT appear.
        fs::write(dir.path().join("untracked.txt"), "untracked\n").unwrap();

        let paths = collect_tracked_paths(dir.path()).unwrap();
        let names: Vec<String> = paths
            .iter()
            .map(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("")
                    .to_string()
            })
            .collect();

        assert!(names.contains(&"kept.txt".to_string()));
        assert!(names.contains(&".gitignore".to_string()));
        assert!(!names.contains(&"ignored.txt".to_string()));
        assert!(!names.contains(&"untracked.txt".to_string()));
    }

    #[test]
    fn drops_deleted_but_tracked_entries() {
        let dir = tempfile::tempdir().unwrap();
        init_git_repo(dir.path());
        fs::write(dir.path().join("kept.txt"), "k\n").unwrap();
        fs::write(dir.path().join("removed.txt"), "r\n").unwrap();
        git_add_commit(dir.path());
        // Remove from disk but keep in the index by skipping `git rm`.
        fs::remove_file(dir.path().join("removed.txt")).unwrap();

        let paths = collect_tracked_paths(dir.path()).unwrap();
        let names: Vec<String> = paths
            .iter()
            .filter_map(|p| p.file_name()?.to_str().map(str::to_string))
            .collect();

        assert!(names.contains(&"kept.txt".to_string()));
        assert!(!names.contains(&"removed.txt".to_string()));
    }

    #[test]
    fn lists_a_conflicted_file_once() {
        let dir = tempfile::tempdir().unwrap();
        init_git_repo(dir.path());
        let git = |args: &[&str]| {
            Command::new("git")
                .arg("-C")
                .arg(dir.path())
                .args(["-c", "commit.gpgsign=false"])
                .args(args)
                .output()
                .expect("git")
        };
        let clash = dir.path().join("clash.txt");
        fs::write(&clash, "base\n").unwrap();
        git_add_commit(dir.path());
        git(&["checkout", "-q", "-b", "topic"]);
        fs::write(&clash, "topic\n").unwrap();
        git_add_commit(dir.path());
        git(&["checkout", "-q", "-b", "other", "HEAD~1"]);
        fs::write(&clash, "other\n").unwrap();
        git_add_commit(dir.path());
        git(&["merge", "topic"]);
        let stages = git(&["ls-files", "-u"]).stdout;
        assert_eq!(stages.iter().filter(|byte| **byte == b'\n').count(), 3);

        assert_eq!(collect_tracked_paths(dir.path()).unwrap(), [clash]);
    }

    #[cfg(unix)]
    #[test]
    fn skips_tracked_symlinks() {
        use std::os::unix::fs::symlink;

        let outside = tempfile::tempdir().unwrap();
        let secret = outside.path().join("secret.txt");
        fs::write(&secret, "TOP_SECRET\n").unwrap();

        let dir = tempfile::tempdir().unwrap();
        init_git_repo(dir.path());
        fs::write(dir.path().join("kept.txt"), "ok\n").unwrap();
        symlink(&secret, dir.path().join("link.txt")).unwrap();
        git_add_commit(dir.path());

        let paths = collect_tracked_paths(dir.path()).unwrap();
        let names: Vec<String> = paths
            .iter()
            .filter_map(|p| p.file_name()?.to_str().map(str::to_string))
            .collect();

        assert!(names.contains(&"kept.txt".to_string()));
        assert!(
            !names.contains(&"link.txt".to_string()),
            "tracked symlinks must be excluded from pristine file collection"
        );
    }

    #[cfg(unix)]
    #[test]
    fn preserves_non_utf8_tracked_paths() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;

        let root = Path::new("/tmp/repo");
        let stdout = b"ok.txt\0dir/bad-\xff-name.txt\0";
        let paths = decode_nul_tracked_paths(root, stdout);

        assert_eq!(paths.len(), 2);
        assert_eq!(paths[0], root.join("ok.txt"));
        assert_eq!(
            paths[1],
            root.join(Path::new(OsStr::from_bytes(b"dir/bad-\xff-name.txt")))
        );
    }
}
