use git2::Repository;
use std::path::Path;

use crate::error::Result;

/// Open the repository index, reloading it if it changed on disk.
///
/// The `Repository` is long-lived and caches its index, so without this an
/// external `git add` is invisible and writing the cached index back would
/// silently unstage it.
pub fn fresh_index(repo: &Repository) -> Result<git2::Index> {
    let mut index = repo.index()?;
    index.read(false)?;
    Ok(index)
}

pub fn stage_file(repo: &Repository, path: &Path) -> Result<()> {
    let mut index = fresh_index(repo)?;
    // `symlink_metadata` so a dangling symlink still counts as present.
    if repo
        .workdir()
        .is_some_and(|workdir| workdir.join(path).symlink_metadata().is_ok())
    {
        index.add_path(path)?;
    } else {
        index.remove_path(path)?;
    }
    index.write()?;
    Ok(())
}

/// The commit HEAD points at, or `None` on an unborn branch.
fn head_commit(repo: &Repository) -> Option<git2::Object<'_>> {
    repo.head()
        .ok()
        .and_then(|head| head.peel(git2::ObjectType::Commit).ok())
}

/// Reset one path's index entry to HEAD; on an unborn branch, or for a path
/// HEAD lacks, drop it from the index. The working tree is never touched.
///
/// The entry is written directly rather than through `reset_default`, which
/// treats paths as pathspecs: unstaging `a[1].txt` would also unstage `a1.txt`.
pub fn unstage_file(repo: &Repository, path: &Path) -> Result<()> {
    let mut index = fresh_index(repo)?;
    let head_entry = match head_commit(repo) {
        Some(head) => head
            .peel_to_tree()?
            .get_path(path)
            .ok()
            .filter(|entry| entry.kind() != Some(git2::ObjectType::Tree))
            .map(|entry| (entry.filemode(), entry.id())),
        None => None,
    };
    match head_entry {
        Some((mode, id)) => index.add(&head_index_entry(path, mode, id))?,
        None if index.get_path(path, 0).is_some() => index.remove_path(path)?,
        None => return Ok(()),
    }
    index.write()?;
    Ok(())
}

/// An index entry for a HEAD blob. The stat fields stay zero, so git re-hashes
/// the working-tree file instead of trusting cached metadata.
fn head_index_entry(path: &Path, mode: i32, id: git2::Oid) -> git2::IndexEntry {
    let zero = git2::IndexTime::new(0, 0);
    git2::IndexEntry {
        ctime: zero,
        mtime: zero,
        dev: 0,
        ino: 0,
        mode: mode as u32,
        uid: 0,
        gid: 0,
        file_size: 0,
        id,
        flags: 0,
        flags_extended: 0,
        path: index_path_bytes(path),
    }
}

/// A path as index entries store it: raw bytes, `/`-separated on every platform.
fn index_path_bytes(path: &Path) -> Vec<u8> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        path.as_os_str().as_bytes().to_vec()
    }
    #[cfg(not(unix))]
    {
        path.to_string_lossy().replace('\\', "/").into_bytes()
    }
}

/// Reset the whole index to HEAD (a mixed reset to HEAD itself); on an unborn
/// branch, empty the index. The working tree is never touched.
pub fn unstage_all(repo: &Repository) -> Result<()> {
    let mut index = fresh_index(repo)?;
    match head_commit(repo) {
        Some(head) => {
            let tree = head.peel_to_tree()?;
            index.read_tree(&tree)?;
        }
        None => index.clear()?,
    }
    index.write()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn create_initial_commit(repo: &Repository, file_name: &str, content: &str) {
        fs::write(repo.workdir().unwrap().join(file_name), content)
            .expect("failed to write initial file");

        let mut index = repo.index().expect("failed to open index");
        index
            .add_path(Path::new(file_name))
            .expect("failed to add file to index");
        index.write().expect("failed to write index");

        let tree_id = index.write_tree().expect("failed to write tree");
        let tree = repo.find_tree(tree_id).expect("failed to find tree");
        let sig = git2::Signature::now("Test User", "test@example.com")
            .expect("failed to create signature");

        repo.commit(Some("HEAD"), &sig, &sig, "initial", &tree, &[])
            .expect("failed to create commit");
    }

    #[test]
    fn stage_file_adds_to_index() {
        let temp_dir = tempfile::tempdir().expect("failed to create temp dir");
        let repo = Repository::init(temp_dir.path()).expect("failed to init repo");

        let file_path = temp_dir.path().join("test.txt");
        fs::write(&file_path, "hello\n").unwrap();

        stage_file(&repo, Path::new("test.txt")).unwrap();

        let index = repo.index().unwrap();
        assert!(index.get_path(Path::new("test.txt"), 0).is_some());
    }

    #[test]
    fn stage_file_removes_deleted_file_from_index() {
        let temp_dir = tempfile::tempdir().expect("failed to create temp dir");
        let repo = Repository::init(temp_dir.path()).expect("failed to init repo");
        create_initial_commit(&repo, "deleted.txt", "goodbye\n");

        fs::remove_file(temp_dir.path().join("deleted.txt")).expect("failed to delete file");

        stage_file(&repo, Path::new("deleted.txt")).unwrap();

        let reopened_repo = Repository::open(temp_dir.path()).expect("failed to reopen repo");
        let index = reopened_repo.index().expect("failed to reopen index");
        assert!(index.get_path(Path::new("deleted.txt"), 0).is_none());

        let head_tree = reopened_repo
            .head()
            .expect("failed to find HEAD")
            .peel_to_tree()
            .expect("failed to find HEAD tree");
        let diff = reopened_repo
            .diff_tree_to_index(Some(&head_tree), Some(&index), None)
            .expect("failed to diff HEAD against index");
        let delta = diff.deltas().next().expect("expected staged deletion");
        assert_eq!(delta.status(), git2::Delta::Deleted);
    }

    fn head_blob_id(repo: &Repository, name: &str) -> git2::Oid {
        repo.head()
            .unwrap()
            .peel_to_tree()
            .unwrap()
            .get_path(Path::new(name))
            .unwrap()
            .id()
    }

    fn reopened_index(path: &Path) -> git2::Index {
        Repository::open(path).unwrap().index().unwrap()
    }

    #[test]
    fn unstage_file_resets_modified_entry_to_head_and_keeps_worktree() {
        let temp_dir = tempfile::tempdir().unwrap();
        let repo = Repository::init(temp_dir.path()).unwrap();
        create_initial_commit(&repo, "a.txt", "one\n");
        fs::write(temp_dir.path().join("a.txt"), "two\n").unwrap();
        stage_file(&repo, Path::new("a.txt")).unwrap();
        assert_ne!(
            reopened_index(temp_dir.path())
                .get_path(Path::new("a.txt"), 0)
                .unwrap()
                .id,
            head_blob_id(&repo, "a.txt")
        );

        unstage_file(&repo, Path::new("a.txt")).unwrap();

        let entry = reopened_index(temp_dir.path())
            .get_path(Path::new("a.txt"), 0)
            .unwrap();
        assert_eq!(entry.id, head_blob_id(&repo, "a.txt"));
        assert_eq!(
            fs::read_to_string(temp_dir.path().join("a.txt")).unwrap(),
            "two\n"
        );
    }

    #[test]
    fn unstage_file_drops_newly_added_file_and_keeps_it_on_disk() {
        let temp_dir = tempfile::tempdir().unwrap();
        let repo = Repository::init(temp_dir.path()).unwrap();
        create_initial_commit(&repo, "a.txt", "one\n");
        fs::write(temp_dir.path().join("new.txt"), "fresh\n").unwrap();
        stage_file(&repo, Path::new("new.txt")).unwrap();

        unstage_file(&repo, Path::new("new.txt")).unwrap();

        assert!(
            reopened_index(temp_dir.path())
                .get_path(Path::new("new.txt"), 0)
                .is_none()
        );
        assert!(temp_dir.path().join("new.txt").exists());
    }

    #[test]
    fn unstage_file_restores_staged_deletion() {
        let temp_dir = tempfile::tempdir().unwrap();
        let repo = Repository::init(temp_dir.path()).unwrap();
        create_initial_commit(&repo, "gone.txt", "bye\n");
        fs::remove_file(temp_dir.path().join("gone.txt")).unwrap();
        stage_file(&repo, Path::new("gone.txt")).unwrap();

        unstage_file(&repo, Path::new("gone.txt")).unwrap();

        assert!(
            reopened_index(temp_dir.path())
                .get_path(Path::new("gone.txt"), 0)
                .is_some()
        );
        assert!(!temp_dir.path().join("gone.txt").exists());
    }

    #[test]
    fn unstage_file_works_on_unborn_branch() {
        let temp_dir = tempfile::tempdir().unwrap();
        let repo = Repository::init(temp_dir.path()).unwrap();
        fs::write(temp_dir.path().join("first.txt"), "hi\n").unwrap();
        stage_file(&repo, Path::new("first.txt")).unwrap();

        unstage_file(&repo, Path::new("first.txt")).unwrap();

        assert!(
            reopened_index(temp_dir.path())
                .get_path(Path::new("first.txt"), 0)
                .is_none()
        );
    }

    #[test]
    fn unstage_file_leaves_other_staged_files_alone() {
        let temp_dir = tempfile::tempdir().unwrap();
        let repo = Repository::init(temp_dir.path()).unwrap();
        create_initial_commit(&repo, "a.txt", "one\n");
        fs::write(temp_dir.path().join("b.txt"), "b\n").unwrap();
        fs::write(temp_dir.path().join("c.txt"), "c\n").unwrap();
        stage_file(&repo, Path::new("b.txt")).unwrap();
        stage_file(&repo, Path::new("c.txt")).unwrap();

        unstage_file(&repo, Path::new("b.txt")).unwrap();

        let index = reopened_index(temp_dir.path());
        assert!(index.get_path(Path::new("b.txt"), 0).is_none());
        assert!(index.get_path(Path::new("c.txt"), 0).is_some());
    }

    #[test]
    fn unstage_file_treats_path_literally_not_as_a_glob() {
        let temp_dir = tempfile::tempdir().unwrap();
        let repo = Repository::init(temp_dir.path()).unwrap();
        create_initial_commit(&repo, "base.txt", "base\n");
        fs::write(temp_dir.path().join("a[1].txt"), "bracket\n").unwrap();
        fs::write(temp_dir.path().join("a1.txt"), "plain\n").unwrap();
        stage_file(&repo, Path::new("a[1].txt")).unwrap();
        stage_file(&repo, Path::new("a1.txt")).unwrap();

        unstage_file(&repo, Path::new("a[1].txt")).unwrap();

        let index = reopened_index(temp_dir.path());
        assert!(index.get_path(Path::new("a[1].txt"), 0).is_none());
        assert!(
            index.get_path(Path::new("a1.txt"), 0).is_some(),
            "`a[1].txt` must not match `a1.txt` as a glob"
        );
    }

    #[test]
    fn unstage_all_resets_index_to_head() {
        let temp_dir = tempfile::tempdir().unwrap();
        let repo = Repository::init(temp_dir.path()).unwrap();
        create_initial_commit(&repo, "a.txt", "one\n");
        fs::write(temp_dir.path().join("a.txt"), "two\n").unwrap();
        fs::write(temp_dir.path().join("b.txt"), "b\n").unwrap();
        stage_file(&repo, Path::new("a.txt")).unwrap();
        stage_file(&repo, Path::new("b.txt")).unwrap();

        unstage_all(&repo).unwrap();

        let index = reopened_index(temp_dir.path());
        assert_eq!(
            index.get_path(Path::new("a.txt"), 0).unwrap().id,
            head_blob_id(&repo, "a.txt")
        );
        assert!(index.get_path(Path::new("b.txt"), 0).is_none());
        assert_eq!(
            fs::read_to_string(temp_dir.path().join("a.txt")).unwrap(),
            "two\n"
        );
    }

    #[test]
    fn unstage_all_empties_index_on_unborn_branch() {
        let temp_dir = tempfile::tempdir().unwrap();
        let repo = Repository::init(temp_dir.path()).unwrap();
        fs::write(temp_dir.path().join("first.txt"), "hi\n").unwrap();
        stage_file(&repo, Path::new("first.txt")).unwrap();

        unstage_all(&repo).unwrap();

        assert!(reopened_index(temp_dir.path()).is_empty());
        assert!(temp_dir.path().join("first.txt").exists());
    }

    #[cfg(unix)]
    #[test]
    fn stage_file_adds_dangling_symlink() {
        let temp_dir = tempfile::tempdir().unwrap();
        let repo = Repository::init(temp_dir.path()).unwrap();
        std::os::unix::fs::symlink("missing", temp_dir.path().join("dangling")).unwrap();

        stage_file(&repo, Path::new("dangling")).unwrap();

        let index = fresh_index(&repo).unwrap();
        assert!(index.get_path(Path::new("dangling"), 0).is_some());
    }
}
