use git2::{Delta, Diff, DiffFindOptions, DiffOptions, Repository};
use std::path::{Path, PathBuf};

use crate::error::{Result, TuicrError};
use crate::model::{DiffFile, DiffHunk, DiffLine, FileStatus, LineOrigin};
use crate::syntax::SyntaxHighlighter;
use crate::vcs::traits::{
    ChangeKind, DiffWhitespaceMode, ResolvedRevisionRange, RevisionDiffTarget,
};
use crate::vcs::whitespace::{WhitespaceComparison, materialize_diff};
use crate::vcs::{enhance_with_full_file_highlight, tabify};

pub fn get_working_tree_diff(
    repo: &Repository,
    whitespace_mode: &DiffWhitespaceMode,
    include_untracked: bool,
    highlighter: &SyntaxHighlighter,
) -> Result<Vec<DiffFile>> {
    materialize_diff(whitespace_mode, |comparison| {
        get_working_tree_diff_once(repo, comparison, include_untracked, highlighter)
    })
}

fn get_working_tree_diff_once(
    repo: &Repository,
    comparison: WhitespaceComparison,
    include_untracked: bool,
    highlighter: &SyntaxHighlighter,
) -> Result<Vec<DiffFile>> {
    // Unborn HEAD (fresh `git init` / `git clone` of an empty remote) has no
    // tree to compare against; diff against an empty baseline so freshly
    // staged/added files still surface in the working-tree review.
    let head = repo.head().ok().and_then(|h| h.peel_to_tree().ok());

    let mut opts = diff_options(comparison);
    if include_untracked {
        opts.include_untracked(true);
        opts.show_untracked_content(true);
        opts.recurse_untracked_dirs(true);
    }

    let diff = repo.diff_tree_to_workdir_with_index(head.as_ref(), Some(&mut opts))?;
    let mut files = parse_diff(repo, diff, highlighter)?;
    enhance_with_full_file_highlight(
        &mut files,
        highlighter,
        |path| {
            head.as_ref()
                .and_then(|tree| read_path_from_tree(repo, tree, path))
        },
        |path| read_path_from_workdir(repo, path),
    );
    Ok(files)
}

/// Get the staged diff (index vs HEAD)
/// On repos with no commits (unborn HEAD), diffs against an empty tree.
pub fn get_staged_diff(
    repo: &Repository,
    whitespace_mode: &DiffWhitespaceMode,
    highlighter: &SyntaxHighlighter,
) -> Result<Vec<DiffFile>> {
    materialize_diff(whitespace_mode, |comparison| {
        get_staged_diff_once(repo, comparison, highlighter)
    })
}

fn get_staged_diff_once(
    repo: &Repository,
    comparison: WhitespaceComparison,
    highlighter: &SyntaxHighlighter,
) -> Result<Vec<DiffFile>> {
    let head = repo.head().ok().and_then(|h| h.peel_to_tree().ok());
    let index = super::staging::fresh_index(repo)?;
    let mut opts = diff_options(comparison);

    let diff = repo.diff_tree_to_index(head.as_ref(), Some(&index), Some(&mut opts))?;
    let mut files = parse_diff(repo, diff, highlighter)?;
    enhance_with_full_file_highlight(
        &mut files,
        highlighter,
        |path| {
            head.as_ref()
                .and_then(|tree| read_path_from_tree(repo, tree, path))
        },
        |path| read_path_from_index(repo, &index, path),
    );
    Ok(files)
}

/// Get the unstaged diff (working tree vs index)
/// List the changed paths for either the staged or unstaged diff, without
/// materializing hunks or running the syntax highlighter. Lets callers verify
/// `get_change_status` against ignore rules cheaply — full diff parsing only
/// happens once the user actually selects the staged/unstaged view.
pub fn list_changed_paths(
    repo: &Repository,
    kind: ChangeKind,
    include_untracked: bool,
) -> Result<Vec<PathBuf>> {
    let diff = match kind {
        ChangeKind::Staged => {
            let head = repo.head().ok().and_then(|h| h.peel_to_tree().ok());
            let index = super::staging::fresh_index(repo)?;
            let mut opts = diff_options(WhitespaceComparison::Normal);
            repo.diff_tree_to_index(head.as_ref(), Some(&index), Some(&mut opts))?
        }
        ChangeKind::Unstaged => {
            let index = super::staging::fresh_index(repo)?;
            let mut opts = diff_options(WhitespaceComparison::Normal);
            if include_untracked {
                opts.include_untracked(true);
                // `show_untracked_content(false)` keeps libgit2 from reading each
                // untracked file's bytes — only the paths are needed here.
                opts.show_untracked_content(false);
                opts.recurse_untracked_dirs(true);
            }
            opts.skip_binary_check(true);
            repo.diff_index_to_workdir(Some(&index), Some(&mut opts))?
        }
    };

    let mut paths: Vec<PathBuf> = Vec::with_capacity(diff.deltas().len());
    for delta in diff.deltas() {
        let path = delta
            .new_file()
            .path()
            .or_else(|| delta.old_file().path())
            .map(PathBuf::from);
        if let Some(p) = path {
            paths.push(p);
        }
    }
    Ok(paths)
}

pub fn get_unstaged_diff(
    repo: &Repository,
    whitespace_mode: &DiffWhitespaceMode,
    include_untracked: bool,
    highlighter: &SyntaxHighlighter,
) -> Result<Vec<DiffFile>> {
    materialize_diff(whitespace_mode, |comparison| {
        get_unstaged_diff_once(repo, comparison, include_untracked, highlighter)
    })
}

fn get_unstaged_diff_once(
    repo: &Repository,
    comparison: WhitespaceComparison,
    include_untracked: bool,
    highlighter: &SyntaxHighlighter,
) -> Result<Vec<DiffFile>> {
    let index = super::staging::fresh_index(repo)?;
    let mut opts = diff_options(comparison);
    opts.include_untracked(include_untracked);
    opts.show_untracked_content(include_untracked);
    opts.recurse_untracked_dirs(include_untracked);

    let diff = repo.diff_index_to_workdir(Some(&index), Some(&mut opts))?;
    let mut files = parse_diff(repo, diff, highlighter)?;
    enhance_with_full_file_highlight(
        &mut files,
        highlighter,
        |path| read_path_from_index(repo, &index, path),
        |path| read_path_from_workdir(repo, path),
    );
    Ok(files)
}

/// Get the diff for a range of commits.
/// `commit_ids` should be ordered from oldest to newest.
/// The diff compares the oldest commit's parent to the newest commit.
pub fn get_commit_range_diff(
    repo: &Repository,
    revision_range: &ResolvedRevisionRange<'_>,
    whitespace_mode: &DiffWhitespaceMode,
    highlighter: &SyntaxHighlighter,
) -> Result<Vec<DiffFile>> {
    materialize_diff(whitespace_mode, |comparison| {
        get_commit_range_diff_once(repo, revision_range, comparison, highlighter)
    })
}

fn get_commit_range_diff_once(
    repo: &Repository,
    revision_range: &ResolvedRevisionRange<'_>,
    comparison: WhitespaceComparison,
    highlighter: &SyntaxHighlighter,
) -> Result<Vec<DiffFile>> {
    let (old_tree, new_tree) = match &revision_range.diff_target {
        RevisionDiffTarget::CommitList => {
            commit_list_range_trees(repo, &revision_range.commit_ids)?
        }
        RevisionDiffTarget::Explicit { base, head } => {
            let old_tree = match base {
                Some(base) => Some(tree_for_commit(repo, base)?),
                None => None,
            };
            let new_tree = tree_for_commit(repo, head)?;
            (old_tree, new_tree)
        }
    };

    diff_commit_trees(repo, old_tree, new_tree, comparison, highlighter)
}

fn commit_list_range_trees<'repo>(
    repo: &'repo Repository,
    commit_ids: &[String],
) -> Result<(Option<git2::Tree<'repo>>, git2::Tree<'repo>)> {
    if commit_ids.is_empty() {
        return Err(TuicrError::NoChanges);
    }

    let oldest_id = git2::Oid::from_str(&commit_ids[0])?;
    let oldest_commit = repo.find_commit(oldest_id)?;

    let newest_id = git2::Oid::from_str(commit_ids.last().unwrap())?;
    let newest_commit = repo.find_commit(newest_id)?;

    let old_tree = if oldest_commit.parent_count() > 0 {
        Some(oldest_commit.parent(0)?.tree()?)
    } else {
        None
    };

    Ok((old_tree, newest_commit.tree()?))
}

// Explicit revision ranges carry commit IDs for old/new endpoints,
// but libgit2 diffs require the endpoint trees.
fn tree_for_commit<'repo>(repo: &'repo Repository, commit_id: &str) -> Result<git2::Tree<'repo>> {
    let oid = git2::Oid::from_str(commit_id)?;
    Ok(repo.find_commit(oid)?.tree()?)
}

fn diff_commit_trees(
    repo: &Repository,
    old_tree: Option<git2::Tree<'_>>,
    new_tree: git2::Tree<'_>,
    comparison: WhitespaceComparison,
    highlighter: &SyntaxHighlighter,
) -> Result<Vec<DiffFile>> {
    let mut opts = diff_options(comparison);

    let diff = repo.diff_tree_to_tree(old_tree.as_ref(), Some(&new_tree), Some(&mut opts))?;
    let mut files = parse_diff(repo, diff, highlighter)?;
    enhance_with_full_file_highlight(
        &mut files,
        highlighter,
        |path| {
            old_tree
                .as_ref()
                .and_then(|tree| read_path_from_tree(repo, tree, path))
        },
        |path| read_path_from_tree(repo, &new_tree, path),
    );
    Ok(files)
}

/// Get a combined diff from the parent of the oldest commit through to the working tree.
/// This shows both committed and working tree changes in a single diff.
pub fn get_working_tree_with_commits_diff(
    repo: &Repository,
    commit_ids: &[String],
    whitespace_mode: &DiffWhitespaceMode,
    include_untracked: bool,
    highlighter: &SyntaxHighlighter,
) -> Result<Vec<DiffFile>> {
    get_working_tree_with_range_diff(
        repo,
        &ResolvedRevisionRange::from_commit_ids(commit_ids, RevisionDiffTarget::CommitList),
        whitespace_mode,
        include_untracked,
        highlighter,
    )
}

/// Like `get_working_tree_with_commits_diff`, but a range from a revision expression keeps its own
/// base.
pub fn get_working_tree_with_range_diff(
    repo: &Repository,
    revision_range: &ResolvedRevisionRange<'_>,
    whitespace_mode: &DiffWhitespaceMode,
    include_untracked: bool,
    highlighter: &SyntaxHighlighter,
) -> Result<Vec<DiffFile>> {
    materialize_diff(whitespace_mode, |comparison| {
        get_working_tree_with_commits_diff_once(
            repo,
            revision_range,
            comparison,
            include_untracked,
            highlighter,
        )
    })
}

fn get_working_tree_with_commits_diff_once(
    repo: &Repository,
    revision_range: &ResolvedRevisionRange<'_>,
    comparison: WhitespaceComparison,
    include_untracked: bool,
    highlighter: &SyntaxHighlighter,
) -> Result<Vec<DiffFile>> {
    if revision_range.commit_ids.is_empty() {
        // An empty revision range still has a meaningful working-tree diff.
        return get_working_tree_diff_once(repo, comparison, include_untracked, highlighter);
    }

    let old_tree = match &revision_range.diff_target {
        RevisionDiffTarget::CommitList => {
            commit_list_range_trees(repo, &revision_range.commit_ids)?.0
        }
        RevisionDiffTarget::Explicit { base, .. } => base
            .as_deref()
            .map(|base| tree_for_commit(repo, base))
            .transpose()?,
    };

    let mut opts = diff_options(comparison);
    opts.include_untracked(include_untracked);
    opts.show_untracked_content(include_untracked);
    opts.recurse_untracked_dirs(include_untracked);

    let diff = repo.diff_tree_to_workdir_with_index(old_tree.as_ref(), Some(&mut opts))?;
    let mut files = parse_diff(repo, diff, highlighter)?;
    enhance_with_full_file_highlight(
        &mut files,
        highlighter,
        |path| {
            old_tree
                .as_ref()
                .and_then(|tree| read_path_from_tree(repo, tree, path))
        },
        |path| read_path_from_workdir(repo, path),
    );
    Ok(files)
}

fn diff_options(comparison: WhitespaceComparison) -> DiffOptions {
    let mut opts = DiffOptions::new();
    opts.patience(true).indent_heuristic(true);
    opts.ignore_whitespace(comparison.ignores_all());
    opts
}

fn read_path_from_tree(repo: &Repository, tree: &git2::Tree, path: &Path) -> Option<String> {
    let entry = tree.get_path(path).ok()?;
    let blob = repo.find_blob(entry.id()).ok()?;
    Some(String::from_utf8_lossy(blob.content()).into_owned())
}

fn read_path_from_workdir(repo: &Repository, path: &Path) -> Option<String> {
    crate::vcs::read_workdir_file(repo.workdir()?, path)
}

fn read_path_from_index(repo: &Repository, index: &git2::Index, path: &Path) -> Option<String> {
    let entry = index.get_path(path, 0)?;
    let blob = repo.find_blob(entry.id).ok()?;
    Some(String::from_utf8_lossy(blob.content()).into_owned())
}

/// What a side of a diff holds: nothing if absent, its blob id, or for a
/// working-tree file libgit2 left unhashed (untracked, too large) the file itself
/// (a symlink's text, not its target).
fn side_identity(repo: &Repository, file: &git2::DiffFile<'_>, is_too_large: bool) -> Vec<u8> {
    if !file.exists() {
        return Vec::new();
    }
    if !file.id().is_zero() {
        return file.id().as_bytes().to_vec();
    }
    let Some(path) = repo
        .workdir()
        .zip(file.path())
        .map(|(root, path)| root.join(path))
    else {
        return Vec::new();
    };
    // Never follow the link: its target may be a FIFO or device that never ends.
    if file.mode() == git2::FileMode::Link {
        return std::fs::read_link(&path)
            .map(|target| target.to_string_lossy().into_owned().into_bytes())
            .unwrap_or_default();
    }
    if is_too_large {
        return std::fs::symlink_metadata(&path)
            .map(|metadata| crate::vcs::large_file_identity(&metadata))
            .unwrap_or_default();
    }
    git2::Oid::hash_file(git2::ObjectType::Blob, &path)
        .map(|id| id.as_bytes().to_vec())
        .unwrap_or_default()
}

fn parse_diff(
    repo: &Repository,
    mut diff: Diff<'_>,
    highlighter: &SyntaxHighlighter,
) -> Result<Vec<DiffFile>> {
    let config = repo.config()?;
    let copies = config.get_string("diff.renames").is_ok_and(|value| {
        value.eq_ignore_ascii_case("copies") || value.eq_ignore_ascii_case("copy")
    });
    let renames = copies || config.get_bool("diff.renames").unwrap_or(true);
    if renames {
        let mut find = DiffFindOptions::new();
        // Explicit flags bypass libgit2's diff.renames lookup. Preserve that policy
        // while including the untracked files already shown in working-tree reviews.
        find.renames(true).copies(copies).for_untracked(true);
        diff.find_similar(Some(&mut find))?;
    }

    let mut files: Vec<DiffFile> = Vec::new();

    // Untracked files larger than this are shown in the file list but their
    // content is not parsed — they are likely logs, dumps, or build artefacts.
    const MAX_UNTRACKED_FILE_SIZE: u64 = 10 * 1_024 * 1_024;

    for (delta_idx, delta) in diff.deltas().enumerate() {
        let status = match delta.status() {
            Delta::Added | Delta::Untracked => FileStatus::Added,
            Delta::Deleted => FileStatus::Deleted,
            Delta::Modified => FileStatus::Modified,
            Delta::Renamed => FileStatus::Renamed,
            Delta::Copied => FileStatus::Copied,
            _ => FileStatus::Modified,
        };

        let old_path = delta.old_file().path().map(PathBuf::from);
        let new_path = delta.new_file().path().map(PathBuf::from);
        let flagged_binary = |d: &git2::DiffDelta| {
            d.flags().is_binary() || d.old_file().is_binary() || d.new_file().is_binary()
        };
        let mut is_binary = flagged_binary(&delta);
        let is_too_large =
            delta.status() == Delta::Untracked && delta.new_file().size() > MAX_UNTRACKED_FILE_SIZE;

        let syntax_path = new_path.as_ref().or(old_path.as_ref()).map(|p| p.as_path());
        let hunks = if is_binary || is_too_large {
            Vec::new()
        } else {
            // The binary flag of a modified delta is only populated once the
            // patch loads the file contents, so re-check it afterwards.
            match git2::Patch::from_diff(&diff, delta_idx)? {
                Some(patch) if flagged_binary(&patch.delta()) => {
                    is_binary = true;
                    Vec::new()
                }
                Some(patch) => parse_hunks(&patch, highlighter, syntax_path)?,
                None => Vec::new(),
            }
        };

        let path_bytes = |path: &Option<PathBuf>| {
            path.as_ref()
                .map(|path| path.to_string_lossy().into_owned().into_bytes())
                .unwrap_or_default()
        };
        let mode_bytes = |file: git2::DiffFile| u32::from(file.mode()).to_be_bytes();
        // Hunks already tell text changes apart, and the identity may read
        // working-tree files: build it only for a diff without hunks.
        let content_hash = if hunks.is_empty() {
            DiffFile::compute_identity_hash(
                &hunks,
                &[
                    &side_identity(repo, &delta.old_file(), is_too_large),
                    &side_identity(repo, &delta.new_file(), is_too_large),
                    &mode_bytes(delta.old_file()),
                    &mode_bytes(delta.new_file()),
                    &path_bytes(&old_path),
                    &path_bytes(&new_path),
                ],
            )
        } else {
            DiffFile::compute_content_hash(&hunks)
        };
        files.push(DiffFile {
            old_path,
            new_path,
            status,
            hunks,
            is_binary,
            is_too_large,
            is_commit_message: false,
            content_hash,
        });
    }

    if files.is_empty() {
        return Err(TuicrError::NoChanges);
    }

    Ok(files)
}

fn parse_hunks(
    patch: &git2::Patch,
    _highlighter: &SyntaxHighlighter,
    _file_path: Option<&Path>,
) -> Result<Vec<DiffHunk>> {
    let mut hunks: Vec<DiffHunk> = Vec::new();

    {
        for hunk_idx in 0..patch.num_hunks() {
            let (hunk, _) = patch.hunk(hunk_idx)?;

            let header = String::from_utf8_lossy(hunk.header()).trim().to_string();
            let old_start = hunk.old_start();
            let old_count = hunk.old_lines();
            let new_start = hunk.new_start();
            let new_count = hunk.new_lines();

            let mut line_contents: Vec<String> = Vec::new();
            let mut line_origins: Vec<LineOrigin> = Vec::new();
            let mut line_numbers: Vec<(Option<u32>, Option<u32>)> = Vec::new();

            for line_idx in 0..patch.num_lines_in_hunk(hunk_idx)? {
                let line = patch.line_in_hunk(hunk_idx, line_idx)?;

                let origin = match line.origin() {
                    '+' => LineOrigin::Addition,
                    '-' => LineOrigin::Deletion,
                    ' ' => LineOrigin::Context,
                    // EOF-newline markers ('=', '>', '<'); the CLI parser skips these too.
                    _ => continue,
                };

                let raw = String::from_utf8_lossy(line.content());
                let content = raw.trim_end_matches(['\n', '\r']).to_string();

                line_contents.push(content);
                line_origins.push(origin);
                line_numbers.push((line.old_lineno(), line.new_lineno()));
            }

            let mut lines: Vec<DiffLine> = Vec::with_capacity(line_contents.len());
            for (idx, content) in line_contents.into_iter().enumerate() {
                let origin = line_origins[idx];
                let (old_lineno, new_lineno) = line_numbers[idx];

                lines.push(DiffLine {
                    origin,
                    raw_content: content.contains('\t').then(|| content.clone()),
                    content: tabify(&content),
                    old_lineno,
                    new_lineno,
                    highlighted_spans: None,
                    stage: None,
                });
            }

            hunks.push(DiffHunk {
                header,
                lines,
                old_start,
                old_count,
                new_start,
                new_count,
            });
        }
    }

    Ok(hunks)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::Path;

    use crate::vcs::git::{GitCliBackend, Libgit2Backend};
    use crate::vcs::traits::VcsBackend;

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

    fn alignment_diff(old: &str, new: &str) -> DiffFile {
        assert_ne!(old, new, "fixture must contain a change");
        let temp_dir = tempfile::tempdir().unwrap();
        let repo = Repository::init(temp_dir.path()).unwrap();
        create_initial_commit(&repo, "fixture.rs", old);
        fs::write(temp_dir.path().join("fixture.rs"), new).unwrap();
        let mut files = get_working_tree_diff(
            &repo,
            &DiffWhitespaceMode::Normal,
            true,
            &SyntaxHighlighter::default(),
        )
        .unwrap();
        assert_eq!(files.len(), 1);
        let file = files.remove(0);
        // Hunk alignment must preserve source coordinates used by comment anchors.
        let old_lines: Vec<_> = old.lines().collect();
        let new_lines: Vec<_> = new.lines().collect();
        for line in file.hunks.iter().flat_map(|hunk| &hunk.lines) {
            if let Some(number) = line.old_lineno {
                assert_eq!(line.content, old_lines[number as usize - 1]);
            }
            if let Some(number) = line.new_lineno {
                assert_eq!(line.content, new_lines[number as usize - 1]);
            }
        }
        file
    }

    fn changed_lines(file: &DiffFile, origin: LineOrigin) -> Vec<&str> {
        file.hunks
            .iter()
            .flat_map(|hunk| &hunk.lines)
            .filter(|line| line.origin == origin)
            .map(|line| line.content.as_str())
            .collect()
    }

    #[test]
    fn reordered_functions_keep_their_bodies_together() {
        let old = include_str!("../../../tests/fixtures/diff_alignment/reordered_functions.old.rs");
        let new = include_str!("../../../tests/fixtures/diff_alignment/reordered_functions.new.rs");
        let file = alignment_diff(old, new);
        let moved: Vec<_> = old.lines().take(6).collect();
        assert_eq!(changed_lines(&file, LineOrigin::Deletion), moved);
        assert_eq!(
            changed_lines(&file, LineOrigin::Addition),
            [
                "",
                "fn first() {",
                "    shared();",
                "    shared();",
                "    shared();",
                "}"
            ]
        );
        assert!(
            file.hunks.iter().flat_map(|hunk| &hunk.lines).any(|line| {
                line.origin == LineOrigin::Context && line.content == "fn second() {"
            })
        );
    }

    #[test]
    fn inserted_and_removed_blocks_keep_their_braces_together() {
        let old = include_str!("../../../tests/fixtures/diff_alignment/inserted_block.old.rs");
        let new = include_str!("../../../tests/fixtures/diff_alignment/inserted_block.new.rs");
        let block = [
            "    if ready {",
            "        extra();",
            "        work();",
            "    }",
        ];
        for (before, after, origin, absent) in [
            (old, new, LineOrigin::Addition, LineOrigin::Deletion),
            (new, old, LineOrigin::Deletion, LineOrigin::Addition),
        ] {
            let file = alignment_diff(before, after);
            assert_eq!(changed_lines(&file, origin), block);
            assert!(changed_lines(&file, absent).is_empty());
        }
    }

    #[test]
    fn alignment_keeps_reindentation_and_edits_visible() {
        let old = "fn run() {\n    work();\n}\n";
        let wrapped = "fn run() {\n    if ready {\n        work();\n    }\n}\n";
        for (before, after) in [(old, wrapped), (wrapped, old)] {
            let file = alignment_diff(before, after);
            assert!(!changed_lines(&file, LineOrigin::Addition).is_empty());
            assert!(!changed_lines(&file, LineOrigin::Deletion).is_empty());
        }
        let old = include_str!("../../../tests/fixtures/diff_alignment/reordered_functions.old.rs");
        let moved_and_edited =
            include_str!("../../../tests/fixtures/diff_alignment/reordered_functions.new.rs")
                .replace(
                    "fn first() {\n    shared();",
                    "fn first() {\n    changed();",
                );
        let file = alignment_diff(old, &moved_and_edited);
        assert!(changed_lines(&file, LineOrigin::Addition).contains(&"    changed();"));
        assert!(!changed_lines(&file, LineOrigin::Deletion).is_empty());
    }

    #[test]
    fn should_return_no_changes_for_clean_repo() {
        let temp_dir = tempfile::tempdir().expect("failed to create temp dir");
        let repo = Repository::init(temp_dir.path()).expect("failed to init repo");
        create_initial_commit(&repo, "file.txt", "content\n");
        let head = repo.head().unwrap().peel_to_tree().unwrap();
        let diff = repo
            .diff_tree_to_tree(Some(&head), Some(&head), None)
            .unwrap();
        let highlighter = SyntaxHighlighter::default();

        let result = parse_diff(&repo, diff, &highlighter);

        assert!(matches!(result, Err(TuicrError::NoChanges)));
    }

    #[test]
    fn empty_commit_range_still_returns_working_tree_changes() {
        let temp_dir = tempfile::tempdir().expect("failed to create temp dir");
        let repo = Repository::init(temp_dir.path()).expect("failed to init repo");
        create_initial_commit(&repo, "fixture.txt", "base\n");
        fs::write(
            temp_dir.path().join("fixture.txt"),
            "synthetic working-tree edit\n",
        )
        .expect("failed to update synthetic fixture");
        let range = crate::vcs::git::repository::resolve_revision_range(&repo, "HEAD..HEAD")
            .expect("empty synthetic commit range should resolve");
        assert!(range.commit_ids.is_empty());

        let files = get_working_tree_with_commits_diff(
            &repo,
            &range.commit_ids,
            &DiffWhitespaceMode::Normal,
            true,
            &SyntaxHighlighter::default(),
        )
        .expect("an empty commit range must still show working-tree changes");

        assert_eq!(files.len(), 1);
        assert_eq!(files[0].display_path(), Path::new("fixture.txt"));
        assert!(
            files[0].hunks[0]
                .lines
                .iter()
                .any(|line| line.content == "synthetic working-tree edit")
        );
    }

    #[test]
    fn should_expand_tabs_to_spaces_in_git_hunks() {
        let temp_dir = tempfile::tempdir().expect("failed to create temp dir");
        let repo = Repository::init(temp_dir.path()).expect("failed to init repo");

        create_initial_commit(
            &repo, "file.txt", r#"old
"#,
        );

        fs::write(
            temp_dir.path().join("file.txt"),
            r#"	new
"#,
        )
        .expect("failed to update file");

        let files = get_working_tree_diff(
            &repo,
            &DiffWhitespaceMode::Normal,
            true,
            &SyntaxHighlighter::default(),
        )
        .expect("failed to get diff");

        assert_eq!(files.len(), 1);
        let lines = &files[0].hunks[0].lines;

        assert!(
            lines.iter().any(|l| l.content == "    new"),
            "expected tab-expanded content in git diff lines"
        );
        assert!(lines.iter().all(|l| !l.content.contains('\t')));
        assert!(
            lines
                .iter()
                .any(|l| l.raw_content.as_deref() == Some("\tnew"))
        );
    }

    #[test]
    fn should_highlight_vue_script_hunk_using_full_file_context() {
        let temp_dir = tempfile::tempdir().expect("failed to create temp dir");
        let repo = Repository::init(temp_dir.path()).expect("failed to init repo");

        let initial = "<template>\n  <div>{{ msg }}</div>\n</template>\n\n<script setup>\nimport { ref } from 'vue'\nconst msg = ref('hi')\nconst other = 1\n</script>\n";
        create_initial_commit(&repo, "App.vue", initial);

        let edited = "<template>\n  <div>{{ msg }}</div>\n</template>\n\n<script setup>\nimport { ref } from 'vue'\nconst msg = ref('hello')\nconst other = 1\n</script>\n";
        fs::write(temp_dir.path().join("App.vue"), edited).expect("failed to update file");

        let files = get_working_tree_diff(
            &repo,
            &DiffWhitespaceMode::Normal,
            true,
            &SyntaxHighlighter::default(),
        )
        .expect("failed to get diff");
        assert_eq!(files.len(), 1);

        let changed_lines: Vec<_> = files[0].hunks[0]
            .lines
            .iter()
            .filter(|l| matches!(l.origin, LineOrigin::Addition | LineOrigin::Deletion))
            .collect();
        assert!(!changed_lines.is_empty(), "expected change lines in hunk");

        for line in changed_lines {
            let spans = line
                .highlighted_spans
                .as_ref()
                .unwrap_or_else(|| panic!("vue line should be highlighted: {line:?}"));
            let unique_fgs: std::collections::HashSet<_> =
                spans.iter().filter_map(|(s, _)| s.fg).collect();
            assert!(
                unique_fgs.len() >= 2,
                "vue hunk line {line:?} should have varied fg colors, got {unique_fgs:?}"
            );
        }
    }

    #[test]
    fn should_separate_staged_and_unstaged_diffs() {
        let temp_dir = tempfile::tempdir().expect("failed to create temp dir");
        let repo = Repository::init(temp_dir.path()).expect("failed to init repo");

        create_initial_commit(&repo, "file.txt", "base\n");

        fs::write(temp_dir.path().join("file.txt"), "unstaged\n").expect("failed to update file");

        let highlighter = SyntaxHighlighter::default();

        let unstaged = get_unstaged_diff(&repo, &DiffWhitespaceMode::Normal, true, &highlighter)
            .expect("unstaged diff failed");
        assert_eq!(unstaged.len(), 1);
        assert!(matches!(
            get_staged_diff(&repo, &DiffWhitespaceMode::Normal, &highlighter),
            Err(TuicrError::NoChanges)
        ));

        let mut index = repo.index().expect("failed to open index");
        index
            .add_path(Path::new("file.txt"))
            .expect("failed to add file to index");
        index.write().expect("failed to write index");

        let staged = get_staged_diff(&repo, &DiffWhitespaceMode::Normal, &highlighter)
            .expect("staged diff failed");
        assert_eq!(staged.len(), 1);
        assert!(matches!(
            get_unstaged_diff(&repo, &DiffWhitespaceMode::Normal, true, &highlighter),
            Err(TuicrError::NoChanges)
        ));
    }

    #[test]
    fn should_exclude_untracked_files_from_unstaged_diff_when_disabled() {
        let temp_dir = tempfile::tempdir().expect("failed to create temp dir");
        let repo = Repository::init(temp_dir.path()).expect("failed to init repo");

        create_initial_commit(&repo, "file.txt", "base\n");
        fs::write(temp_dir.path().join("file.txt"), "changed\n")
            .expect("failed to update tracked file");
        fs::write(temp_dir.path().join("untracked.txt"), "new\n")
            .expect("failed to write untracked file");

        let highlighter = SyntaxHighlighter::default();

        // Untracked files are excluded when include_untracked is false; the
        // tracked modification still surfaces.
        let unstaged = get_unstaged_diff(&repo, &DiffWhitespaceMode::Normal, false, &highlighter)
            .expect("unstaged diff failed");
        assert_eq!(unstaged.len(), 1);
        assert_eq!(unstaged[0].display_path(), Path::new("file.txt"));

        // The default keeps surfacing untracked files as additions.
        let unstaged = get_unstaged_diff(&repo, &DiffWhitespaceMode::Normal, true, &highlighter)
            .expect("unstaged diff failed");
        assert_eq!(unstaged.len(), 2);
    }

    #[test]
    fn should_report_no_changes_for_untracked_only_repo_when_untracked_disabled() {
        let temp_dir = tempfile::tempdir().expect("failed to create temp dir");
        let repo = Repository::init(temp_dir.path()).expect("failed to init repo");

        create_initial_commit(&repo, "file.txt", "base\n");
        fs::write(temp_dir.path().join("untracked.txt"), "new\n")
            .expect("failed to write untracked file");

        let highlighter = SyntaxHighlighter::default();

        assert!(matches!(
            get_unstaged_diff(&repo, &DiffWhitespaceMode::Normal, false, &highlighter),
            Err(TuicrError::NoChanges)
        ));
        assert!(matches!(
            get_working_tree_diff(&repo, &DiffWhitespaceMode::Normal, false, &highlighter),
            Err(TuicrError::NoChanges)
        ));
    }

    #[test]
    fn should_list_changed_paths_without_untracked_when_disabled() {
        let temp_dir = tempfile::tempdir().expect("failed to create temp dir");
        let repo = Repository::init(temp_dir.path()).expect("failed to init repo");

        create_initial_commit(&repo, "file.txt", "base\n");
        fs::write(temp_dir.path().join("file.txt"), "changed\n")
            .expect("failed to update tracked file");
        fs::write(temp_dir.path().join("untracked.txt"), "new\n")
            .expect("failed to write untracked file");

        let paths = list_changed_paths(&repo, ChangeKind::Unstaged, false)
            .expect("failed to list changed paths");
        assert_eq!(paths, vec![PathBuf::from("file.txt")]);

        let paths = list_changed_paths(&repo, ChangeKind::Unstaged, true)
            .expect("failed to list changed paths");
        assert_eq!(paths.len(), 2);
    }

    #[test]
    fn should_surface_staged_files_on_unborn_head() {
        // given a freshly initialised repo with a staged file but no commits
        // (the "naked clone" / `git init` state — HEAD is unborn)
        let temp_dir = tempfile::tempdir().expect("failed to create temp dir");
        let repo = Repository::init(temp_dir.path()).expect("failed to init repo");
        fs::write(temp_dir.path().join("file.txt"), "hello\n").expect("write file");
        let mut index = repo.index().expect("open index");
        index.add_path(Path::new("file.txt")).expect("stage file");
        index.write().expect("write index");

        // when
        let files = get_working_tree_diff(
            &repo,
            &DiffWhitespaceMode::Normal,
            true,
            &SyntaxHighlighter::default(),
        )
        .expect("unborn HEAD should produce a diff against an empty tree");

        // then the staged file shows up as an addition rather than crashing
        // with `reference 'refs/heads/main' not found`
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].display_path(), Path::new("file.txt"));
        assert!(matches!(files[0].status, FileStatus::Added));
    }

    #[test]
    fn should_surface_noop_file_when_whitespace_only_diff_is_empty() {
        let temp_dir = tempfile::tempdir().expect("failed to create temp dir");
        let repo = Repository::init(temp_dir.path()).expect("failed to init repo");

        create_initial_commit(&repo, "file.txt", "alpha\nbeta\n");
        fs::write(temp_dir.path().join("file.txt"), " alpha \n beta\n")
            .expect("failed to update file");

        let files = get_working_tree_diff(
            &repo,
            &DiffWhitespaceMode::IgnoreAll,
            true,
            &SyntaxHighlighter::default(),
        )
        .expect("whitespace-only edit may surface as a no-op diff file");
        assert_eq!(files.len(), 1);
        assert!(files[0].hunks.is_empty());

        fs::write(temp_dir.path().join("file.txt"), " alpha \ngamma\n")
            .expect("failed to update file");

        let files = get_working_tree_diff(
            &repo,
            &DiffWhitespaceMode::IgnoreAll,
            true,
            &SyntaxHighlighter::default(),
        )
        .expect("non-whitespace edit should still produce a diff");
        assert_eq!(files.len(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn should_keep_mode_only_changes_when_ignoring_whitespace() {
        use std::os::unix::fs::PermissionsExt;

        let temp_dir = tempfile::tempdir().expect("failed to create temp dir");
        let repo = Repository::init(temp_dir.path()).expect("failed to init repo");
        create_initial_commit(&repo, "file.txt", "alpha\n");

        let path = temp_dir.path().join("file.txt");
        let mut permissions = fs::metadata(&path)
            .expect("failed to stat file")
            .permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(path, permissions).expect("failed to update mode");

        let files = get_working_tree_diff(
            &repo,
            &DiffWhitespaceMode::IgnoreAll,
            true,
            &SyntaxHighlighter::default(),
        )
        .expect("mode-only edit should still produce a diff");
        assert_eq!(files.len(), 1);
        assert!(files[0].hunks.is_empty());
    }

    /// Temporary git repo for the plain against highlighted test below.
    /// `create_initial_commit` above adds one commit to an already-open
    /// `Repository`. This builds the whole repo instead, so both the libgit2 and
    /// Git CLI backends can open it from its path.
    struct TempRepo {
        dir: tempfile::TempDir,
    }

    impl TempRepo {
        /// Creates a git repo with each `(path, content)` pair committed once
        /// with empty content, then rewritten to `content` as an unstaged
        /// change. Starts from a real commit rather than an unborn HEAD, which
        /// keeps both backends on their ordinary "diff against HEAD" path.
        fn with_changes(files: &[(&str, &str)]) -> Self {
            let dir = tempfile::tempdir().expect("failed to create temp dir");
            run_git(dir.path(), &["init"]);
            run_git(dir.path(), &["config", "user.name", "Tuicr Test"]);
            run_git(dir.path(), &["config", "user.email", "tuicr@example.com"]);
            for (path, _) in files {
                fs::write(dir.path().join(path), "")
                    .unwrap_or_else(|e| panic!("failed to write {path}: {e}"));
            }
            run_git(dir.path(), &["add", "-A"]);
            run_git(dir.path(), &["commit", "-m", "base"]);
            for (path, content) in files {
                fs::write(dir.path().join(path), content)
                    .unwrap_or_else(|e| panic!("failed to update {path}: {e}"));
            }
            Self { dir }
        }

        fn path(&self) -> &Path {
            self.dir.path()
        }
    }

    fn run_git(dir: &Path, args: &[&str]) {
        let output = std::process::Command::new("git")
            .args([
                "-c",
                "commit.gpgsign=false",
                "-c",
                "init.defaultRefFormat=files",
            ])
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap_or_else(|e| panic!("failed to run git {args:?}: {e}"));
        assert!(
            output.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    /// Compares two parses of the same working tree on the fields the diff-watch
    /// gate (`App::fetch_changed_diff_files`) keys on: path, status, binary and
    /// too-large flags, and content hash. Sorted so the comparison does not depend
    /// on backend return order.
    fn assert_files_match(highlighted: &[DiffFile], plain: &[DiffFile], context: &str) {
        // Two empty parses match, so the comparison below passes if the fixture
        // stops producing a diff.
        assert_eq!(
            highlighted.len(),
            2,
            "{context}: fixture should produce both changed files"
        );

        assert_eq!(
            highlighted.len(),
            plain.len(),
            "{context}: file count differs between highlighted and plain parses"
        );

        let key = |f: &DiffFile| {
            (
                f.display_path().clone(),
                f.status.as_char(),
                f.is_binary,
                f.is_too_large,
                f.content_hash,
            )
        };
        let mut highlighted_keys: Vec<_> = highlighted.iter().map(key).collect();
        let mut plain_keys: Vec<_> = plain.iter().map(key).collect();
        highlighted_keys.sort();
        plain_keys.sort();

        assert_eq!(
            highlighted_keys, plain_keys,
            "{context}: plain and highlighted parses must match"
        );
    }

    /// The gate in `App::fetch_changed_diff_files` (`src/app/diff_load.rs`) is sound
    /// only because parsing without a syntax set produces the same per-file result as
    /// parsing with one. Highlighting assigns spans; `content_hash` comes from line
    /// text at parse time. If that stops being true the watcher breaks silently, so
    /// pin it here.
    ///
    /// The `.vue` file is deliberate. Extensions accepted by
    /// `needs_full_file_highlight` are the only ones where highlighting does extra
    /// work after parsing, via `enhance_with_full_file_highlight`. Without one, the
    /// test never exercises the path most likely to break the equality.
    ///
    /// Runs against both Git backends: `content_hash` is computed separately from
    /// styling at each backend's own parse site, so the equality is a property of
    /// each backend, not a shared guarantee. Mercurial and Jujutsu are out of scope.
    /// Exercising them needs those CLIs installed, which this test suite does not
    /// assume.
    #[test]
    fn should_match_plain_and_highlighted_parses_for_both_git_backends() {
        let repo = TempRepo::with_changes(&[
            ("a.rs", "fn main() { let x = 1; }\n"),
            ("b.vue", "<template><div>{{ x }}</div></template>\n"),
        ]);

        let backends: Vec<(&str, Box<dyn VcsBackend>)> = vec![
            (
                "libgit2",
                Box::new(
                    Libgit2Backend::discover_from(repo.path(), DiffWhitespaceMode::Normal, true)
                        .expect("failed to open libgit2 backend"),
                ),
            ),
            (
                "git cli",
                Box::new(
                    GitCliBackend::discover_from(repo.path(), DiffWhitespaceMode::Normal, true)
                        .expect("failed to open git cli backend"),
                ),
            ),
        ];

        for (label, backend) in backends {
            let highlighted = backend
                .get_working_tree_diff(&SyntaxHighlighter::default())
                .unwrap_or_else(|e| panic!("{label}: highlighted fetch failed: {e}"));
            let plain = backend
                .get_working_tree_diff(&SyntaxHighlighter::plain())
                .unwrap_or_else(|e| panic!("{label}: plain fetch failed: {e}"));

            assert_files_match(&highlighted, &plain, label);
        }
    }

    fn file_named<'a>(files: &'a [DiffFile], path: &str) -> Option<&'a DiffFile> {
        files
            .iter()
            .find(|file| file.display_path() == Path::new(path))
    }

    fn assert_ignored_whitespace(files: &[DiffFile], path: &str, context: &str) {
        match file_named(files, path) {
            None => {}
            Some(file) => assert!(
                file.hunks.is_empty(),
                "{context}: {path} should omit whitespace hunks"
            ),
        }
    }

    fn assert_has_hunks(files: &[DiffFile], path: &str, context: &str) {
        let file = file_named(files, path)
            .unwrap_or_else(|| panic!("{context}: expected {path} to remain visible"));
        assert!(
            !file.hunks.is_empty(),
            "{context}: {path} should retain hunks"
        );
    }

    fn assert_visible(files: &[DiffFile], path: &str, context: &str) {
        assert!(
            file_named(files, path).is_some(),
            "{context}: expected {path} to remain visible, got {:?}",
            files
                .iter()
                .map(|file| file.display_path().display().to_string())
                .collect::<Vec<_>>()
        );
    }

    fn auto_mode() -> DiffWhitespaceMode {
        DiffWhitespaceMode::Auto(crate::vcs::WhitespaceAutoPolicy::builtin())
    }

    fn auto_with_overrides() -> DiffWhitespaceMode {
        DiffWhitespaceMode::Auto(crate::vcs::WhitespaceAutoPolicy::with_overrides([
            ("rs".into(), false),
            ("custom".into(), true),
        ]))
    }

    fn setup_mixed_whitespace_git_repo() -> (tempfile::TempDir, Vec<String>) {
        let dir = tempfile::tempdir().expect("failed to create temp dir");
        let root = dir.path();
        run_git(root, &["init"]);
        run_git(root, &["config", "user.name", "Tuicr Test"]);
        run_git(root, &["config", "user.email", "tuicr@example.com"]);
        fs::write(root.join("data.json"), "{\"a\":1}\n").unwrap();
        fs::write(root.join("lib.rs"), "fn x(){}\n").unwrap();
        fs::write(root.join("app.py"), "x = 1\n").unwrap();
        fs::write(root.join("cfg.yaml"), "a: 1\n").unwrap();
        fs::write(root.join("keep.txt"), "hello\n").unwrap();
        fs::write(root.join("gone.txt"), "bye\n").unwrap();
        fs::write(root.join("renamed.txt"), "same\n").unwrap();
        fs::write(root.join("mode.txt"), "alpha\n").unwrap();
        fs::write(root.join("extra.custom"), "foo\n").unwrap();
        fs::write(root.join("binary.bin"), [0, 1, 2, 3]).unwrap();
        run_git(root, &["add", "-A"]);
        run_git(root, &["commit", "-m", "base"]);
        let first = run_git_rev_parse(root);

        fs::write(root.join("keep.txt"), "hello\nrange\n").unwrap();
        run_git(root, &["add", "keep.txt"]);
        run_git(root, &["commit", "-m", "subset"]);
        let second = run_git_rev_parse(root);

        fs::write(root.join("data.json"), "{ \"a\" : 1 }\n").unwrap();
        fs::write(root.join("lib.rs"), "fn x(){ }\n").unwrap();
        fs::write(root.join("app.py"), "x =  1\n").unwrap();
        fs::write(root.join("cfg.yaml"), "a:  1\n").unwrap();
        fs::write(root.join("extra.custom"), " foo \n").unwrap();
        fs::write(root.join("keep.txt"), "hello\nrange\nworld\n").unwrap();
        fs::remove_file(root.join("gone.txt")).unwrap();
        fs::write(root.join("added.txt"), "new\n").unwrap();
        run_git(root, &["add", "added.txt"]);
        run_git(root, &["mv", "renamed.txt", "renamed-new.txt"]);
        fs::write(root.join("binary.bin"), [0, 1, 9, 3]).unwrap();
        fs::write(root.join("untracked.json"), "{ }\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let path = root.join("mode.txt");
            let mut permissions = fs::metadata(&path).unwrap().permissions();
            permissions.set_mode(0o755);
            fs::set_permissions(path, permissions).unwrap();
        }

        (dir, vec![first, second])
    }

    fn run_git_rev_parse(dir: &Path) -> String {
        let output = std::process::Command::new("git")
            .args([
                "-c",
                "commit.gpgsign=false",
                "-c",
                "init.defaultRefFormat=files",
                "rev-parse",
                "HEAD",
            ])
            .current_dir(dir)
            .output()
            .expect("failed to run git rev-parse");
        assert!(output.status.success());
        String::from_utf8(output.stdout).unwrap().trim().to_string()
    }

    fn mixed_backends(
        path: &Path,
        mode: DiffWhitespaceMode,
    ) -> Vec<(&'static str, Box<dyn VcsBackend>)> {
        vec![
            (
                "libgit2",
                Box::new(
                    Libgit2Backend::discover_from(path, mode.clone(), true)
                        .expect("failed to open libgit2 backend"),
                ),
            ),
            (
                "git cli",
                Box::new(
                    GitCliBackend::discover_from(path, mode, true)
                        .expect("failed to open git cli backend"),
                ),
            ),
        ]
    }

    fn assert_auto_working_tree(files: &[DiffFile], context: &str) {
        assert_ignored_whitespace(files, "data.json", context);
        assert_ignored_whitespace(files, "lib.rs", context);
        assert_has_hunks(files, "app.py", context);
        assert_has_hunks(files, "cfg.yaml", context);
        assert_has_hunks(files, "keep.txt", context);
        assert_visible(files, "gone.txt", context);
        assert_visible(files, "added.txt", context);
        assert_visible(files, "binary.bin", context);
        assert_visible(files, "untracked.json", context);
        assert!(
            file_named(files, "renamed-new.txt").is_some()
                || file_named(files, "renamed.txt").is_some(),
            "{context}: rename-only change should remain visible"
        );
        #[cfg(unix)]
        assert_visible(files, "mode.txt", context);
    }

    #[test]
    fn auto_whitespace_selects_per_extension_for_both_git_backends() {
        let (repo, _ids) = setup_mixed_whitespace_git_repo();
        let highlighter = SyntaxHighlighter::default();

        for (label, backend) in mixed_backends(repo.path(), auto_mode()) {
            let files = backend
                .get_working_tree_diff(&highlighter)
                .unwrap_or_else(|e| panic!("{label}: auto working tree failed: {e}"));
            assert_auto_working_tree(&files, label);
            assert_has_hunks(&files, "extra.custom", label);
        }

        for (label, backend) in mixed_backends(repo.path(), DiffWhitespaceMode::IgnoreAll) {
            let files = backend
                .get_working_tree_diff(&highlighter)
                .unwrap_or_else(|e| panic!("{label}: ignore-all working tree failed: {e}"));
            assert_ignored_whitespace(&files, "data.json", label);
            assert_ignored_whitespace(&files, "app.py", label);
            assert_ignored_whitespace(&files, "cfg.yaml", label);
            assert_has_hunks(&files, "keep.txt", label);
        }

        for (label, backend) in mixed_backends(repo.path(), DiffWhitespaceMode::Normal) {
            let files = backend
                .get_working_tree_diff(&highlighter)
                .unwrap_or_else(|e| panic!("{label}: normal working tree failed: {e}"));
            assert_has_hunks(&files, "data.json", label);
            assert_has_hunks(&files, "lib.rs", label);
            assert_has_hunks(&files, "app.py", label);
        }

        for (label, backend) in mixed_backends(repo.path(), auto_with_overrides()) {
            let files = backend
                .get_working_tree_diff(&highlighter)
                .unwrap_or_else(|e| panic!("{label}: override working tree failed: {e}"));
            assert_ignored_whitespace(&files, "data.json", label);
            assert_has_hunks(&files, "lib.rs", label);
            assert_ignored_whitespace(&files, "extra.custom", label);
            assert_has_hunks(&files, "app.py", label);
        }
    }

    #[test]
    fn auto_whitespace_covers_git_diff_endpoints() {
        let (repo, ids) = setup_mixed_whitespace_git_repo();
        let highlighter = SyntaxHighlighter::default();
        let range = ResolvedRevisionRange::from_owned_commit_ids(
            vec![ids[1].clone()],
            crate::vcs::RevisionDiffTarget::CommitList,
        );

        for (label, backend) in mixed_backends(repo.path(), auto_mode()) {
            let staged = backend
                .get_staged_diff(&highlighter)
                .unwrap_or_else(|e| panic!("{label}: staged failed: {e}"));
            assert_visible(&staged, "added.txt", &format!("{label} staged"));

            let unstaged = backend
                .get_unstaged_diff(&highlighter)
                .unwrap_or_else(|e| panic!("{label}: unstaged failed: {e}"));
            assert_ignored_whitespace(&unstaged, "data.json", &format!("{label} unstaged"));
            assert_has_hunks(&unstaged, "app.py", &format!("{label} unstaged"));

            let range_files = backend
                .get_commit_range_diff(&range, &highlighter)
                .unwrap_or_else(|e| panic!("{label}: commit range failed: {e}"));
            assert_has_hunks(&range_files, "keep.txt", &format!("{label} range"));

            let combined = backend
                .get_working_tree_with_commits_diff(&[ids[1].clone()], &highlighter)
                .unwrap_or_else(|e| panic!("{label}: combined failed: {e}"));
            assert_ignored_whitespace(&combined, "data.json", &format!("{label} combined"));
            assert_has_hunks(&combined, "keep.txt", &format!("{label} combined"));
        }
    }

    #[test]
    fn auto_whitespace_surfaces_unborn_head_and_strict_subset() {
        let temp_dir = tempfile::tempdir().expect("failed to create temp dir");
        let repo = Repository::init(temp_dir.path()).expect("failed to init repo");
        fs::write(temp_dir.path().join("data.json"), "{ \"a\" : 1 }\n").unwrap();
        fs::write(temp_dir.path().join("app.py"), "x =  1\n").unwrap();
        let mut index = repo.index().expect("open index");
        index.add_path(Path::new("data.json")).unwrap();
        index.add_path(Path::new("app.py")).unwrap();
        index.write().unwrap();

        let files = get_working_tree_diff(&repo, &auto_mode(), true, &SyntaxHighlighter::default())
            .expect("unborn HEAD auto diff");
        assert_visible(&files, "data.json", "unborn");
        assert_visible(&files, "app.py", "unborn");

        let staged = get_staged_diff(&repo, &auto_mode(), &SyntaxHighlighter::default())
            .expect("unborn staged auto diff");
        assert_visible(&staged, "data.json", "unborn staged");

        let (repo, ids) = setup_mixed_whitespace_git_repo();
        let subset = ResolvedRevisionRange::from_owned_commit_ids(
            vec![ids[1].clone()],
            crate::vcs::RevisionDiffTarget::CommitList,
        );
        for (label, backend) in mixed_backends(repo.path(), auto_mode()) {
            let files = backend
                .get_commit_range_diff(&subset, &SyntaxHighlighter::default())
                .unwrap_or_else(|e| panic!("{label}: subset failed: {e}"));
            assert_eq!(
                files.len(),
                1,
                "{label}: strict subset should only include keep.txt"
            );
            assert_has_hunks(&files, "keep.txt", &format!("{label} subset"));
        }
    }

    /// Binary diffs have no hunks, so the content hash must come from what
    /// the change is: two commits changing the same binary file differently
    /// must not share a hash, or a review mark on one covers the other.
    #[test]
    fn should_tell_apart_two_changes_to_the_same_binary_file() {
        let dir = tempfile::tempdir().unwrap();
        git_init_commit(dir.path(), &[("img.bin", b"\0one")]);
        let mut ids = Vec::new();
        for content in [b"\0two", b"\0six"] {
            fs::write(dir.path().join("img.bin"), content).unwrap();
            run_git(dir.path(), &["commit", "-qam", "change"]);
            ids.push(run_git_rev_parse(dir.path()));
        }
        for (label, files) in single_commit_diffs(dir.path(), &ids) {
            assert!(files[0].is_binary, "{label}: img.bin should be binary");
            assert_ne!(
                files[0].content_hash, files[1].content_hash,
                "{label}: binary changes share a hash"
            );
        }
    }

    /// `chmod +x` then `chmod -x`: same blob and path on both sides, only
    /// the modes swap.
    #[test]
    fn should_tell_apart_two_mode_changes_of_the_same_file() {
        let dir = tempfile::tempdir().unwrap();
        git_init_commit(dir.path(), &[("run.sh", b"echo hi\n")]);
        let mut ids = Vec::new();
        for chmod in ["--chmod=+x", "--chmod=-x"] {
            run_git(dir.path(), &["update-index", chmod, "run.sh"]);
            run_git(dir.path(), &["commit", "-qm", "chmod"]);
            ids.push(run_git_rev_parse(dir.path()));
        }
        for (label, files) in single_commit_diffs(dir.path(), &ids) {
            assert!(
                files[0].hunks.is_empty(),
                "{label}: a mode change has no hunk"
            );
            assert_ne!(
                files[0].content_hash, files[1].content_hash,
                "{label}: mode changes share a hash"
            );
        }
    }

    /// An untracked file has no blob id, so two versions of an untracked
    /// binary or too-large file must still hash differently.
    #[test]
    fn should_tell_apart_two_versions_of_an_untracked_hunkless_file() {
        let dir = tempfile::tempdir().unwrap();
        git_init_commit(dir.path(), &[("keep.txt", b"keep\n")]);
        let large = |extra: usize| vec![b'x'; 10 * 1024 * 1024 + extra];
        let cases: [(&str, [Vec<u8>; 2]); 2] = [
            ("new.bin", [b"\0two".to_vec(), b"\0six".to_vec()]),
            ("huge.log", [large(1), large(2)]),
        ];
        for (label, backend) in mixed_backends(dir.path(), auto_mode()) {
            for (name, versions) in &cases {
                let hashes: Vec<_> = versions
                    .iter()
                    .map(|content| {
                        fs::write(dir.path().join(name), content).unwrap();
                        let files = backend
                            .get_working_tree_diff(&SyntaxHighlighter::default())
                            .unwrap_or_else(|e| panic!("{label}: diff failed: {e}"));
                        let file = files
                            .iter()
                            .find(|file| file.display_path() == Path::new(name))
                            .unwrap_or_else(|| panic!("{label}: {name} not listed"));
                        assert!(file.hunks.is_empty(), "{label}: {name} has no hunk");
                        file.content_hash
                    })
                    .collect();
                assert_ne!(
                    hashes[0], hashes[1],
                    "{label}: {name} versions share a hash"
                );
                fs::remove_file(dir.path().join(name)).unwrap();
            }
        }
    }

    /// For each backend, the first file of each commit's own diff.
    fn single_commit_diffs(dir: &Path, ids: &[String]) -> Vec<(&'static str, Vec<DiffFile>)> {
        mixed_backends(dir, auto_mode())
            .into_iter()
            .map(|(label, backend)| {
                let files = ids
                    .iter()
                    .map(|id| {
                        let range = ResolvedRevisionRange::from_owned_commit_ids(
                            vec![id.clone()],
                            crate::vcs::RevisionDiffTarget::CommitList,
                        );
                        backend
                            .get_commit_range_diff(&range, &SyntaxHighlighter::default())
                            .unwrap_or_else(|e| panic!("{label}: diff failed: {e}"))
                            .remove(0)
                    })
                    .collect();
                (label, files)
            })
            .collect()
    }

    /// After `git rm --cached`, libgit2 still names the deleted side's path,
    /// but the working-tree file there is not part of the deletion.
    #[test]
    fn should_not_hash_the_working_tree_file_for_the_absent_side_of_a_deletion() {
        let dir = tempfile::tempdir().unwrap();
        git_init_commit(dir.path(), &[("img.bin", b"\0one")]);
        run_git(dir.path(), &["rm", "-q", "--cached", "img.bin"]);
        for (label, backend) in mixed_backends(dir.path(), auto_mode()) {
            let deletion_hashes: Vec<_> = [b"\0two", b"\0six"]
                .iter()
                .map(|content| {
                    fs::write(dir.path().join("img.bin"), content).unwrap();
                    let files = backend
                        .get_staged_diff(&SyntaxHighlighter::default())
                        .unwrap_or_else(|e| panic!("{label}: diff failed: {e}"));
                    let file = files
                        .iter()
                        .find(|file| file.status == FileStatus::Deleted)
                        .unwrap_or_else(|| panic!("{label}: img.bin deletion not listed"));
                    file.content_hash
                })
                .collect();
            assert_eq!(
                deletion_hashes[0], deletion_hashes[1],
                "{label}: the deletion hash follows the working-tree file"
            );
        }
    }

    /// A symlink side is its link text, as Git stores it, not its target.
    #[cfg(unix)]
    #[test]
    fn should_hash_the_link_text_of_an_unhashed_symlink_side() {
        let dir = tempfile::tempdir().unwrap();
        git_init_commit(dir.path(), &[("keep.txt", b"keep\n")]);
        for target in ["a.txt", "b.txt"] {
            fs::write(dir.path().join(target), "same\n").unwrap();
        }
        let identities: Vec<_> = ["a.txt", "b.txt"]
            .into_iter()
            .map(|target| untracked_symlink_identity(dir.path(), target))
            .collect();
        assert_ne!(
            identities[0], identities[1],
            "symlinks to the same content share an identity"
        );
    }

    #[cfg(unix)]
    #[test]
    fn should_not_open_the_target_of_an_unhashed_symlink_side() {
        let dir = tempfile::tempdir().unwrap();
        git_init_commit(dir.path(), &[("keep.txt", b"keep\n")]);
        let status = std::process::Command::new("mkfifo")
            .arg(dir.path().join("fifo"))
            .status()
            .unwrap();
        assert!(status.success());
        let root = dir.path().to_path_buf();
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = sender.send(untracked_symlink_identity(&root, "fifo"));
        });
        let identity = receiver
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("hashing a symlink to a FIFO blocked on the FIFO");
        assert_eq!(identity, b"fifo");
    }

    /// `side_identity` of an untracked `link` to `target`, before any patch
    /// loads it and fills in its blob id.
    #[cfg(unix)]
    fn untracked_symlink_identity(root: &Path, target: &str) -> Vec<u8> {
        let link = root.join("link");
        let _ = fs::remove_file(&link);
        std::os::unix::fs::symlink(target, &link).unwrap();
        let repo = Repository::open(root).unwrap();
        let mut opts = DiffOptions::new();
        opts.include_untracked(true);
        let diff = repo.diff_index_to_workdir(None, Some(&mut opts)).unwrap();
        let delta = diff
            .deltas()
            .find(|delta| delta.new_file().path() == Some(Path::new("link")))
            .expect("link not listed");
        let file = delta.new_file();
        assert_eq!(file.mode(), git2::FileMode::Link);
        assert!(file.id().is_zero(), "libgit2 already hashed the link");
        side_identity(&repo, &file, false)
    }

    fn git_init_commit(dir: &Path, files: &[(&str, &[u8])]) {
        run_git(dir, &["init", "-q"]);
        run_git(dir, &["config", "user.email", "t@example.com"]);
        run_git(dir, &["config", "user.name", "T"]);
        for (name, content) in files {
            fs::write(dir.join(name), content).unwrap();
        }
        run_git(dir, &["add", "."]);
        run_git(dir, &["commit", "-q", "-m", "init"]);
    }

    #[test]
    fn should_see_externally_staged_files_and_keep_them_when_staging() {
        let dir = tempfile::tempdir().unwrap();
        git_init_commit(dir.path(), &[("a.txt", b"a\n"), ("b.txt", b"b\n")]);
        let backend =
            Libgit2Backend::discover_from(dir.path(), DiffWhitespaceMode::Normal, true).unwrap();
        fs::write(dir.path().join("a.txt"), "a2\n").unwrap();
        fs::write(dir.path().join("b.txt"), "b2\n").unwrap();
        let hl = SyntaxHighlighter::default();
        backend.get_unstaged_diff(&hl).unwrap();

        run_git(dir.path(), &["add", "b.txt"]);

        let staged = backend.get_staged_diff(&hl).unwrap();
        assert_eq!(staged.len(), 1);
        backend.stage_file(Path::new("a.txt")).unwrap();
        let out = std::process::Command::new("git")
            .args(["diff", "--cached", "--name-only"])
            .current_dir(dir.path())
            .output()
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout), "a.txt\nb.txt\n");
    }

    #[test]
    fn should_match_cli_for_files_without_trailing_newline() {
        let dir = tempfile::tempdir().unwrap();
        git_init_commit(
            dir.path(),
            &[
                ("both.txt", b"a\nb"),
                ("gain.txt", b"x"),
                ("lose.txt", b"y\n"),
            ],
        );
        fs::write(dir.path().join("both.txt"), "a\nc").unwrap();
        fs::write(dir.path().join("gain.txt"), "x\n").unwrap();
        fs::write(dir.path().join("lose.txt"), "y").unwrap();
        fs::write(dir.path().join("new.txt"), "n").unwrap();
        run_git(dir.path(), &["add", "new.txt"]);

        let mut results = Vec::new();
        for (label, backend) in mixed_backends(dir.path(), DiffWhitespaceMode::Normal) {
            let mut files = backend
                .get_working_tree_diff(&SyntaxHighlighter::default())
                .unwrap();
            files.sort_by_key(|f| f.display_path().to_path_buf());
            results.push((label, files));
        }
        let (_, lg) = &results[0];
        let (_, cli) = &results[1];
        assert_eq!(lg.len(), cli.len());
        for (a, b) in lg.iter().zip(cli) {
            assert_eq!(a.hunks.len(), b.hunks.len(), "{:?}", a.display_path());
            for (ha, hb) in a.hunks.iter().zip(&b.hunks) {
                let sig = |h: &DiffHunk| {
                    h.lines
                        .iter()
                        .map(|l| (l.origin, l.content.clone(), l.old_lineno, l.new_lineno))
                        .collect::<Vec<_>>()
                };
                assert_eq!(sig(ha), sig(hb), "{:?}", a.display_path());
            }
            assert_eq!(a.content_hash, b.content_hash, "{:?}", a.display_path());
        }
    }

    #[test]
    fn should_flag_modified_binary_files_in_libgit2() {
        let dir = tempfile::tempdir().unwrap();
        git_init_commit(dir.path(), &[("img.bin", &[0, 1, 2, 3])]);
        fs::write(dir.path().join("img.bin"), [0, 1, 9, 3]).unwrap();
        let backend =
            Libgit2Backend::discover_from(dir.path(), DiffWhitespaceMode::Normal, true).unwrap();

        let files = backend
            .get_working_tree_diff(&SyntaxHighlighter::default())
            .unwrap();

        assert!(files[0].is_binary);
        assert!(files[0].hunks.is_empty());
    }
}
