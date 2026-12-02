//! Stage or unstage parts of one file through the Git index.
//!
//! tuicr's hunks come from whatever diff the review shows (index→worktree,
//! HEAD→index or HEAD→worktree), so they cannot be applied to the index
//! as they are. Instead this module asks Git for a fresh zero-context diff of
//! the side being changed, keeps the Git hunks that overlap the selected
//! review hunks, and applies only those with `git apply --cached`:
//!
//! - staging reads `git diff` (index→worktree) and matches on the worktree
//!   side, which is the new side of every review that includes the worktree;
//! - unstaging reads `git diff --cached` (HEAD→index), matches on the HEAD
//!   side, which is the old side of staged and working-tree reviews, and
//!   applies the selected hunks inverted.
//!
//! Patches are built and applied as bytes, so file content in any encoding
//! survives. New, deleted, binary and submodule changes have no line hunks to
//! split; any selection on those stages or unstages the whole file.

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use crate::error::{Result, TuicrError};
use crate::vcs::traits::{HunkDirection, HunkOutcome, HunkSpan};

/// Stage or unstage the changes of `path` that overlap `spans`.
///
/// `old_path` is the pre-rename path of a renamed file; a whole-file
/// fallback stages or unstages it together with `path`.
pub fn apply_hunk_selection(
    workdir: &Path,
    path: &Path,
    old_path: Option<&Path>,
    spans: &[HunkSpan],
    direction: HunkDirection,
) -> Result<HunkOutcome> {
    if spans.is_empty() {
        return Ok(HunkOutcome::Nothing);
    }
    let diff = read_side_diff(workdir, path, direction)?;
    if diff.is_empty() {
        return match direction {
            // An untracked file, or one renamed only in the worktree, has no
            // index→worktree diff yet: adding it is the only way to stage it.
            HunkDirection::Stage if is_untracked(workdir, path)? => {
                whole_file(workdir, path, old_path, direction)
            }
            _ => Ok(HunkOutcome::Nothing),
        };
    }

    let parsed = parse_zero_context_diff(&diff)?;
    if parsed.needs_whole_file {
        return whole_file(workdir, path, old_path, direction);
    }

    let selected: Vec<&GitHunk> = parsed
        .hunks
        .iter()
        .filter(|hunk| {
            let side = match direction {
                HunkDirection::Stage => hunk.new_span(),
                HunkDirection::Unstage => hunk.old_span(),
            };
            spans.iter().any(|span| span.overlaps(&side))
        })
        .collect();
    if selected.is_empty() {
        return Ok(HunkOutcome::Nothing);
    }

    let hunks: Vec<GitHunk> = match direction {
        HunkDirection::Stage => selected.into_iter().cloned().collect(),
        HunkDirection::Unstage => selected.into_iter().map(GitHunk::inverted).collect(),
    };
    let patch = build_patch(path, &hunks);
    apply_to_index(workdir, &patch)?;
    Ok(HunkOutcome::Hunks(hunks.len()))
}

/// Git's global option that stops treating the paths below it as globs. Without
/// it a file named `a[1].txt` also matches `a1.txt`, so the hunk of one file
/// would be read from, and applied to, another.
const LITERAL_PATHS: &str = "--literal-pathspecs";

fn read_side_diff(workdir: &Path, path: &Path, direction: HunkDirection) -> Result<Vec<u8>> {
    let mut args: Vec<&std::ffi::OsStr> = [
        "-c",
        "core.quotepath=false",
        LITERAL_PATHS,
        "diff",
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
        "--no-renames",
        "--ignore-submodules=none",
        "-U0",
    ]
    .iter()
    .map(std::ffi::OsStr::new)
    .collect();
    if direction == HunkDirection::Unstage {
        args.push(std::ffi::OsStr::new("--cached"));
    }
    args.push(std::ffi::OsStr::new("--"));
    args.push(path.as_os_str());
    run_git(workdir, &args, None)
}

fn is_untracked(workdir: &Path, path: &Path) -> Result<bool> {
    let args = [
        std::ffi::OsStr::new(LITERAL_PATHS),
        std::ffi::OsStr::new("ls-files"),
        std::ffi::OsStr::new("--others"),
        std::ffi::OsStr::new("--"),
        path.as_os_str(),
    ];
    Ok(!run_git(workdir, &args, None)?.is_empty())
}

fn whole_file(
    workdir: &Path,
    path: &Path,
    old_path: Option<&Path>,
    direction: HunkDirection,
) -> Result<HunkOutcome> {
    let mut args: Vec<&std::ffi::OsStr> = match direction {
        // `-A` records deletions and both sides of a rename.
        HunkDirection::Stage => vec![LITERAL_PATHS, "add", "-A", "--"],
        // Resets the index entries to HEAD, dropping newly added files.
        HunkDirection::Unstage => vec![LITERAL_PATHS, "reset", "-q", "--"],
    }
    .into_iter()
    .map(std::ffi::OsStr::new)
    .collect();
    args.push(path.as_os_str());
    if let Some(old_path) = old_path.filter(|old| *old != path) {
        args.push(old_path.as_os_str());
    }
    run_git(workdir, &args, None)?;
    Ok(HunkOutcome::WholeFile)
}

fn apply_to_index(workdir: &Path, patch: &[u8]) -> Result<()> {
    let args: Vec<&std::ffi::OsStr> = [
        "apply",
        "--cached",
        "--unidiff-zero",
        "--whitespace=nowarn",
        "-",
    ]
    .iter()
    .map(std::ffi::OsStr::new)
    .collect();
    run_git(workdir, &args, Some(patch)).map(|_| ())
}

fn run_git(workdir: &Path, args: &[&std::ffi::OsStr], stdin: Option<&[u8]>) -> Result<Vec<u8>> {
    let mut command = Command::new("git");
    command
        .current_dir(workdir)
        .args(args)
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command
        .spawn()
        .map_err(|e| TuicrError::VcsCommand(format!("Failed to run git: {e}")))?;
    if let Some(input) = stdin {
        let mut pipe = child
            .stdin
            .take()
            .ok_or_else(|| TuicrError::VcsCommand("Failed to open git stdin".into()))?;
        pipe.write_all(input)
            .map_err(|e| TuicrError::VcsCommand(format!("Failed to write to git: {e}")))?;
    }
    let output = child
        .wait_with_output()
        .map_err(|e| TuicrError::VcsCommand(format!("Failed to run git: {e}")))?;
    if !output.status.success() {
        return Err(TuicrError::VcsCommand(
            String::from_utf8_lossy(&output.stderr).trim().to_string(),
        ));
    }
    Ok(output.stdout)
}

/// One `@@` hunk of a zero-context diff.
#[derive(Debug, Clone, PartialEq, Eq)]
struct GitHunk {
    old_start: u32,
    old_count: u32,
    new_start: u32,
    new_count: u32,
    /// Removed lines, each with its `\ No newline at end of file` marker.
    removed: Vec<Vec<u8>>,
    /// Added lines, each with its `\ No newline at end of file` marker.
    added: Vec<Vec<u8>>,
}

impl GitHunk {
    fn old_span(&self) -> HunkSpan {
        HunkSpan::from_header(self.old_start, self.old_count)
    }

    fn new_span(&self) -> HunkSpan {
        HunkSpan::from_header(self.new_start, self.new_count)
    }

    /// The hunk that undoes this one: it applies to the new side.
    fn inverted(&self) -> GitHunk {
        GitHunk {
            old_start: self.new_start,
            old_count: self.new_count,
            new_start: self.old_start,
            new_count: self.old_count,
            removed: self.added.clone(),
            added: self.removed.clone(),
        }
    }
}

#[derive(Debug, Default)]
struct ParsedDiff {
    hunks: Vec<GitHunk>,
    needs_whole_file: bool,
}

fn parse_zero_context_diff(diff: &[u8]) -> Result<ParsedDiff> {
    let mut parsed = ParsedDiff::default();
    let mut current: Option<GitHunk> = None;
    // Which list the previous body line went to, for "\ No newline" markers.
    let mut last_was_added = false;

    for line in split_lines_keep_newline(diff) {
        if line.starts_with(b"@@") {
            if let Some(hunk) = current.take() {
                parsed.hunks.push(hunk);
            }
            current = Some(parse_hunk_header(line)?);
            continue;
        }
        let Some(hunk) = current.as_mut() else {
            // Extended header lines before the first hunk.
            if line.starts_with(b"new file mode")
                || line.starts_with(b"deleted file mode")
                || line.starts_with(b"Binary files")
                || line.starts_with(b"GIT binary patch")
            {
                parsed.needs_whole_file = true;
            }
            continue;
        };
        match line.first() {
            Some(b'-') => {
                hunk.removed.push(line.to_vec());
                last_was_added = false;
            }
            Some(b'+') => {
                hunk.added.push(line.to_vec());
                last_was_added = true;
            }
            Some(b'\\') => {
                let target = if last_was_added {
                    hunk.added.last_mut()
                } else {
                    hunk.removed.last_mut()
                };
                if let Some(target) = target {
                    target.extend_from_slice(line);
                }
            }
            _ => {
                // A context line cannot appear with -U0; a submodule diff
                // ("Subproject commit") is not line based either.
                parsed.needs_whole_file = true;
            }
        }
    }
    if let Some(hunk) = current.take() {
        parsed.hunks.push(hunk);
    }
    Ok(parsed)
}

fn split_lines_keep_newline(bytes: &[u8]) -> impl Iterator<Item = &[u8]> {
    bytes.split_inclusive(|byte| *byte == b'\n')
}

fn parse_hunk_header(line: &[u8]) -> Result<GitHunk> {
    let text = String::from_utf8_lossy(line);
    let malformed = || TuicrError::VcsCommand(format!("Unexpected hunk header: {}", text.trim()));
    let mut parts = text.split_whitespace();
    let (_, old, new) = (parts.next(), parts.next(), parts.next());
    let range = |part: Option<&str>, sign: char| -> Option<(u32, u32)> {
        let body = part?.strip_prefix(sign)?;
        match body.split_once(',') {
            Some((start, count)) => Some((start.parse().ok()?, count.parse().ok()?)),
            None => Some((body.parse().ok()?, 1)),
        }
    };
    let (old_start, old_count) = range(old, '-').ok_or_else(malformed)?;
    let (new_start, new_count) = range(new, '+').ok_or_else(malformed)?;
    Ok(GitHunk {
        old_start,
        old_count,
        new_start,
        new_count,
        removed: Vec::new(),
        added: Vec::new(),
    })
}

/// Builds a patch from a subset of hunks, renumbering each hunk's new side
/// for the hunks left out before it. `git apply` places zero-context hunks
/// by their new-side position, so the numbers must be exact.
fn build_patch(path: &Path, hunks: &[GitHunk]) -> Vec<u8> {
    let quoted = quote_path(path);
    let mut patch = Vec::new();
    patch.extend_from_slice(format!("diff --git a/{quoted} b/{quoted}\n").as_bytes());
    patch.extend_from_slice(format!("--- a/{quoted}\n+++ b/{quoted}\n").as_bytes());

    let mut delta: i64 = 0;
    for hunk in hunks {
        let old_start = i64::from(hunk.old_start);
        let new_start = if hunk.old_count == 0 {
            old_start + 1 + delta
        } else if hunk.new_count == 0 {
            old_start - 1 + delta
        } else {
            old_start + delta
        }
        .max(0);
        patch.extend_from_slice(
            format!(
                "@@ -{},{} +{},{} @@\n",
                hunk.old_start, hunk.old_count, new_start, hunk.new_count
            )
            .as_bytes(),
        );
        let signed = hunk
            .removed
            .iter()
            .map(|line| (b'-', line))
            .chain(hunk.added.iter().map(|line| (b'+', line)));
        for (sign, line) in signed {
            // Replace the original sign: an inverted hunk swapped the lists.
            patch.push(sign);
            patch.extend_from_slice(&line[1..]);
            if !line.ends_with(b"\n") {
                patch.push(b'\n');
            }
        }
        delta += i64::from(hunk.new_count) - i64::from(hunk.old_count);
    }
    patch
}

/// Quotes a path the way Git does when it contains characters that would
/// make a `diff --git` header ambiguous.
fn quote_path(path: &Path) -> String {
    let raw = path.to_string_lossy().replace('\\', "/");
    let needs_quotes = raw
        .bytes()
        .any(|byte| byte < 0x20 || byte == b'"' || byte == 0x7f);
    if !needs_quotes {
        return raw;
    }
    let mut quoted = String::from("\"");
    for byte in raw.bytes() {
        match byte {
            b'"' => quoted.push_str("\\\""),
            b'\\' => quoted.push_str("\\\\"),
            b'\t' => quoted.push_str("\\t"),
            b'\n' => quoted.push_str("\\n"),
            b'\r' => quoted.push_str("\\r"),
            byte if byte < 0x20 || byte == 0x7f => quoted.push_str(&format!("\\{byte:03o}")),
            byte => quoted.push(byte as char),
        }
    }
    quoted.push('"');
    quoted
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn git(dir: &Path, args: &[&str]) -> String {
        let output = Command::new("git")
            .args([
                "-c",
                "user.name=Hunk test",
                "-c",
                "user.email=hunk@example.test",
                "-c",
                "core.autocrlf=false",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(output.status.success(), "git {args:?}: {output:?}");
        String::from_utf8(output.stdout).unwrap()
    }

    fn repo(files: &[(&str, &str)]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        git(dir.path(), &["init", "-q"]);
        for (name, content) in files {
            fs::write(dir.path().join(name), content).unwrap();
        }
        git(dir.path(), &["add", "."]);
        git(dir.path(), &["commit", "-q", "-m", "base"]);
        dir
    }

    fn numbered(lines: std::ops::RangeInclusive<u32>) -> String {
        lines.map(|n| format!("line {n}\n")).collect()
    }

    fn index_blob(dir: &Path, path: &str) -> String {
        git(dir, &["show", &format!(":{path}")])
    }

    #[test]
    fn unstages_only_the_selected_hunk() {
        let dir = repo(&[("f.txt", &numbered(1..=30))]);
        let edited = numbered(1..=30)
            .replace("line 3\n", "line 3 changed\nextra\n")
            .replace("line 25\n", "line 25 changed\n");
        fs::write(dir.path().join("f.txt"), &edited).unwrap();
        git(dir.path(), &["add", "f.txt"]);

        // HEAD-side span around the first change.
        let outcome = apply_hunk_selection(
            dir.path(),
            Path::new("f.txt"),
            None,
            &[HunkSpan::Lines { first: 1, last: 6 }],
            HunkDirection::Unstage,
        )
        .unwrap();

        assert_eq!(outcome, HunkOutcome::Hunks(1));
        let expected = numbered(1..=30).replace("line 25\n", "line 25 changed\n");
        assert_eq!(index_blob(dir.path(), "f.txt"), expected);
        // The worktree is untouched.
        assert_eq!(
            fs::read_to_string(dir.path().join("f.txt")).unwrap(),
            edited
        );
    }

    #[test]
    fn unstages_a_later_hunk_past_a_kept_insertion() {
        let dir = repo(&[("f.txt", &numbered(1..=30))]);
        let edited = numbered(1..=30)
            .replace("line 2\n", "line 2\nnew a\nnew b\n")
            .replace("line 25\n", "");
        fs::write(dir.path().join("f.txt"), &edited).unwrap();
        git(dir.path(), &["add", "f.txt"]);

        let outcome = apply_hunk_selection(
            dir.path(),
            Path::new("f.txt"),
            None,
            &[HunkSpan::Lines {
                first: 22,
                last: 28,
            }],
            HunkDirection::Unstage,
        )
        .unwrap();

        assert_eq!(outcome, HunkOutcome::Hunks(1));
        let expected = numbered(1..=30).replace("line 2\n", "line 2\nnew a\nnew b\n");
        assert_eq!(index_blob(dir.path(), "f.txt"), expected);
    }

    #[test]
    fn unstages_a_pure_deletion_next_to_the_span() {
        let dir = repo(&[("f.txt", &numbered(1..=10))]);
        fs::write(
            dir.path().join("f.txt"),
            numbered(1..=10).replace("line 5\n", ""),
        )
        .unwrap();
        git(dir.path(), &["add", "f.txt"]);

        let outcome = apply_hunk_selection(
            dir.path(),
            Path::new("f.txt"),
            None,
            &[HunkSpan::Lines { first: 2, last: 7 }],
            HunkDirection::Unstage,
        )
        .unwrap();

        assert_eq!(outcome, HunkOutcome::Hunks(1));
        assert!(index_blob(dir.path(), "f.txt").contains("line 5\n"));
        // The line returns to the index only; the worktree keeps its deletion.
        assert!(
            !fs::read_to_string(dir.path().join("f.txt"))
                .unwrap()
                .contains("line 5\n")
        );
    }

    #[test]
    fn keeps_missing_newline_markers() {
        let dir = repo(&[("f.txt", "a\nb")]);
        fs::write(dir.path().join("f.txt"), "a\nB").unwrap();
        git(dir.path(), &["add", "."]);

        apply_hunk_selection(
            dir.path(),
            Path::new("f.txt"),
            None,
            &[HunkSpan::Lines { first: 1, last: 2 }],
            HunkDirection::Unstage,
        )
        .unwrap();
        assert_eq!(index_blob(dir.path(), "f.txt"), "a\nb");
    }

    #[test]
    fn unstages_new_files_whole() {
        let dir = repo(&[("base.txt", "x\n")]);
        fs::write(dir.path().join("new.txt"), "one\ntwo\n").unwrap();
        git(dir.path(), &["add", "new.txt"]);

        let unstaged = apply_hunk_selection(
            dir.path(),
            Path::new("new.txt"),
            None,
            &[HunkSpan::Lines { first: 1, last: 2 }],
            HunkDirection::Unstage,
        )
        .unwrap();
        assert_eq!(unstaged, HunkOutcome::WholeFile);
        assert!(git(dir.path(), &["ls-files", "--", "new.txt"]).is_empty());
        assert!(
            fs::read_to_string(dir.path().join("new.txt"))
                .unwrap()
                .starts_with("one\n"),
            "the worktree keeps the file"
        );
    }

    #[test]
    fn reports_nothing_when_no_hunk_overlaps() {
        let dir = repo(&[("f.txt", &numbered(1..=30))]);
        fs::write(
            dir.path().join("f.txt"),
            numbered(1..=30).replace("line 25\n", "changed\n"),
        )
        .unwrap();
        git(dir.path(), &["add", "."]);

        let outcome = apply_hunk_selection(
            dir.path(),
            Path::new("f.txt"),
            None,
            &[HunkSpan::Lines { first: 1, last: 5 }],
            HunkDirection::Unstage,
        )
        .unwrap();
        assert_eq!(outcome, HunkOutcome::Nothing);
        assert!(index_blob(dir.path(), "f.txt").contains("changed"));
    }

    #[test]
    fn handles_paths_with_spaces() {
        let dir = repo(&[("my file.txt", "a\nb\n")]);
        fs::write(dir.path().join("my file.txt"), "a\nB\n").unwrap();
        git(dir.path(), &["add", "."]);

        let outcome = apply_hunk_selection(
            dir.path(),
            Path::new("my file.txt"),
            None,
            &[HunkSpan::Lines { first: 1, last: 2 }],
            HunkDirection::Unstage,
        )
        .unwrap();
        assert_eq!(outcome, HunkOutcome::Hunks(1));
        assert_eq!(index_blob(dir.path(), "my file.txt"), "a\nb\n");
    }

    /// Both files carry the same staged edit, so a pathspec that globs would
    /// read the wrong file's hunks and apply them to the marked one.
    fn two_glob_sibling_files() -> (tempfile::TempDir, String) {
        let dir = repo(&[
            ("a[1].txt", &numbered(1..=10)),
            ("a1.txt", &numbered(1..=10)),
        ]);
        let edited = numbered(1..=10).replace("line 3\n", "line 3 changed\n");
        for name in ["a[1].txt", "a1.txt"] {
            fs::write(dir.path().join(name), &edited).unwrap();
        }
        (dir, edited)
    }

    #[test]
    fn unstaging_a_path_with_a_glob_character_leaves_the_glob_match_alone() {
        let (dir, edited) = two_glob_sibling_files();
        git(
            dir.path(),
            &["--literal-pathspecs", "add", "--", "a[1].txt"],
        );
        git(dir.path(), &["--literal-pathspecs", "add", "--", "a1.txt"]);

        let outcome = apply_hunk_selection(
            dir.path(),
            Path::new("a[1].txt"),
            None,
            &[HunkSpan::Lines { first: 3, last: 3 }],
            HunkDirection::Unstage,
        )
        .unwrap();

        assert_eq!(outcome, HunkOutcome::Hunks(1));
        assert_eq!(index_blob(dir.path(), "a[1].txt"), numbered(1..=10));
        assert_eq!(index_blob(dir.path(), "a1.txt"), edited);
    }

    #[test]
    fn staging_a_path_with_a_glob_character_leaves_the_glob_match_alone() {
        let (dir, edited) = two_glob_sibling_files();

        let outcome = apply_hunk_selection(
            dir.path(),
            Path::new("a[1].txt"),
            None,
            &[HunkSpan::Lines { first: 3, last: 3 }],
            HunkDirection::Stage,
        )
        .unwrap();

        assert_eq!(outcome, HunkOutcome::Hunks(1));
        assert_eq!(index_blob(dir.path(), "a[1].txt"), edited);
        assert_eq!(index_blob(dir.path(), "a1.txt"), numbered(1..=10));
    }

    #[test]
    fn whole_file_staging_does_not_reach_a_glob_match() {
        let dir = repo(&[("a1.txt", &numbered(1..=3))]);
        // A new file has no line hunks, so a marked hunk stages the whole file.
        fs::write(dir.path().join("a[1].txt"), numbered(1..=3)).unwrap();
        // An unrelated unstaged edit that a glob would stage along with it.
        fs::write(
            dir.path().join("a1.txt"),
            format!("changed\n{}", numbered(2..=3)),
        )
        .unwrap();

        let outcome = apply_hunk_selection(
            dir.path(),
            Path::new("a[1].txt"),
            None,
            &[HunkSpan::After(0)],
            HunkDirection::Stage,
        )
        .unwrap();

        assert_eq!(outcome, HunkOutcome::WholeFile);
        assert_eq!(index_blob(dir.path(), "a[1].txt"), numbered(1..=3));
        assert_eq!(index_blob(dir.path(), "a1.txt"), numbered(1..=3));
    }
}
