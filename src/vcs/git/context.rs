use git2::Repository;
use std::path::Path;

use crate::error::{Result, TuicrError};
use crate::model::{DiffLine, FileStatus};
pub use crate::vcs::calculate_gap;
use crate::vcs::slice_context_lines;

/// Fetch context lines from a file for gap expansion.
///
/// When `ref_commit` is `Some`, reads from that commit's tree.
/// Otherwise: working tree for non-deleted, HEAD blob for deleted.
pub fn fetch_context_lines(
    repo: &Repository,
    file_path: &Path,
    file_status: FileStatus,
    ref_commit: Option<&str>,
    start_line: u32,
    end_line: u32,
) -> Result<Vec<DiffLine>> {
    if start_line > end_line || start_line == 0 {
        return Ok(Vec::new());
    }

    let content = read_file_content(repo, file_path, file_status, ref_commit)?;
    Ok(slice_context_lines(&content, start_line, end_line))
}

/// Get the total number of lines in a file.
pub fn file_line_count(
    repo: &Repository,
    file_path: &Path,
    file_status: FileStatus,
    ref_commit: Option<&str>,
) -> Result<u32> {
    let content = read_file_content(repo, file_path, file_status, ref_commit)?;
    Ok(content.lines().count() as u32)
}

fn read_file_content(
    repo: &Repository,
    file_path: &Path,
    file_status: FileStatus,
    ref_commit: Option<&str>,
) -> Result<String> {
    if let Some(commit) = ref_commit {
        fetch_commit_blob_content(repo, commit, file_path)
    } else if file_status == FileStatus::Deleted {
        fetch_blob_content(repo, file_path)
    } else {
        let workdir = repo.workdir().ok_or(TuicrError::NotARepository)?;
        crate::vcs::read_workdir_file(workdir, file_path).ok_or_else(|| {
            TuicrError::VcsCommand(format!(
                "failed to read {} from the working tree",
                file_path.to_string_lossy()
            ))
        })
    }
}

/// Fetch content from HEAD blob (for deleted files without a ref_commit).
fn fetch_blob_content(repo: &Repository, file_path: &Path) -> Result<String> {
    let head = repo.head()?.peel_to_tree()?;
    let entry = head.get_path(file_path)?;
    let blob = repo.find_blob(entry.id())?;
    Ok(String::from_utf8_lossy(blob.content()).into_owned())
}

/// Fetch content from an arbitrary commit's tree.
fn fetch_commit_blob_content(
    repo: &Repository,
    commit_spec: &str,
    file_path: &Path,
) -> Result<String> {
    let obj = repo.revparse_single(commit_spec)?;
    let tree = obj.peel_to_tree()?;
    let entry = tree.get_path(file_path)?;
    let blob = repo.find_blob(entry.id())?;
    Ok(String::from_utf8_lossy(blob.content()).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn should_not_follow_symlinks_in_context_or_line_count() {
        use std::os::unix::fs::symlink;

        let outside = tempfile::tempdir().unwrap();
        let secret = outside.path().join("secret.txt");
        std::fs::write(&secret, "TOP_SECRET\nline 2\n").unwrap();

        let repo_dir = tempfile::tempdir().unwrap();
        let repo = Repository::init(repo_dir.path()).unwrap();
        symlink(&secret, repo_dir.path().join("link.txt")).unwrap();

        assert!(
            file_line_count(&repo, Path::new("link.txt"), FileStatus::Added, None).is_err(),
            "file_line_count must not follow symlinks"
        );
        assert!(
            fetch_context_lines(&repo, Path::new("link.txt"), FileStatus::Added, None, 1, 2)
                .is_err(),
            "fetch_context_lines must not follow symlinks"
        );
    }

    #[test]
    fn should_read_committed_files_that_are_not_utf8() {
        let repo_dir = tempfile::tempdir().unwrap();
        let repo = Repository::init(repo_dir.path()).unwrap();
        std::fs::write(repo_dir.path().join("latin.txt"), b"caf\xe9\nend\n").unwrap();
        let mut index = repo.index().unwrap();
        index.add_path(Path::new("latin.txt")).unwrap();
        let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
        let author = git2::Signature::now("t", "t@example.com").unwrap();
        repo.commit(Some("HEAD"), &author, &author, "add", &tree, &[])
            .unwrap();

        for (status, commit) in [
            (FileStatus::Modified, Some("HEAD")),
            (FileStatus::Deleted, None),
        ] {
            let path = Path::new("latin.txt");
            let lines = fetch_context_lines(&repo, path, status, commit, 1, 2).unwrap();
            let text: Vec<&str> = lines.iter().map(|line| line.content.as_str()).collect();
            assert_eq!(text, ["caf\u{fffd}", "end"]);
            assert_eq!(file_line_count(&repo, path, status, commit).unwrap(), 2);
        }
    }
}
