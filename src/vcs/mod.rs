//! VCS abstraction layer for supporting multiple version control systems.
//!
//! Currently supports:
//! - Git
//! - Mercurial
//! - Jujutsu
//!
//! ## Detection Order
//!
//! When auto-detecting the VCS type, Jujutsu is tried first because jj repos
//! are Git-backed and contain a `.git` directory. If jj detection fails, Git
//! is tried next, then Mercurial.

pub(crate) mod diff_parser;
pub mod file;
pub mod git;
mod hg;
mod jj;
pub mod pr_noop;
pub mod pristine;
pub(crate) mod stage_marks;
pub mod stdin;
pub(crate) mod traits;
pub(crate) mod whitespace;

pub use file::FileBackend;
pub use git::attributes as generated;
pub use git::attributes::detect_generated;
pub use git::{GitBackend, GitBackendPreference};
pub use hg::HgBackend;
pub use jj::JjBackend;
pub use pr_noop::PrNoopVcs;
pub(crate) use traits::revision_drafts_unsupported;
pub use traits::{
    ChangeKind, CommitInfo, DiffWhitespaceMode, ResolvedRevisionRange, RevisionDiffTarget,
    VcsBackend, VcsChangeStatus, VcsDiffOptions, VcsInfo, WhitespaceAutoPolicy, WorkingCopyModel,
};

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::error::{Result, TuicrError};
use crate::model::{DiffFile, DiffHunk, DiffLine, LineOrigin, LineSide};
use crate::syntax::{
    HighlightedLines, HighlightedSpans, SyntaxHighlighter, needs_full_file_highlight,
};

/// Boundary marker emitted between files in batched `hg cat` / `jj file show`
/// output. The long random suffix makes accidental collision with real source
/// content effectively impossible.
pub(crate) const BATCH_BOUNDARY: &str = "@@TUICR_BATCH_BOUNDARY_e97f2d44_8b1a@@";

/// Collect the unique paths of files that need full-file syntax highlighting
/// (Vue, Svelte, PHP and friends) on the given side, skipping binary, too-large,
/// or empty entries. Used by hg / jj to know which files to batch-fetch.
pub(crate) fn container_file_paths(files: &[DiffFile], side: LineSide) -> Vec<PathBuf> {
    files
        .iter()
        .filter(|f| !f.is_binary && !f.is_too_large && !f.hunks.is_empty())
        .filter_map(|f| {
            let syntax_path = f.new_path.as_deref().or(f.old_path.as_deref())?;
            if !needs_full_file_highlight(syntax_path) {
                return None;
            }
            match side {
                LineSide::Old => f.old_path.clone(),
                LineSide::New => f.new_path.clone(),
            }
        })
        .collect()
}

/// Columns a tab occupies in diffs and comments. Terminals draw nothing for
/// a raw `\t`, so every displayed tab is expanded to this many spaces.
pub(crate) const TAB_WIDTH: usize = 4;

/// Expand tabs to spaces in diff line content so highlighted spans line up
/// with the displayed text in side-by-side and unified rendering.
pub(crate) fn tabify(s: &str) -> String {
    s.replace('\t', &" ".repeat(TAB_WIDTH))
}

/// Identity of a file too large to hash: size and mtime, plus on unix inode and
/// ctime, which userspace cannot set back: chmod, hard links or xattrs reset the mark too.
pub(crate) fn large_file_identity(metadata: &std::fs::Metadata) -> Vec<u8> {
    let modified = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |since| since.as_nanos());
    [
        metadata.len().to_be_bytes().as_slice(),
        &modified.to_be_bytes(),
        &inode_and_ctime(metadata),
    ]
    .concat()
}

#[cfg(unix)]
fn inode_and_ctime(metadata: &std::fs::Metadata) -> Vec<u8> {
    use std::os::unix::fs::MetadataExt;
    [
        metadata.ino().to_be_bytes().as_slice(),
        &metadata.ctime().to_be_bytes(),
        &metadata.ctime_nsec().to_be_bytes(),
    ]
    .concat()
}

#[cfg(not(unix))]
fn inode_and_ctime(_metadata: &std::fs::Metadata) -> Vec<u8> {
    Vec::new()
}

/// Split a raw commit message into its subject (the first line, `""` if there
/// is none) and its body: the text after the subject and any blank separator
/// lines, trailing whitespace trimmed, `None` when nothing is left. Every
/// backend and forge shares this, so a commit reads the same wherever it is
/// shown. Placeholders for an absent message belong to the callers.
pub(crate) fn split_commit_message(message: &str) -> (&str, Option<String>) {
    let mut lines = message.lines();
    let subject = lines.next().unwrap_or("");
    let mut lines = lines.skip_while(|line| line.trim().is_empty());
    let Some(first) = lines.next() else {
        return (subject, None);
    };
    let mut body = first.to_string();
    for line in lines {
        body.push('\n');
        body.push_str(line);
    }
    body.truncate(body.trim_end().len());
    (subject, Some(body))
}

/// Slice `[start_line, end_line]` (1-indexed, inclusive) into `DiffLine`s.
pub(crate) fn slice_context_lines(content: &str, start_line: u32, end_line: u32) -> Vec<DiffLine> {
    if start_line > end_line || start_line == 0 {
        return Vec::new();
    }

    let lines: Vec<&str> = content.lines().collect();
    let mut result = Vec::new();
    for line_num in start_line..=end_line {
        let idx = (line_num - 1) as usize;
        if idx >= lines.len() {
            break;
        }
        result.push(DiffLine {
            origin: LineOrigin::Context,
            content: tabify(lines[idx]),
            old_lineno: Some(line_num),
            new_lineno: Some(line_num),
            raw_content: lines[idx].contains('\t').then(|| lines[idx].to_string()),
            highlighted_spans: None,
            stage: None,
        });
    }
    result
}

/// Calculate the number of hidden lines (gap) before a hunk.
///
/// Returns the count of lines between the end of the previous hunk
/// and the start of the current hunk. Assumes both hunks have non-zero
/// new-side counts; use [`gap_before_hunk`] for parsed hunks, whose
/// zero-count sides store the line before the hunk in `*_start`.
pub fn calculate_gap(
    prev_hunk: Option<(&u32, &u32)>, // (new_start, new_count)
    current_new_start: u32,
) -> u32 {
    match prev_hunk {
        None => {
            // Gap from line 1 to first hunk
            current_new_start.saturating_sub(1)
        }
        Some((prev_start, prev_count)) => {
            // Gap between end of prev hunk and start of current
            let prev_end = prev_start + prev_count;
            current_new_start.saturating_sub(prev_end)
        }
    }
}

/// First line number on the new side after `hunk` (one past the last new-side
/// line it occupies).
///
/// A hunk with `new_count == 0` occupies no new-side lines; per unified-diff
/// grammar its `new_start` is the line *before* the hunk, so the next line is
/// `new_start + 1`.
pub fn first_new_line_after(hunk: &DiffHunk) -> u32 {
    if hunk.new_count == 0 {
        hunk.new_start.saturating_add(1)
    } else {
        hunk.new_start + hunk.new_count
    }
}

/// Last line number on the new side before `hunk` (0 when it starts at line 1).
/// For a zero-count hunk `new_start` is that line.
pub fn last_new_line_before(hunk: &DiffHunk) -> u32 {
    if hunk.new_count == 0 {
        hunk.new_start
    } else {
        hunk.new_start.saturating_sub(1)
    }
}

/// Old-side twin of [`first_new_line_after`].
pub fn first_old_line_after(hunk: &DiffHunk) -> u32 {
    if hunk.old_count == 0 {
        hunk.old_start.saturating_add(1)
    } else {
        hunk.old_start + hunk.old_count
    }
}

/// Old-side twin of [`last_new_line_before`].
pub fn last_old_line_before(hunk: &DiffHunk) -> u32 {
    if hunk.old_count == 0 {
        hunk.old_start
    } else {
        hunk.old_start.saturating_sub(1)
    }
}

/// Number of hidden new-side lines between `prev_hunk` (or the start of the
/// file when `None`) and `hunk`.
pub fn gap_before_hunk(prev_hunk: Option<&DiffHunk>, hunk: &DiffHunk) -> u32 {
    let start = prev_hunk.map_or(1, first_new_line_after);
    last_new_line_before(hunk).saturating_sub(start.saturating_sub(1))
}

/// Number of hidden new-side lines after `last_hunk` through
/// `total_new_lines` (0 for an emptied file or when the hunk reaches the end).
pub fn eof_gap_after_hunk(last_hunk: &DiffHunk, total_new_lines: u32) -> u32 {
    total_new_lines.saturating_sub(first_new_line_after(last_hunk).saturating_sub(1))
}

/// `new - old` line-number offset for the unchanged region after `hunk`.
pub fn offset_after_hunk(hunk: &DiffHunk) -> i64 {
    first_new_line_after(hunk) as i64 - first_old_line_after(hunk) as i64
}

/// The path a command such as `git rev-parse --show-toplevel` printed on one
/// line. Only the line ending goes: a directory name may end in whitespace.
pub(crate) fn path_from_line_output(stdout: &[u8]) -> PathBuf {
    let path = stdout.strip_suffix(b"\n").unwrap_or(stdout);
    let path = if cfg!(windows) {
        path.strip_suffix(b"\r").unwrap_or(path)
    } else {
        path
    };
    git::raw::path_buf_from_bytes(path)
}

/// Decode a free-text log field printed as a JSON string, which escapes the
/// control characters that separate fields and records.
pub(crate) fn decode_json_field(field: &str) -> Result<String> {
    serde_json::from_str(field)
        .map_err(|e| TuicrError::VcsCommand(format!("invalid text in log record: {e}")))
}

/// Read a file from the working tree, returning `None` on any IO error.
pub(crate) fn read_workdir_file(root: &Path, rel: &Path) -> Option<String> {
    let path = root.join(rel);
    // Untracked symlinks must not be followed out of the repository.
    if !std::fs::symlink_metadata(&path).ok()?.file_type().is_file() {
        return None;
    }
    std::fs::read_to_string(path).ok()
}

/// Parse the output of a batched `hg cat` / `jj file show` invocation whose
/// template prefixed each file with `\n{BATCH_BOUNDARY}\n{path}\n` before
/// emitting `{data}`. Returns a `path → data` map. Paths keep their raw bytes.
pub(crate) fn parse_batched_files(output: &[u8]) -> HashMap<PathBuf, String> {
    let sep = format!("\n{BATCH_BOUNDARY}\n").into_bytes();
    let mut files = HashMap::new();
    let mut rest = output;
    while !rest.is_empty() {
        let end = rest.windows(sep.len()).position(|window| window == sep);
        let block = &rest[..end.unwrap_or(rest.len())];
        rest = end.map_or(&[][..], |end| &rest[end + sep.len()..]);
        if block.is_empty() {
            continue;
        }
        let path_end = block.iter().position(|byte| *byte == b'\n');
        let (path, data) =
            path_end.map_or((block, &[][..]), |end| (&block[..end], &block[end + 1..]));
        files.insert(
            git::raw::path_buf_from_bytes(path),
            String::from_utf8_lossy(data).into_owned(),
        );
    }
    files
}

/// Re-highlight container-grammar files (Vue, Svelte, etc) using their full
/// content at the requested revisions. `new_rev = None` reads the new side
/// from the working tree on disk instead of calling `fetch_batch`. The
/// `fetch_batch` closure is the backend-specific batched-fetch primitive
/// (`hg cat -r REV ...` or `jj file show -r REV ...`).
pub(crate) fn apply_container_full_file_highlight<F>(
    root: &Path,
    old_rev: &str,
    new_rev: Option<&str>,
    files: &mut [DiffFile],
    highlighter: &SyntaxHighlighter,
    fetch_batch: F,
) -> Result<()>
where
    F: Fn(&Path, &str, &[PathBuf]) -> Result<HashMap<PathBuf, String>>,
{
    let old_paths = container_file_paths(files, LineSide::Old);
    let new_paths = container_file_paths(files, LineSide::New);

    if old_paths.is_empty() && new_paths.is_empty() {
        return Ok(());
    }

    let old_map = fetch_batch(root, old_rev, &old_paths)?;
    let new_map = match new_rev {
        Some(rev) => fetch_batch(root, rev, &new_paths)?,
        None => HashMap::new(),
    };

    let workdir = new_rev.is_none().then(|| root.to_path_buf());

    enhance_with_full_file_highlight(
        files,
        highlighter,
        |p| old_map.get(p).cloned(),
        |p| match (new_map.get(p), workdir.as_deref()) {
            (Some(content), _) => Some(content.clone()),
            (None, Some(root)) => read_workdir_file(root, p),
            (None, None) => None,
        },
    );

    Ok(())
}

/// Files larger than this skip the full-file highlight pass and fall back to
/// per-hunk highlighting. Keeps a runaway-cost ceiling on diffs that include
/// huge generated artefacts (lockfiles, vendored bundles, fixtures).
const MAX_HIGHLIGHT_FILE_BYTES: usize = 1024 * 1024;

/// Re-highlight each diff line using full-file context, for files whose
/// grammar needs it (Vue, Svelte, Astro, MDX). Other files keep their existing
/// per-hunk highlighting unchanged.
///
/// `fetch_old`/`fetch_new` return the entire content of the file at the old
/// and new sides respectively (or `None` if unavailable). When a side is
/// available, every diff line on that side is replaced with the span at its
/// 1-based lineno from the full-file highlight. Lines whose side could not be
/// fetched keep whatever the parser already assigned.
///
/// Each side is parsed from line 1 only up to the last line its hunks show, and
/// a side the hunks show no line of is neither fetched nor parsed.
///
/// Runs in three phases: fetch (serial, since fetch closures may close over
/// `!Send` state such as `git2::Repository`), highlight (parallel via
/// `std::thread::scope`, since syntect's `SyntaxSet` and `Theme` are `Sync`
/// and each file's syntect work is independent), and apply spans (serial,
/// needs `&mut files`).
pub(crate) fn enhance_with_full_file_highlight<F, G>(
    files: &mut [DiffFile],
    highlighter: &SyntaxHighlighter,
    mut fetch_old: F,
    mut fetch_new: G,
) where
    F: FnMut(&Path) -> Option<String>,
    G: FnMut(&Path) -> Option<String>,
{
    let mut jobs: Vec<HighlightJob> = Vec::new();
    for (idx, file) in files.iter().enumerate() {
        if file.is_binary || file.is_too_large || file.hunks.is_empty() {
            continue;
        }
        let Some(syntax_path) = file.new_path.as_deref().or(file.old_path.as_deref()) else {
            continue;
        };
        if !needs_full_file_highlight(syntax_path) {
            continue;
        }
        let old_last_line = last_hunk_line(file, |line| line.old_lineno);
        let new_last_line = last_hunk_line(file, |line| line.new_lineno);
        let old_content = file
            .old_path
            .as_deref()
            .filter(|_| old_last_line > 0)
            .and_then(&mut fetch_old);
        let new_content = file
            .new_path
            .as_deref()
            .filter(|_| new_last_line > 0)
            .and_then(&mut fetch_new);
        if old_content.is_none() && new_content.is_none() {
            continue;
        }
        jobs.push(HighlightJob {
            file_idx: idx,
            syntax_path: syntax_path.to_path_buf(),
            old_content,
            new_content,
            old_last_line,
            new_last_line,
        });
    }

    if jobs.is_empty() {
        return;
    }

    let results = highlight_jobs_parallel(&jobs, highlighter);

    for (idx, old, new) in results {
        if old.is_none() && new.is_none() {
            continue;
        }
        apply_full_file_spans(&mut files[idx], highlighter, old.as_deref(), new.as_deref());
    }
}

struct HighlightJob {
    file_idx: usize,
    syntax_path: PathBuf,
    old_content: Option<String>,
    new_content: Option<String>,
    old_last_line: u32,
    new_last_line: u32,
}

/// Highest line number any hunk line has on one side, 0 when none has one.
fn last_hunk_line(file: &DiffFile, lineno: fn(&DiffLine) -> Option<u32>) -> u32 {
    file.hunks
        .iter()
        .flat_map(|hunk| &hunk.lines)
        .filter_map(lineno)
        .max()
        .unwrap_or(0)
}

type HighlightResult = (usize, Option<HighlightedLines>, Option<HighlightedLines>);

fn highlight_jobs_parallel(
    jobs: &[HighlightJob],
    highlighter: &SyntaxHighlighter,
) -> Vec<HighlightResult> {
    let parallelism = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
        .min(jobs.len());

    if parallelism <= 1 {
        return jobs
            .iter()
            .map(|j| highlight_single_job(j, highlighter))
            .collect();
    }

    let chunk_size = jobs.len().div_ceil(parallelism);
    std::thread::scope(|scope| {
        let handles: Vec<_> = jobs
            .chunks(chunk_size)
            .map(|chunk| {
                scope.spawn(move || {
                    chunk
                        .iter()
                        .map(|j| highlight_single_job(j, highlighter))
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        handles
            .into_iter()
            .flat_map(|h| h.join().expect("highlight thread panicked"))
            .collect()
    })
}

fn highlight_single_job(job: &HighlightJob, highlighter: &SyntaxHighlighter) -> HighlightResult {
    let old = job
        .old_content
        .as_deref()
        .and_then(|c| highlight_content(highlighter, &job.syntax_path, c, job.old_last_line));
    let new = job
        .new_content
        .as_deref()
        .and_then(|c| highlight_content(highlighter, &job.syntax_path, c, job.new_last_line));
    (job.file_idx, old, new)
}

fn highlight_content(
    highlighter: &SyntaxHighlighter,
    path: &Path,
    content: &str,
    last_line: u32,
) -> Option<HighlightedLines> {
    if content.len() > MAX_HIGHLIGHT_FILE_BYTES || content.as_bytes().contains(&0u8) {
        return None;
    }
    // Grammar state only flows forward, so lines past `last_line` cannot
    // change the spans of the lines before it.
    let lines: Vec<String> = content
        .lines()
        .take(last_line as usize)
        .map(tabify)
        .collect();
    highlighter.highlight_file_lines(path, &lines)
}

fn apply_full_file_spans(
    file: &mut DiffFile,
    highlighter: &SyntaxHighlighter,
    old_highlight: Option<&[Option<HighlightedSpans>]>,
    new_highlight: Option<&[Option<HighlightedSpans>]>,
) {
    for hunk in &mut file.hunks {
        for line in &mut hunk.lines {
            let old_idx = line.old_lineno.map(|n| n.saturating_sub(1) as usize);
            let new_idx = line.new_lineno.map(|n| n.saturating_sub(1) as usize);
            let spans = highlighter.highlighted_line_for_diff_with_background(
                old_highlight,
                new_highlight,
                old_idx,
                new_idx,
                line.origin,
            );
            // The renderers draw the spans' text. A file edited after the diff
            // was taken has other text on this line, so keep the diff's own.
            if let Some(spans) = spans
                && spans_match_line(&spans, &line.content)
            {
                line.highlighted_spans = Some(spans);
            }
        }
    }
}

/// Whether `spans` spell `content`, disregarding a carriage return at the end.
fn spans_match_line(spans: &HighlightedSpans, content: &str) -> bool {
    let text: String = spans.iter().map(|(_, text)| text.as_str()).collect();
    text.trim_end_matches('\r') == content.trim_end_matches('\r')
}

/// Detect the VCS type and return the appropriate backend.
///
/// Detection order: Jujutsu → Git → Mercurial.
/// Jujutsu is tried first because jj repos are Git-backed.
pub fn detect_vcs(
    git_backend_preference: GitBackendPreference,
    options: VcsDiffOptions,
) -> Result<Box<dyn VcsBackend>> {
    // Try jj first since jj repos are Git-backed
    if let Ok(backend) = JjBackend::discover(options.whitespace_mode.clone()) {
        return Ok(Box::new(backend));
    }

    // Try git
    if let Ok(backend) = GitBackend::discover(git_backend_preference, options.clone()) {
        return Ok(Box::new(backend));
    }

    // Try hg
    if let Ok(backend) = HgBackend::discover(options.whitespace_mode) {
        return Ok(Box::new(backend));
    }

    Err(TuicrError::NotARepository)
}

/// Discover, from `cwd`, the backend that enumerates `--all-files` paths
/// ([`VcsBackend::list_tracked_paths`] and [`VcsBackend::short_head_id`]).
///
/// Only Git implements the capability today, so this asks Git alone instead of
/// running [`detect_vcs_in`]'s Jujutsu → Git → Mercurial order:
/// - A colocated jj repository is also a Git repository, so it keeps Git's
///   `git ls-files` path list and `git rev-parse --short HEAD` session key.
/// - Discovering jj runs `jj log -r @`, which snapshots the working copy;
///   `--all-files` must not have that side effect.
/// - Mercurial, a non-colocated jj repository and a plain directory have no Git
///   repository, so they get [`TuicrError::NotARepository`], the error
///   `--all-files` has always given there.
///
/// If Git discovery with `git_backend_preference` fails, it retries with the
/// Git CLI, because the listing is taken from `git ls-files` either way: any
/// directory where `git` can list tracked files keeps working even when
/// libgit2 cannot open the repository. A backend that adds the capability
/// joins this function in detection order.
pub fn detect_tracked_paths_vcs(
    cwd: &Path,
    git_backend_preference: GitBackendPreference,
    options: VcsDiffOptions,
) -> Result<Box<dyn VcsBackend>> {
    if let Ok(backend) = GitBackend::discover_from(cwd, git_backend_preference, options.clone()) {
        return Ok(Box::new(backend));
    }
    if git_backend_preference != GitBackendPreference::Cli
        && let Ok(backend) = GitBackend::discover_from(cwd, GitBackendPreference::Cli, options)
    {
        return Ok(Box::new(backend));
    }
    Err(TuicrError::NotARepository)
}

/// Like `detect_vcs`, but discovers from `path` instead of the process's
/// current directory.
pub fn detect_vcs_in(
    path: &Path,
    git_backend_preference: GitBackendPreference,
    options: VcsDiffOptions,
) -> Result<Box<dyn VcsBackend>> {
    if let Ok(backend) = JjBackend::discover_from(path, options.whitespace_mode.clone()) {
        return Ok(Box::new(backend));
    }
    if let Ok(backend) = GitBackend::discover_from(path, git_backend_preference, options.clone()) {
        return Ok(Box::new(backend));
    }
    if let Ok(backend) = HgBackend::discover_from(path, options.whitespace_mode) {
        return Ok(Box::new(backend));
    }
    Err(TuicrError::NotARepository)
}

#[cfg(test)]
mod tests {
    #[test]
    fn path_from_line_output_removes_only_the_line_ending() {
        for (stdout, path) in [
            ("/repo\n", "/repo"),
            ("/repo \n", "/repo "),
            ("/repo\n\n", "/repo\n"),
            ("/repo", "/repo"),
            ("", ""),
        ] {
            assert_eq!(path_from_line_output(stdout.as_bytes()), Path::new(path));
        }
    }

    #[cfg(unix)]
    #[test]
    fn parse_batched_files_keeps_path_bytes() {
        use std::os::unix::ffi::OsStrExt;

        let mut output = format!("\n{BATCH_BOUNDARY}\n").into_bytes();
        output.extend_from_slice(b"caf\xe9.vue\nfirst\nsecond\n");
        output.extend_from_slice(format!("\n{BATCH_BOUNDARY}\nempty.vue\n").as_bytes());
        let files = parse_batched_files(&output);

        let latin = Path::new(std::ffi::OsStr::from_bytes(b"caf\xe9.vue"));
        assert_eq!(files.len(), 2);
        assert_eq!(files[latin], "first\nsecond\n");
        assert_eq!(files[Path::new("empty.vue")], "");
    }

    #[test]
    fn full_file_spans_never_replace_the_text_of_the_diff() {
        let (mut file, old, new) = make_vue_file(0);
        let shown: Vec<String> = file.hunks[0]
            .lines
            .iter()
            .map(|line| line.content.clone())
            .collect();
        // the added line was edited again after the diff was taken
        let newer = new.replace("hello-0", "newer-0");
        // and the old side has CRLF line endings
        let old = old.replace('\n', "\r\n");
        enhance_with_full_file_highlight(
            std::slice::from_mut(&mut file),
            &SyntaxHighlighter::default(),
            |_| Some(old.clone()),
            |_| Some(newer.clone()),
        );

        let lines = &file.hunks[0].lines;
        for (line, shown) in lines.iter().zip(&shown) {
            let spans = line.highlighted_spans.as_ref();
            match line.origin {
                LineOrigin::Addition => assert!(spans.is_none(), "{spans:?}"),
                _ => assert_eq!(
                    spans
                        .expect("the unchanged side stays highlighted")
                        .iter()
                        .map(|(_, text)| text.as_str())
                        .collect::<String>(),
                    *shown
                ),
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn read_workdir_file_does_not_follow_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("real.txt"), "x\n").unwrap();
        std::os::unix::fs::symlink("real.txt", dir.path().join("link.txt")).unwrap();
        assert_eq!(
            read_workdir_file(dir.path(), Path::new("real.txt")).as_deref(),
            Some("x\n")
        );
        assert!(read_workdir_file(dir.path(), Path::new("link.txt")).is_none());
    }

    #[cfg(unix)]
    #[test]
    fn large_file_identity_changes_on_a_same_size_replacement_with_mtime_restored() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("huge.log");
        std::fs::write(&path, "one").unwrap();
        let before = std::fs::metadata(&path).unwrap();
        let replacement = dir.path().join("huge.log.tmp");
        std::fs::write(&replacement, "two").unwrap();
        std::fs::rename(&replacement, &path).unwrap();
        let after = restore_mtime(&path, &before);

        assert_ne!(
            large_file_identity(&before),
            large_file_identity(&after),
            "a same-size replacement kept its identity"
        );
    }

    #[cfg(unix)]
    #[test]
    fn large_file_identity_changes_on_a_same_size_rewrite_with_mtime_restored() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("huge.log");
        std::fs::write(&path, "one").unwrap();
        let before = std::fs::metadata(&path).unwrap();
        // Some filesystems keep ctime to the second: let it tick.
        std::thread::sleep(std::time::Duration::from_millis(1100));
        std::fs::write(&path, "two").unwrap();
        let after = restore_mtime(&path, &before);

        assert_ne!(
            large_file_identity(&before),
            large_file_identity(&after),
            "a same-size rewrite kept its identity"
        );
    }

    #[cfg(unix)]
    fn restore_mtime(path: &Path, before: &std::fs::Metadata) -> std::fs::Metadata {
        std::fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(before.modified().unwrap())
            .unwrap();
        let after = std::fs::metadata(path).unwrap();
        assert_eq!(after.modified().unwrap(), before.modified().unwrap());
        assert_eq!(after.len(), before.len());
        after
    }

    use super::*;
    use crate::vcs::traits::VcsType;
    use std::path::PathBuf;

    #[test]
    fn exports_are_accessible() {
        // Verify that public types are properly exported
        let _: fn(GitBackendPreference, VcsDiffOptions) -> Result<Box<dyn VcsBackend>> = detect_vcs;

        // VcsInfo can be constructed
        let info = VcsInfo {
            root_path: PathBuf::from("/test"),
            head_commit: "abc".to_string(),
            branch_name: None,
            vcs_type: VcsType::Git,
        };
        assert_eq!(info.head_commit, "abc");

        // CommitInfo can be constructed
        let commit = CommitInfo {
            id: "abc".to_string(),
            short_id: "abc".to_string(),
            branch_name: Some("main".to_string()),
            summary: "test".to_string(),
            body: None,
            author: "author".to_string(),
            time: chrono::Utc::now(),
        };
        assert_eq!(commit.id, "abc");
    }

    #[test]
    fn detect_vcs_outside_repo_returns_error() {
        // When run outside any VCS repo, should return NotARepository
        // Note: This test may pass or fail depending on where tests are run
        // In CI or outside a repo, it should fail with NotARepository
        // Inside the tuicr repo (which is git), it will succeed
        let result = detect_vcs(GitBackendPreference::Libgit2, VcsDiffOptions::default());

        // We just verify the function runs without panic
        // The actual result depends on the environment
        match result {
            Ok(backend) => {
                // If we're in a repo, we should get valid info
                let info = backend.info();
                assert!(!info.head_commit.is_empty());
            }
            Err(TuicrError::NotARepository) => {
                // Expected when outside a repo
            }
            Err(e) => {
                panic!("Unexpected error: {e:?}");
            }
        }
    }

    fn body_of(message: &str) -> Option<String> {
        split_commit_message(message).1
    }

    #[test]
    fn should_omit_commit_body_for_a_subject_only() {
        // given / when / then
        assert_eq!(body_of("Subject"), None);
        assert_eq!(body_of("Subject\n\n \t\n"), None);
    }

    #[test]
    fn should_preserve_paragraphs_inside_commit_body() {
        // given
        let message = "Subject\n\nFirst paragraph.\nContinued.\n\nSecond paragraph.";
        // when
        let body = body_of(message);
        // then
        assert_eq!(
            body.as_deref(),
            Some("First paragraph.\nContinued.\n\nSecond paragraph.")
        );
    }

    #[test]
    fn should_skip_multiple_blank_commit_message_separators() {
        // given / when
        let body = body_of("Subject\n\n \t\n\n  Indented body.");
        // then
        assert_eq!(body.as_deref(), Some("  Indented body."));
    }

    #[test]
    fn should_trim_trailing_commit_body_whitespace() {
        // given / when
        let body = body_of("Subject\n\nBody. \t\n\n");
        // then
        assert_eq!(body.as_deref(), Some("Body."));
    }

    #[test]
    fn should_normalize_crlf_commit_message_lines() {
        // given / when
        let body = body_of("Subject\r\n\r\nFirst.\r\n\r\nSecond.\r\n");
        // then
        assert_eq!(body.as_deref(), Some("First.\n\nSecond."));
    }

    #[test]
    fn should_split_the_subject_from_the_message() {
        // given / when / then
        assert_eq!(split_commit_message(""), ("", None));
        assert_eq!(split_commit_message("Subject"), ("Subject", None));
        assert_eq!(
            split_commit_message("Subject\r\n\r\nBody\r\n"),
            ("Subject", Some("Body".to_string()))
        );
        assert_eq!(
            split_commit_message("\nBody"),
            ("", Some("Body".to_string()))
        );
    }

    #[test]
    fn slice_context_lines_expands_tabs() {
        let content = "fn main() {\n\tprintln!(\"hi\");\n}";

        let lines = slice_context_lines(content, 2, 2);

        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].content, "    println!(\"hi\");");
    }

    fn vue_diff_file(
        idx: usize,
        deleted_line: &str,
        added_line: &str,
        target_line: u32,
    ) -> DiffFile {
        use crate::model::diff_types::{DiffHunk, DiffLine, FileStatus, LineOrigin};
        let path = PathBuf::from(format!("Comp{idx}.vue"));
        let hunk = DiffHunk {
            header: format!("@@ -{target_line} +{target_line} @@"),
            lines: vec![
                DiffLine {
                    origin: LineOrigin::Deletion,
                    content: deleted_line.to_string(),
                    old_lineno: Some(target_line),
                    new_lineno: None,
                    raw_content: None,
                    highlighted_spans: None,
                    stage: None,
                },
                DiffLine {
                    origin: LineOrigin::Addition,
                    content: added_line.to_string(),
                    old_lineno: None,
                    new_lineno: Some(target_line),
                    raw_content: None,
                    highlighted_spans: None,
                    stage: None,
                },
            ],
            old_start: target_line,
            old_count: 1,
            new_start: target_line,
            new_count: 1,
        };
        DiffFile {
            old_path: Some(path.clone()),
            new_path: Some(path),
            status: FileStatus::Modified,
            hunks: vec![hunk],
            is_binary: false,
            is_too_large: false,
            is_commit_message: false,
            content_hash: 0,
        }
    }

    fn make_vue_file(idx: usize) -> (DiffFile, String, String) {
        let deleted = format!("const msg{idx} = ref('hi-{idx}')");
        let added = format!("const msg{idx} = ref('hello-{idx}')");
        let old = format!(
            "<template>\n  <div>{{{{ msg{idx} }}}}</div>\n</template>\n\n<script setup>\n\
             import {{ ref }} from 'vue'\n{deleted}\nconst other = 1\n</script>\n"
        );
        let new = format!(
            "<template>\n  <div>{{{{ msg{idx} }}}}</div>\n</template>\n\n<script setup>\n\
             import {{ ref }} from 'vue'\n{added}\nconst other = 1\n</script>\n"
        );
        let file = vue_diff_file(idx, &deleted, &added, 7);
        (file, old, new)
    }

    fn highlight_n_vue_files(n: usize) -> Vec<DiffFile> {
        use crate::syntax::SyntaxHighlighter;

        let mut files = Vec::with_capacity(n);
        let mut content_map: HashMap<PathBuf, (String, String)> = HashMap::new();
        for i in 0..n {
            let (file, old, new) = make_vue_file(i);
            let path = file.new_path.clone().unwrap();
            content_map.insert(path, (old, new));
            files.push(file);
        }

        let highlighter = SyntaxHighlighter::default();
        enhance_with_full_file_highlight(
            &mut files,
            &highlighter,
            |p| content_map.get(p).map(|(o, _)| o.clone()),
            |p| content_map.get(p).map(|(_, n)| n.clone()),
        );
        files
    }

    fn assert_all_lines_highlighted(files: &[DiffFile]) {
        for (i, file) in files.iter().enumerate() {
            for line in &file.hunks[0].lines {
                let spans = line.highlighted_spans.as_ref().unwrap_or_else(|| {
                    panic!(
                        "file {i} line {:?} should have highlighted spans",
                        line.content
                    )
                });
                let unique_fgs: std::collections::HashSet<_> =
                    spans.iter().filter_map(|(s, _)| s.fg).collect();
                assert!(
                    unique_fgs.len() > 1,
                    "file {i} line {:?} should have multiple distinct fg colors, got {unique_fgs:?}",
                    line.content
                );
            }
        }
    }

    #[test]
    fn enhance_full_file_highlight_serial_path_one_file() {
        // Single file takes the serial branch in highlight_jobs_parallel.
        let files = highlight_n_vue_files(1);
        assert_all_lines_highlighted(&files);
    }

    #[test]
    fn enhance_full_file_highlight_parallel_path_many_files() {
        // 12 files exceeds typical parallelism, forcing chunked thread::scope.
        let files = highlight_n_vue_files(12);
        assert_eq!(files.len(), 12);
        assert_all_lines_highlighted(&files);
    }

    fn synth_vue_file(idx: usize) -> (DiffFile, String, String) {
        let mut html = String::from("<template>\n  <div class=\"app\">\n");
        for i in 0..80 {
            html.push_str(&format!("    <span class=\"item-{i}\">item {i}</span>\n"));
        }
        html.push_str("  </div>\n</template>\n\n");

        let mut script =
            String::from("<script setup lang=\"ts\">\nimport { ref, computed } from 'vue'\n\n");
        for i in 0..90 {
            script.push_str(&format!("const value{i} = ref({i})\n"));
        }
        script.push_str("</script>\n\n");

        let mut style = String::from("<style scoped>\n");
        for i in 0..30 {
            style.push_str(&format!(".item-{i} {{ color: rgb({i}, 0, 0); }}\n"));
        }
        style.push_str("</style>\n");

        let old = format!("{html}{script}{style}");
        let new = old.replace("const value0 = ref(0)", "const value0 = ref(42)");

        let target_line = new
            .lines()
            .position(|l| l.starts_with("const value0 = ref(42)"))
            .expect("synth content must contain target line") as u32
            + 1;
        let file = vue_diff_file(
            idx,
            "const value0 = ref(0)",
            "const value0 = ref(42)",
            target_line,
        );
        (file, old, new)
    }

    /// Manual bench: parallel vs serial highlight at realistic scales.
    /// Run with: `cargo test --release vcs::tests::bench_highlight_parallel_vs_serial -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn bench_highlight_parallel_vs_serial() {
        use crate::syntax::SyntaxHighlighter;
        use std::time::Instant;

        let highlighter = SyntaxHighlighter::default();
        let scales = [1usize, 5, 12, 25, 50];
        let runs = 5;

        for &n in &scales {
            let mut files_template = Vec::with_capacity(n);
            let mut content_map: HashMap<PathBuf, (String, String)> = HashMap::new();
            for i in 0..n {
                let (file, old, new) = synth_vue_file(i);
                content_map.insert(file.new_path.clone().unwrap(), (old, new));
                files_template.push(file);
            }

            let jobs: Vec<HighlightJob> = files_template
                .iter()
                .enumerate()
                .map(|(idx, f)| {
                    let path = f.new_path.clone().unwrap();
                    let (old, new) = content_map.get(&path).unwrap();
                    HighlightJob {
                        file_idx: idx,
                        syntax_path: path,
                        old_content: Some(old.clone()),
                        new_content: Some(new.clone()),
                        old_last_line: last_hunk_line(f, |line| line.old_lineno),
                        new_last_line: last_hunk_line(f, |line| line.new_lineno),
                    }
                })
                .collect();

            // Warmup
            let _ = highlight_jobs_parallel(&jobs, &highlighter);

            let mut par_total = std::time::Duration::ZERO;
            for _ in 0..runs {
                let t = Instant::now();
                let _ = highlight_jobs_parallel(&jobs, &highlighter);
                par_total += t.elapsed();
            }
            let par_mean = par_total / runs as u32;

            let mut ser_total = std::time::Duration::ZERO;
            for _ in 0..runs {
                let t = Instant::now();
                let _: Vec<HighlightResult> = jobs
                    .iter()
                    .map(|j| highlight_single_job(j, &highlighter))
                    .collect();
                ser_total += t.elapsed();
            }
            let ser_mean = ser_total / runs as u32;

            let speedup = ser_mean.as_secs_f64() / par_mean.as_secs_f64().max(1e-9);
            println!(
                "N={n:>3}: serial={ser_mean:>10.2?}  parallel={par_mean:>10.2?}  speedup={speedup:.2}x"
            );
        }
    }

    /// A container-grammar file whose grammar state carries across lines (block
    /// comments, multi-line strings, embedded blocks), 122 to 130 lines long.
    fn cutoff_content(ext: &str) -> String {
        let (head, block, tail) = match ext {
            "vue" => (
                "<template>\n  <div>{{ msg }}</div>\n</template>\n<script setup lang=\"ts\">\n",
                "/* comment #\n   still comment */\nconst a# = `multi\nline ${a}`\nfunction f#(x: number) { return x + # }\n",
                "</script>\n<style scoped>\n.a { color: red; }\n</style>\n",
            ),
            "svelte" => (
                "<script lang=\"ts\">\n  import { onMount } from 'svelte'\n",
                "/* comment #\n   still comment */\nconst a# = `multi\nline ${a}`\nfunction f#(x: number) { return x + # }\n",
                "</script>\n{#if a0}\n  <p class=\"a\">{a0}</p>\n{/if}\n",
            ),
            "php" => (
                "<html>\n<body>\n<?php\nnamespace App;\n",
                "/* comment #\n   still comment */\n$a# = \"multi\nline $b\";\nfunction f#($x) { return $x + #; }\n",
                "?>\n<p class=\"a\"><?= $a0 ?></p>\n</body>\n",
            ),
            "erb" => (
                "<html>\n<body>\n",
                "<!-- comment #\n     still comment -->\n<% a# = \"multi\nline #{b}\" %>\n<p class=\"c#\"><%= a# %></p>\n",
                "</body>\n</html>\n",
            ),
            other => panic!("no fixture for {other}"),
        };
        let mut content = head.to_string();
        for i in 0..24 {
            content.push_str(&block.replace('#', &i.to_string()));
        }
        content.push_str(tail);
        content
    }

    fn cutoff_file(
        ext: &str,
        old: bool,
        new: bool,
        lines: Vec<(LineOrigin, Option<u32>, Option<u32>, String)>,
    ) -> DiffFile {
        let path = PathBuf::from(format!("cutoff.{ext}"));
        let mut file = vue_diff_file(0, "", "", 1);
        file.old_path = old.then(|| path.clone());
        file.new_path = new.then_some(path);
        file.hunks[0].lines = lines
            .into_iter()
            .map(|(origin, old_lineno, new_lineno, content)| DiffLine {
                origin,
                content,
                raw_content: None,
                old_lineno,
                new_lineno,
                highlighted_spans: None,
                stage: None,
            })
            .collect();
        file
    }

    /// Cut-off highlighting must give every hunk line the spans that parsing
    /// both sides to EOF gives it.
    fn assert_matches_full_highlight(mut file: DiffFile, old: &str, new: &str) {
        let highlighter = SyntaxHighlighter::default();
        let path = file.new_path.clone().or(file.old_path.clone()).unwrap();
        let full = |content: &str| {
            let lines: Vec<String> = content.lines().map(tabify).collect();
            highlighter.highlight_file_lines(&path, &lines).unwrap()
        };
        let mut expected = file.clone();
        apply_full_file_spans(
            &mut expected,
            &highlighter,
            Some(&full(old)),
            Some(&full(new)),
        );

        enhance_with_full_file_highlight(
            std::slice::from_mut(&mut file),
            &highlighter,
            |_| Some(old.to_string()),
            |_| Some(new.to_string()),
        );

        for (line, want) in file.hunks[0].lines.iter().zip(&expected.hunks[0].lines) {
            assert!(want.highlighted_spans.is_some(), "{path:?}: {want:?}");
            assert_eq!(
                line.highlighted_spans, want.highlighted_spans,
                "{path:?} line {:?}/{:?}",
                line.old_lineno, line.new_lineno
            );
        }
    }

    #[test]
    fn container_highlight_cutoff_matches_full_highlight() {
        for ext in ["vue", "svelte", "php", "erb"] {
            let new = cutoff_content(ext);
            let new_lines: Vec<&str> = new.lines().collect();
            let total = new_lines.len() as u32;

            // Early, mid-file and last-line changes, each with context above.
            for changed in [8, total / 2, total] {
                let before = new_lines[changed as usize - 1];
                let old_line = format!("{before} old");
                let mut old_lines = new_lines.clone();
                old_lines[changed as usize - 1] = &old_line;
                let old = format!("{}\n", old_lines.join("\n"));
                let context = new_lines[changed as usize - 2].to_string();
                let file = cutoff_file(
                    ext,
                    true,
                    true,
                    vec![
                        (
                            LineOrigin::Context,
                            Some(changed - 1),
                            Some(changed - 1),
                            context,
                        ),
                        (LineOrigin::Deletion, Some(changed), None, old_line.clone()),
                        (
                            LineOrigin::Addition,
                            None,
                            Some(changed),
                            before.to_string(),
                        ),
                    ],
                );
                assert_matches_full_highlight(file, &old, &new);
            }

            // Added-only and deleted-only files.
            for added in [true, false] {
                let lines = (1..)
                    .zip(&new_lines)
                    .map(|(n, content)| {
                        let content = content.to_string();
                        if added {
                            (LineOrigin::Addition, None, Some(n), content)
                        } else {
                            (LineOrigin::Deletion, Some(n), None, content)
                        }
                    })
                    .collect();
                let file = cutoff_file(ext, !added, added, lines);
                assert_matches_full_highlight(file, &new, &new);
            }
        }
    }

    #[test]
    fn container_highlight_stops_at_the_last_hunk_line() {
        let highlighter = SyntaxHighlighter::default();
        let content = cutoff_content("php");

        let lines = highlight_content(&highlighter, Path::new("a.php"), &content, 7).unwrap();

        assert_eq!(lines.len(), 7);
    }

    #[test]
    fn container_highlight_skips_a_side_with_no_hunk_lines() {
        let new = cutoff_content("vue");
        for (origin, old_lineno, new_lineno, fetched) in [
            (LineOrigin::Addition, None, Some(1), (false, true)),
            (LineOrigin::Deletion, Some(1), None, (true, false)),
        ] {
            let line = (origin, old_lineno, new_lineno, "<template>".to_string());
            let mut file = cutoff_file("vue", true, true, vec![line]);
            let (mut fetched_old, mut fetched_new) = (false, false);

            enhance_with_full_file_highlight(
                std::slice::from_mut(&mut file),
                &SyntaxHighlighter::default(),
                |_| {
                    fetched_old = true;
                    Some(new.clone())
                },
                |_| {
                    fetched_new = true;
                    Some(new.clone())
                },
            );

            assert_eq!((fetched_old, fetched_new), fetched);
            assert!(file.hunks[0].lines[0].highlighted_spans.is_some());
        }
    }

    #[test]
    fn enhance_full_file_highlight_results_match_input_order() {
        // Each file's highlighted spans must land on that file's hunk lines,
        // not a neighbour's. Distinguishable by line content.
        let files = highlight_n_vue_files(6);
        assert_eq!(files.len(), 6);
        for (i, file) in files.iter().enumerate() {
            let path = file.new_path.as_ref().unwrap();
            assert_eq!(path.to_str().unwrap(), format!("Comp{i}.vue"));
            let deleted = file
                .hunks
                .iter()
                .flat_map(|h| &h.lines)
                .find(|l| l.origin == crate::model::diff_types::LineOrigin::Deletion)
                .expect("deletion line");
            let deleted_spans = deleted
                .highlighted_spans
                .as_ref()
                .unwrap_or_else(|| panic!("file {i} deletion unhighlighted"));
            let deleted_text: String = deleted_spans.iter().map(|(_, s)| s.as_str()).collect();
            assert_eq!(deleted_text, format!("const msg{i} = ref('hi-{i}')"));

            let added = file
                .hunks
                .iter()
                .flat_map(|h| &h.lines)
                .find(|l| l.origin == crate::model::diff_types::LineOrigin::Addition)
                .expect("addition line");
            let added_spans = added
                .highlighted_spans
                .as_ref()
                .unwrap_or_else(|| panic!("file {i} addition unhighlighted"));
            let added_text: String = added_spans.iter().map(|(_, s)| s.as_str()).collect();
            assert_eq!(added_text, format!("const msg{i} = ref('hello-{i}')"));
        }
    }

    #[test]
    fn should_calculate_gap_before_first_hunk() {
        // given
        let current_start = 10;

        // when
        let gap = calculate_gap(None, current_start);

        // then
        assert_eq!(gap, 9); // Lines 1-9 are hidden
    }

    #[test]
    fn should_calculate_gap_between_hunks() {
        // given
        let prev_start = 5;
        let prev_count = 3; // Hunk covers lines 5-7
        let current_start = 15;

        // when
        let gap = calculate_gap(Some((&prev_start, &prev_count)), current_start);

        // then
        assert_eq!(gap, 7); // Lines 8-14 are hidden
    }

    #[test]
    fn should_return_zero_for_adjacent_hunks() {
        // given
        let prev_start = 5;
        let prev_count = 3; // Hunk covers lines 5-7
        let current_start = 8; // Starts immediately after

        // when
        let gap = calculate_gap(Some((&prev_start, &prev_count)), current_start);

        // then
        assert_eq!(gap, 0);
    }

    #[test]
    fn should_handle_overlapping_hunks() {
        // given
        let prev_start = 5;
        let prev_count = 10; // Hunk covers lines 5-14
        let current_start = 12; // Overlaps (shouldn't happen in practice)

        // when
        let gap = calculate_gap(Some((&prev_start, &prev_count)), current_start);

        // then
        assert_eq!(gap, 0); // saturating_sub prevents underflow
    }

    fn header_hunk(old_start: u32, old_count: u32, new_start: u32, new_count: u32) -> DiffHunk {
        DiffHunk {
            header: format!("@@ -{old_start},{old_count} +{new_start},{new_count} @@"),
            lines: Vec::new(),
            old_start,
            old_count,
            new_start,
            new_count,
        }
    }

    #[test]
    fn should_treat_zero_count_hunk_starts_as_line_before_hunk() {
        let deleted = header_hunk(3, 1, 2, 0);
        assert_eq!(first_new_line_after(&deleted), 3);
        assert_eq!(last_new_line_before(&deleted), 2);
        assert_eq!(first_old_line_after(&deleted), 4);
        assert_eq!(last_old_line_before(&deleted), 2);
        assert_eq!(offset_after_hunk(&deleted), -1);

        let added = header_hunk(2, 0, 3, 2);
        assert_eq!(first_new_line_after(&added), 5);
        assert_eq!(last_new_line_before(&added), 2);
        assert_eq!(first_old_line_after(&added), 3);
        assert_eq!(last_old_line_before(&added), 2);
        assert_eq!(offset_after_hunk(&added), 2);

        let normal = header_hunk(5, 3, 7, 3);
        assert_eq!(first_new_line_after(&normal), 10);
        assert_eq!(last_new_line_before(&normal), 6);
        assert_eq!(first_old_line_after(&normal), 8);
        assert_eq!(last_old_line_before(&normal), 4);
        assert_eq!(offset_after_hunk(&normal), 2);
    }

    #[test]
    fn should_count_gaps_around_zero_count_hunks() {
        let deleted = header_hunk(3, 1, 2, 0);
        assert_eq!(gap_before_hunk(None, &deleted), 2);
        assert_eq!(
            gap_before_hunk(Some(&deleted), &header_hunk(10, 2, 9, 2)),
            6
        );

        let emptied = header_hunk(1, 10, 0, 0);
        assert_eq!(gap_before_hunk(None, &emptied), 0);
        assert_eq!(eof_gap_after_hunk(&emptied, 0), 0);

        let top_deleted = header_hunk(1, 1, 0, 0);
        assert_eq!(gap_before_hunk(None, &top_deleted), 0);
        assert_eq!(eof_gap_after_hunk(&top_deleted, 9), 9);

        let added = header_hunk(2, 0, 3, 2);
        assert_eq!(gap_before_hunk(None, &added), 2);
        assert_eq!(eof_gap_after_hunk(&added, 12), 8);
    }
}
