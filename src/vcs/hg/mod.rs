use std::borrow::Cow;
use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Command;

use chrono::{TimeZone, Utc};

use crate::error::{Result, TuicrError};
use crate::model::{DiffFile, DiffLine, FileStatus};
use crate::syntax::SyntaxHighlighter;
use crate::vcs::diff_parser;
use crate::vcs::git::raw::{
    FileMetadata, pair_metadata_with_patch, path_buf_from_bytes, split_patch_blocks,
};
use crate::vcs::traits::{
    CommitInfo, DiffWhitespaceMode, ResolvedRevisionRange, RevisionDiffTarget, VcsBackend, VcsInfo,
    VcsType, WorkingCopyModel,
};
use crate::vcs::whitespace::{WhitespaceComparison, materialize_diff};
use crate::vcs::{
    BATCH_BOUNDARY, apply_container_full_file_highlight, decode_json_field, parse_batched_files,
    path_from_line_output, slice_context_lines, split_commit_message,
};

/// Split an hg description into (summary, optional body). Only a description
/// with no first line at all gets the placeholder.
fn summary_and_body(desc: &str) -> (String, Option<String>) {
    if desc.is_empty() {
        return ("(no message)".to_string(), None);
    }
    let (subject, body) = split_commit_message(desc);
    (subject.to_string(), body)
}

/// Mercurial backend implementation using hg CLI commands
pub struct HgBackend {
    info: VcsInfo,
    whitespace_mode: DiffWhitespaceMode,
}

impl HgBackend {
    /// Discover a Mercurial repository from the current directory
    pub fn discover(whitespace_mode: DiffWhitespaceMode) -> Result<Self> {
        // Use `hg root` to find the repository root
        // This handles being called from subdirectories
        let root_output = Command::new("hg")
            .args(["root"])
            .output()
            .map_err(|e| TuicrError::VcsCommand(format!("Failed to run hg: {}", e)))?;

        if !root_output.status.success() {
            return Err(TuicrError::NotARepository);
        }

        let root_path = path_from_line_output(&root_output.stdout);

        Self::from_path(root_path, whitespace_mode)
    }

    /// Discover a Mercurial repository from `path` rather than the current directory.
    pub(crate) fn discover_from(path: &Path, whitespace_mode: DiffWhitespaceMode) -> Result<Self> {
        let root_output = Command::new("hg")
            .args(["root"])
            .current_dir(path)
            .output()
            .map_err(|e| TuicrError::VcsCommand(format!("Failed to run hg: {}", e)))?;

        if !root_output.status.success() {
            return Err(TuicrError::NotARepository);
        }

        let root_path = path_from_line_output(&root_output.stdout);

        Self::from_path(root_path, whitespace_mode)
    }

    /// Create backend from a known path (used by discover and tests)
    fn from_path(root_path: PathBuf, whitespace_mode: DiffWhitespaceMode) -> Result<Self> {
        // Canonicalize to resolve symlinks (e.g., /var -> /private/var on macOS)
        let root_path = root_path.canonicalize().unwrap_or(root_path);

        // Get current revision info
        let head_commit = run_hg_command(&root_path, ["id", "-i"])
            .map(|s| s.trim().trim_end_matches('+').to_string())
            .unwrap_or_else(|_| "unknown".to_string());

        let branch_name = run_hg_command(&root_path, ["branch"])
            .ok()
            .map(|s| s.trim().to_string());

        let info = VcsInfo {
            root_path,
            head_commit,
            branch_name,
            vcs_type: VcsType::Mercurial,
        };

        Ok(Self {
            info,
            whitespace_mode,
        })
    }

    fn diff_args<'a>(comparison: WhitespaceComparison, args: &'a [&'a str]) -> Cow<'a, [&'a str]> {
        if !comparison.ignores_all() {
            return Cow::Borrowed(args);
        }

        let mut args_with_whitespace = Vec::with_capacity(args.len() + 1);
        args_with_whitespace.push(args[0]);
        args_with_whitespace.push("--ignore-all-space");
        args_with_whitespace.extend_from_slice(&args[1..]);
        Cow::Owned(args_with_whitespace)
    }

    fn load_diff(
        &self,
        diff_args: &[&str],
        highlighter: &SyntaxHighlighter,
    ) -> Result<Vec<DiffFile>> {
        materialize_diff(&self.whitespace_mode, |comparison| {
            self.load_diff_with_comparison(diff_args, comparison, highlighter)
        })
    }

    fn load_diff_with_comparison(
        &self,
        diff_args: &[&str],
        comparison: WhitespaceComparison,
        _highlighter: &SyntaxHighlighter,
    ) -> Result<Vec<DiffFile>> {
        let args = Self::diff_args(comparison, diff_args);
        let mut patch_args: Vec<&str> = args.iter().copied().collect();
        patch_args.insert(1, "--git");
        let patch = run_hg_command(&self.info.root_path, &patch_args)?;
        if patch.trim().is_empty() {
            return Err(TuicrError::NoChanges);
        }

        let status_args = hg_status_args(diff_args);
        let metadata_output = run_hg_command_bytes(&self.info.root_path, &status_args)?;
        let metadata = parse_hg_diff_metadata(&metadata_output)?;

        let patches = if metadata.len() == split_patch_blocks(patch.as_bytes()).len() {
            pair_metadata_with_patch(metadata, patch.as_bytes())?
        } else {
            // `hg status` has no whitespace-filter option. If the requested
            // diff hides only some whitespace-only files, ask hg for each
            // exact structured path and retain the non-empty patches.
            let mut patches = Vec::new();
            for file in metadata {
                let path = file
                    .new_path
                    .as_deref()
                    .or(file.old_path.as_deref())
                    .ok_or_else(|| {
                        TuicrError::VcsCommand(
                            "Mercurial status entry has neither an old nor a new path".into(),
                        )
                    })?;
                let pattern = hg_path_pattern(path);
                let mut file_args: Vec<&OsStr> = patch_args.iter().map(OsStr::new).collect();
                file_args.push(&pattern);
                let file_patch = run_hg_command(&self.info.root_path, file_args)?;
                if !file_patch.trim().is_empty() {
                    patches.extend(pair_metadata_with_patch(vec![file], file_patch.as_bytes())?);
                }
            }
            patches
        };

        diff_parser::parse_file_patches(patches)
    }

    fn cat(&self, rev: &str, path: &Path) -> Result<String> {
        let pattern = hg_path_pattern(path);
        let args = [
            OsStr::new("cat"),
            OsStr::new("-r"),
            OsStr::new(rev),
            &pattern,
        ];
        run_hg_command(&self.info.root_path, args)
    }

    /// The first parent of `commit`, or `null` for a root commit. `p1` names a
    /// single revision even for a merge. An unknown commit is an error: diffing
    /// it against `null` would list every file as added.
    fn first_parent_or_null(&self, commit: &str) -> Result<String> {
        let revset = format!("p1({commit})");
        let parent = run_hg_command(
            &self.info.root_path,
            ["log", "-r", &revset, "--template", "{node|short}"],
        )?;
        Ok(match parent.trim() {
            "" => "null".to_string(),
            parent => parent.to_string(),
        })
    }
}

/// One commit: id, short id, description, author and date. U+0000 separates
/// fields and U+0001 ends a record, so free text is printed as JSON, which
/// escapes both.
const COMMIT_INFO_TEMPLATE: &str =
    "{node}\\x00{node|short}\\x00{desc|json}\\x00{author|user|json}\\x00{date|hgdate}\\x01";

/// Parse the output of [`COMMIT_INFO_TEMPLATE`].
fn parse_commit_records(output: &str) -> Result<Vec<CommitInfo>> {
    output
        .split_terminator('\x01')
        .map(|record| {
            let fields: Vec<&str> = record.split('\x00').collect();
            let [id, short_id, desc, author, date] = fields[..] else {
                return Err(TuicrError::VcsCommand(format!(
                    "invalid hg log record: expected 5 fields, got {}",
                    fields.len()
                )));
            };
            let (summary, body) = summary_and_body(&decode_json_field(desc)?);
            // hgdate is "unix_timestamp timezone_offset"
            let time = date
                .split_whitespace()
                .next()
                .and_then(|seconds| seconds.parse::<i64>().ok())
                .and_then(|seconds| Utc.timestamp_opt(seconds, 0).single())
                .ok_or_else(|| {
                    TuicrError::VcsCommand(format!("invalid date `{date}` in hg log for {id}"))
                })?;
            Ok(CommitInfo {
                id: id.to_string(),
                short_id: short_id.to_string(),
                branch_name: None,
                summary,
                body,
                author: decode_json_field(author)?,
                time,
            })
        })
        .collect()
}

fn hg_status_args<'a>(diff_args: &'a [&'a str]) -> Vec<&'a str> {
    let mut args = vec![
        "status",
        "--modified",
        "--added",
        "--removed",
        "--deleted",
        "--copies",
        "-0",
    ];
    let mut index = 1;
    while index < diff_args.len() {
        if matches!(diff_args[index], "-r" | "--rev")
            && let Some(revision) = diff_args.get(index + 1)
        {
            args.extend(["--rev", *revision]);
            index += 2;
        } else {
            index += 1;
        }
    }
    args
}

fn parse_hg_diff_metadata(output: &[u8]) -> Result<Vec<FileMetadata>> {
    #[derive(Debug)]
    struct Entry {
        status: u8,
        path: PathBuf,
        copy_source: Option<PathBuf>,
    }

    let mut entries: Vec<Entry> = Vec::new();
    for record in output.split(|byte| *byte == 0).filter(|r| !r.is_empty()) {
        if record.len() < 3 || record[1] != b' ' {
            return Err(TuicrError::VcsCommand(
                "invalid NUL-delimited Mercurial status record".into(),
            ));
        }
        if record[0] == b' ' {
            let previous = entries.last_mut().ok_or_else(|| {
                TuicrError::VcsCommand(
                    "Mercurial copy-source record has no preceding target".into(),
                )
            })?;
            previous.copy_source = Some(path_buf_from_bytes(&record[2..]));
        } else {
            entries.push(Entry {
                status: record[0],
                path: path_buf_from_bytes(&record[2..]),
                copy_source: None,
            });
        }
    }

    let removed: std::collections::HashSet<PathBuf> = entries
        .iter()
        .filter(|entry| matches!(entry.status, b'R' | b'!'))
        .map(|entry| entry.path.clone())
        .collect();
    let copied_sources: std::collections::HashSet<PathBuf> = entries
        .iter()
        .filter_map(|entry| entry.copy_source.clone())
        .collect();

    let mut metadata = entries
        .into_iter()
        .filter_map(|entry| {
            let metadata = match entry.status {
                b'M' => Some(FileMetadata {
                    old_path: Some(entry.path.clone()),
                    new_path: Some(entry.path),
                    status: FileStatus::Modified,
                }),
                b'A' => match entry.copy_source {
                    Some(source) => Some(FileMetadata {
                        status: if removed.contains(&source) {
                            FileStatus::Renamed
                        } else {
                            FileStatus::Copied
                        },
                        old_path: Some(source),
                        new_path: Some(entry.path),
                    }),
                    None => Some(FileMetadata {
                        old_path: None,
                        new_path: Some(entry.path),
                        status: FileStatus::Added,
                    }),
                },
                b'R' | b'!' if copied_sources.contains(&entry.path) => None,
                b'R' | b'!' => Some(FileMetadata {
                    old_path: Some(entry.path),
                    new_path: None,
                    status: FileStatus::Deleted,
                }),
                _ => None,
            };
            metadata.map(Ok)
        })
        .collect::<Result<Vec<_>>>()?;

    // `hg status` groups by status class, while `hg diff --git` orders patches
    // by raw path bytes (destination path, or source path for deletions).
    // Pairing is positional, so match that order; `Path::cmp` compares by
    // component and would disagree (`a/x` < `a-b/x`).
    metadata.sort_by(|left, right| hg_sort_key(left).cmp(&hg_sort_key(right)));
    Ok(metadata)
}

fn hg_sort_key(file: &FileMetadata) -> Option<&[u8]> {
    file.new_path
        .as_deref()
        .or(file.old_path.as_deref())
        .map(|path| path.as_os_str().as_encoded_bytes())
}

impl VcsBackend for HgBackend {
    fn info(&self) -> &VcsInfo {
        &self.info
    }

    fn working_copy_model(&self) -> WorkingCopyModel {
        WorkingCopyModel::WorkingCopy
    }

    fn get_working_tree_diff(&self, highlighter: &SyntaxHighlighter) -> Result<Vec<DiffFile>> {
        let mut files = self.load_diff(&["diff"], highlighter)?;
        apply_container_full_file_highlight(
            &self.info.root_path,
            ".",
            None,
            &mut files,
            highlighter,
            hg_cat_batch,
        )?;
        Ok(files)
    }

    fn fetch_context_lines(
        &self,
        file_path: &Path,
        file_status: FileStatus,
        ref_commit: Option<&str>,
        start_line: u32,
        end_line: u32,
    ) -> Result<Vec<DiffLine>> {
        if start_line > end_line || start_line == 0 {
            return Ok(Vec::new());
        }

        let content = if let Some(commit) = ref_commit {
            self.cat(commit, file_path)?
        } else if file_status == FileStatus::Deleted {
            self.cat(".", file_path)?
        } else {
            crate::vcs::read_workdir_file(&self.info.root_path, file_path).ok_or_else(|| {
                TuicrError::VcsCommand(format!(
                    "failed to read {} from the working tree",
                    file_path.to_string_lossy()
                ))
            })?
        };

        Ok(slice_context_lines(&content, start_line, end_line))
    }

    fn file_line_count(
        &self,
        file_path: &Path,
        file_status: FileStatus,
        ref_commit: Option<&str>,
    ) -> Result<u32> {
        let content = if let Some(commit) = ref_commit {
            self.cat(commit, file_path)?
        } else if file_status == FileStatus::Deleted {
            self.cat(".", file_path)?
        } else {
            crate::vcs::read_workdir_file(&self.info.root_path, file_path).ok_or_else(|| {
                TuicrError::VcsCommand(format!(
                    "failed to read {} from the working tree",
                    file_path.to_string_lossy()
                ))
            })?
        };
        Ok(content.lines().count() as u32)
    }

    fn resolve_revision_range(&self, revisions: &str) -> Result<ResolvedRevisionRange<'static>> {
        // Use hg log to resolve the revset to commit hashes.
        //
        // `hg log -r <revset>` preserves the order of the revset itself, so an
        // ascending range like `a:b` prints oldest-first while a descending one
        // prints newest-first (and a plain `hg log` walk is newest-first too).
        // Downstream code needs an unambiguous oldest-first list, so wrap the
        // user's revset in `sort(..., rev)` and let Mercurial order the output
        // by revision number instead of guessing from the revset direction.
        let sorted_revset = format!("sort({revisions}, rev)");
        let revset_to_nodes = |revset: &str| {
            run_hg_command(
                &self.info.root_path,
                ["log", "-r", revset, "--template", "{node}\\n"],
            )
        };

        let output = match revset_to_nodes(&sorted_revset) {
            Ok(output) => output,
            // hg points parse errors at the exact string it received, so re-run
            // with the user's own revset to report against what they typed.
            Err(wrapped_error) => match revset_to_nodes(revisions) {
                Err(raw_error) => return Err(raw_error),
                // the wrapped revset failed, but the raw one succeeded; the
                // wrapper itself is the problem, so report the wrapped error.
                Ok(_) => return Err(wrapped_error),
            },
        };

        let commit_ids: Vec<String> = output
            .lines()
            .map(|l| l.trim())
            .filter(|l| !l.is_empty())
            .map(|l| l.to_string())
            .collect();

        if commit_ids.is_empty() {
            return Err(TuicrError::NoChanges);
        }

        Ok(ResolvedRevisionRange::from_owned_commit_ids(
            commit_ids,
            RevisionDiffTarget::CommitList,
        ))
    }

    fn get_recent_commits(&self, offset: usize, limit: usize) -> Result<Vec<CommitInfo>> {
        // hg log doesn't have a --skip option, so we fetch offset+limit commits
        // and skip the first `offset` in Rust code
        let fetch_count = offset + limit;
        let output = run_hg_command(
            &self.info.root_path,
            [
                "log",
                "-l",
                &fetch_count.to_string(),
                "--template",
                COMMIT_INFO_TEMPLATE,
            ],
        )?;

        let commits = parse_commit_records(&output)?;
        Ok(commits.into_iter().skip(offset).collect())
    }

    fn get_commit_range_diff(
        &self,
        revision_range: &ResolvedRevisionRange<'_>,
        highlighter: &SyntaxHighlighter,
    ) -> Result<Vec<DiffFile>> {
        let commit_ids = &revision_range.commit_ids;
        if commit_ids.is_empty() {
            return Err(TuicrError::NoChanges);
        }

        // commit_ids are ordered from oldest to newest
        //
        // Note on Sapling/Mercurial compatibility:
        // - Sapling (Meta's hg fork) has issues with full 40-char hashes in certain operations
        // - We use 12-char short hashes which work with both standard Mercurial and Sapling
        // - The p1() revset is used to find the first parent commit for diffing
        let oldest = &commit_ids[0];
        let oldest_short = if oldest.len() > 12 {
            &oldest[..12]
        } else {
            oldest.as_str()
        };

        let newest = commit_ids.last().unwrap();
        let newest_short = if newest.len() > 12 {
            &newest[..12]
        } else {
            newest.as_str()
        };

        let from_rev = self.first_parent_or_null(oldest_short)?;

        let diff_args = ["diff", "-r", &from_rev, "-r", newest_short];
        let mut files = self.load_diff(&diff_args, highlighter)?;
        apply_container_full_file_highlight(
            &self.info.root_path,
            &from_rev,
            Some(newest_short),
            &mut files,
            highlighter,
            hg_cat_batch,
        )?;
        Ok(files)
    }

    fn get_commits_info(&self, ids: &[String]) -> Result<Vec<CommitInfo>> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        // Use hg log with a revset matching the given IDs
        let revset = ids
            .iter()
            .map(|id| {
                if id.len() > 12 {
                    &id[..12]
                } else {
                    id.as_str()
                }
            })
            .collect::<Vec<_>>()
            .join(" | ");
        let output = run_hg_command(
            &self.info.root_path,
            ["log", "-r", &revset, "--template", COMMIT_INFO_TEMPLATE],
        )?;

        let mut by_id: HashMap<String, CommitInfo> = parse_commit_records(&output)?
            .into_iter()
            .map(|commit| (commit.id.clone(), commit))
            .collect();

        // Return in input order
        Ok(ids.iter().filter_map(|id| by_id.remove(id)).collect())
    }

    fn get_working_tree_with_commits_diff(
        &self,
        commit_ids: &[String],
        highlighter: &SyntaxHighlighter,
    ) -> Result<Vec<DiffFile>> {
        if commit_ids.is_empty() {
            return Err(TuicrError::NoChanges);
        }

        // commit_ids are ordered from oldest to newest
        let oldest = &commit_ids[0];
        let oldest_short = if oldest.len() > 12 {
            &oldest[..12]
        } else {
            oldest.as_str()
        };

        let from_rev = self.first_parent_or_null(oldest_short)?;

        let diff_args = ["diff", "-r", &from_rev];
        let mut files = self.load_diff(&diff_args, highlighter)?;
        apply_container_full_file_highlight(
            &self.info.root_path,
            &from_rev,
            None,
            &mut files,
            highlighter,
            hg_cat_batch,
        )?;
        Ok(files)
    }
}

/// Render `path` as an hg file pattern that matches it and nothing else.
///
/// hg treats positional file arguments as patterns. The default notation is
/// verbatim, so most names survive unquoted, but a name that happens to start
/// with a pattern prefix (`re:`, `glob:`, `set:`, `listfile:`, ...) is silently
/// reinterpreted -- `hg cat -r . 're:weird.txt'` matches nothing, and a name
/// like `re:.*` would match every file in the repo. The `path:` prefix pins the
/// rest of the argument to a verbatim repository-root-relative path, so nothing
/// after it needs escaping. This is the hg analogue of `jj_fileset_arg`; see
/// <https://github.com/agavra/tuicr/issues/602>.
///
/// The path keeps its raw bytes, so a name that is not UTF-8 still resolves.
fn hg_path_pattern(path: &Path) -> OsString {
    let mut pattern = OsString::from("path:");
    pattern.push(path);
    pattern
}

/// Fetch the full content of `paths` at `rev` in a single `hg cat` subprocess.
///
/// hg cat is dominated by Python startup (~280 ms) regardless of file count,
/// so batching every container file into one call is significantly faster than
/// fetching each one separately.
fn hg_cat_batch(root: &Path, rev: &str, paths: &[PathBuf]) -> Result<HashMap<PathBuf, String>> {
    if paths.is_empty() {
        return Ok(HashMap::new());
    }
    let template = format!("\n{BATCH_BOUNDARY}\n{{path}}\n{{data}}");
    let mut args: Vec<OsString> = ["cat", "-r", rev, "--template", &template]
        .map(OsString::from)
        .to_vec();
    args.extend(paths.iter().map(|path| hg_path_pattern(path)));
    let output = run_hg_command_bytes(root, &args)?;
    Ok(parse_batched_files(&output))
}

/// Run an hg command and return its stdout.
fn run_hg_command<I, S>(root: &Path, args: I) -> Result<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<std::ffi::OsStr>,
{
    Ok(String::from_utf8_lossy(&run_hg_command_bytes(root, args)?).into_owned())
}

/// Run an hg command without forcing NUL-delimited path bytes through UTF-8.
fn run_hg_command_bytes<I, S>(root: &Path, args: I) -> Result<Vec<u8>>
where
    I: IntoIterator<Item = S>,
    S: AsRef<std::ffi::OsStr>,
{
    let args: Vec<S> = args.into_iter().collect();
    let output = Command::new("hg")
        .current_dir(root)
        // tuicr reads and passes UTF-8. In another local encoding, templates
        // print text that is not valid UTF-8 or JSON.
        .env("HGENCODING", "utf-8")
        .args(args.iter().map(|arg| arg.as_ref()))
        .output()
        .map_err(|e| TuicrError::VcsCommand(format!("Failed to run hg: {}", e)))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let rendered_args = args
            .iter()
            .map(|arg| arg.as_ref().to_string_lossy())
            .collect::<Vec<_>>()
            .join(" ");
        return Err(TuicrError::VcsCommand(format!(
            "hg {} failed: {}",
            rendered_args, stderr
        )));
    }

    Ok(output.stdout)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::LineOrigin;
    use crate::vcs::RevisionDiffTarget;
    use std::fs;

    #[test]
    fn should_use_the_placeholder_only_when_there_is_no_first_line() {
        // given / when / then
        assert_eq!(summary_and_body(""), ("(no message)".to_string(), None));
        assert_eq!(summary_and_body("  \n"), ("  ".to_string(), None));
        assert_eq!(
            summary_and_body("\nBody"),
            (String::new(), Some("Body".to_string()))
        );
    }

    /// Check if hg command is available
    fn hg_available() -> bool {
        Command::new("hg")
            .arg("--version")
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
    }

    /// Discover a Mercurial repository from a specific directory
    fn discover_in(path: &Path) -> Result<HgBackend> {
        let root_output = Command::new("hg")
            .args(["root"])
            .current_dir(path)
            .output()
            .map_err(|e| TuicrError::VcsCommand(format!("Failed to run hg: {}", e)))?;

        if !root_output.status.success() {
            return Err(TuicrError::NotARepository);
        }

        let root_path = path_from_line_output(&root_output.stdout);

        HgBackend::from_path(root_path, DiffWhitespaceMode::Normal)
    }

    /// Create a temporary hg repo for testing.
    /// Returns None if hg is not available.
    fn setup_test_repo() -> Option<tempfile::TempDir> {
        if !hg_available() {
            return None;
        }

        let temp_dir = tempfile::tempdir().expect("Failed to create temp dir");
        let root = temp_dir.path();

        // Initialize hg repo
        Command::new("hg")
            .args(["init"])
            .current_dir(root)
            .output()
            .expect("Failed to init hg repo");

        // Create initial file
        fs::write(root.join("hello.txt"), "hello world\n").expect("Failed to write file");

        // Add and commit
        Command::new("hg")
            .args(["add", "hello.txt"])
            .current_dir(root)
            .output()
            .expect("Failed to add file");

        Command::new("hg")
            .args(["commit", "-m", "Initial commit"])
            .current_dir(root)
            .output()
            .expect("Failed to commit");

        // Make a modification
        fs::write(root.join("hello.txt"), "hello world\nmodified line\n")
            .expect("Failed to modify file");

        Some(temp_dir)
    }

    /// `--all-files` stays Git-only: Mercurial keeps the trait defaults.
    #[test]
    fn should_not_list_tracked_paths_for_all_files() {
        let Some(temp) = setup_test_repo() else {
            eprintln!("Skipping test: hg command not available");
            return;
        };
        let backend = discover_in(temp.path()).expect("discover hg");
        assert!(matches!(
            backend.list_tracked_paths(temp.path()),
            Err(TuicrError::UnsupportedOperation(_))
        ));
        assert_eq!(backend.short_head_id(), "none");
    }

    #[test]
    fn should_report_a_plain_working_copy_without_drafts() {
        let Some(temp) = setup_test_repo() else {
            eprintln!("Skipping test: hg command not available");
            return;
        };

        let backend = discover_in(temp.path()).expect("Failed to discover hg repo");

        assert_eq!(backend.working_copy_model(), WorkingCopyModel::WorkingCopy);
        crate::vcs::traits::assert_revision_drafts_unsupported(&backend);
    }

    #[test]
    fn test_hg_discover() {
        let Some(temp) = setup_test_repo() else {
            eprintln!("Skipping test: hg command not available");
            return;
        };

        // Use discover_in to avoid set_current_dir race conditions
        let backend = discover_in(temp.path()).expect("Failed to discover hg repo");
        let info = backend.info();

        // Canonicalize temp path to handle macOS /var -> /private/var symlink
        let expected_path = temp.path().canonicalize().unwrap();
        assert_eq!(info.root_path, expected_path);
        assert_eq!(info.vcs_type, VcsType::Mercurial);
        assert!(!info.head_commit.is_empty());
    }

    #[test]
    fn test_hg_working_tree_diff() {
        let Some(temp) = setup_test_repo() else {
            eprintln!("Skipping test: hg command not available");
            return;
        };

        // Use from_path directly to avoid set_current_dir race conditions
        let backend = HgBackend::from_path(temp.path().to_path_buf(), DiffWhitespaceMode::Normal)
            .expect("Failed to create hg backend");

        // Canonicalize temp path to handle macOS /var -> /private/var symlink
        let expected_path = temp.path().canonicalize().unwrap();
        assert_eq!(backend.info().root_path, expected_path);
        assert_eq!(backend.info().vcs_type, VcsType::Mercurial);

        let files = backend
            .get_working_tree_diff(&SyntaxHighlighter::default())
            .expect("Failed to get diff");

        assert_eq!(files.len(), 1);
        assert_eq!(
            files[0].new_path.as_ref().unwrap().to_str().unwrap(),
            "hello.txt"
        );
        assert_eq!(files[0].status, FileStatus::Modified);
    }

    #[test]
    fn test_hg_metadata_is_ordered_like_hg_diff() {
        let output = b"M z.txt\0A a.txt\0R m.txt\0M a/f.txt\0M a-b/f.txt\0";
        let paths: Vec<_> = parse_hg_diff_metadata(output)
            .unwrap()
            .into_iter()
            .map(|file| file.new_path.or(file.old_path).unwrap())
            .collect();
        let expected: Vec<PathBuf> = ["a-b/f.txt", "a.txt", "a/f.txt", "m.txt", "z.txt"]
            .into_iter()
            .map(PathBuf::from)
            .collect();
        assert_eq!(paths, expected);
    }

    #[test]
    fn test_hg_pairs_hunks_with_their_own_file_across_status_classes() {
        let Some(temp) = setup_test_repo() else {
            eprintln!("Skipping test: hg command not available");
            return;
        };
        let root = temp.path();
        let hg = |args: &[&str]| {
            Command::new("hg")
                .args(args)
                .current_dir(root)
                .output()
                .unwrap();
        };
        fs::write(root.join("z.txt"), "z_old\n").unwrap();
        fs::write(root.join("m.txt"), "m_old\n").unwrap();
        hg(&["add", "z.txt", "m.txt"]);
        hg(&["commit", "-m", "more files"]);
        fs::write(root.join("z.txt"), "z_new\n").unwrap();
        fs::write(root.join("a.txt"), "a_added\n").unwrap();
        hg(&["add", "a.txt"]);
        hg(&["rm", "-f", "m.txt"]);

        let backend = HgBackend::from_path(root.to_path_buf(), DiffWhitespaceMode::Normal).unwrap();
        let files = backend
            .get_working_tree_diff(&SyntaxHighlighter::default())
            .unwrap();

        let body = |name: &str| -> (FileStatus, String) {
            let file = files
                .iter()
                .find(|f| f.display_path().to_str() == Some(name))
                .unwrap();
            let text = file
                .hunks
                .iter()
                .flat_map(|h| h.lines.iter().map(|l| l.content.as_str()))
                .collect::<Vec<_>>()
                .join("|");
            (file.status, text)
        };
        assert_eq!(body("a.txt"), (FileStatus::Added, "a_added".into()));
        assert_eq!(body("m.txt"), (FileStatus::Deleted, "m_old".into()));
        assert_eq!(body("z.txt"), (FileStatus::Modified, "z_old|z_new".into()));
    }

    #[test]
    fn test_hg_uses_nul_status_paths_instead_of_diff_headers() {
        let Some(temp) = setup_test_repo() else {
            eprintln!("Skipping test: hg command not available");
            return;
        };
        let path = PathBuf::from("日本語 b/left and right.txt");
        fs::create_dir_all(temp.path().join(path.parent().unwrap())).unwrap();
        fs::write(temp.path().join(&path), "base\n").unwrap();
        Command::new("hg")
            .args(["add", path.to_str().unwrap()])
            .current_dir(temp.path())
            .output()
            .unwrap();
        Command::new("hg")
            .args(["commit", "-m", "add ambiguous path"])
            .current_dir(temp.path())
            .output()
            .unwrap();
        fs::write(temp.path().join(&path), "base\nchanged\n").unwrap();

        let backend = HgBackend::from_path(temp.path().to_path_buf(), DiffWhitespaceMode::Normal)
            .expect("Failed to create hg backend");
        let files = backend
            .get_working_tree_diff(&SyntaxHighlighter::default())
            .expect("structured hg diff should parse");

        assert_eq!(files.len(), 1);
        assert_eq!(files[0].new_path.as_deref(), Some(path.as_path()));
    }

    #[test]
    fn test_hg_diff_ignores_all_whitespace_when_configured() {
        let Some(temp) = setup_test_repo() else {
            eprintln!("Skipping test: hg command not available");
            return;
        };

        fs::write(temp.path().join("hello.txt"), " hello world \n")
            .expect("Failed to write whitespace-only edit");
        let backend =
            HgBackend::from_path(temp.path().to_path_buf(), DiffWhitespaceMode::IgnoreAll)
                .expect("Failed to create hg backend");

        assert!(matches!(
            backend.get_working_tree_diff(&SyntaxHighlighter::default()),
            Err(TuicrError::NoChanges)
        ));

        fs::write(temp.path().join("hello.txt"), " hello ship \n")
            .expect("Failed to write non-whitespace edit");
        let files = backend
            .get_working_tree_diff(&SyntaxHighlighter::default())
            .expect("non-whitespace edit should still produce a diff");
        assert_eq!(files.len(), 1);
    }

    #[test]
    fn test_hg_working_tree_with_commits_ignores_all_whitespace_when_configured() {
        let Some(temp) = setup_test_repo() else {
            eprintln!("Skipping test: hg command not available");
            return;
        };

        fs::write(temp.path().join("hello.txt"), " hello world \n")
            .expect("Failed to write whitespace-only edit");
        let output = Command::new("hg")
            .args(["commit", "-m", "Whitespace commit"])
            .current_dir(temp.path())
            .output()
            .expect("Failed to commit whitespace edit");
        assert!(
            output.status.success(),
            "hg commit failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );

        let backend =
            HgBackend::from_path(temp.path().to_path_buf(), DiffWhitespaceMode::IgnoreAll)
                .expect("Failed to create hg backend");
        let commits = backend
            .get_recent_commits(0, 5)
            .expect("Failed to get commits");
        let whitespace_commit = commits
            .iter()
            .find(|commit| commit.summary == "Whitespace commit")
            .expect("Expected whitespace commit");

        assert!(matches!(
            backend.get_working_tree_with_commits_diff(
                std::slice::from_ref(&whitespace_commit.id),
                &SyntaxHighlighter::default()
            ),
            Err(TuicrError::NoChanges)
        ));

        fs::write(temp.path().join("hello.txt"), " hello ship \n")
            .expect("Failed to write non-whitespace edit");
        let files = backend
            .get_working_tree_with_commits_diff(
                std::slice::from_ref(&whitespace_commit.id),
                &SyntaxHighlighter::default(),
            )
            .expect("non-whitespace edit should still produce a diff");
        assert_eq!(files.len(), 1);
    }

    fn write_mixed_hg_files(root: &Path) {
        fs::write(root.join("data.json"), "{\"a\":1}\n").unwrap();
        fs::write(root.join("lib.rs"), "fn x(){}\n").unwrap();
        fs::write(root.join("app.py"), "x = 1\n").unwrap();
        fs::write(root.join("cfg.yaml"), "a: 1\n").unwrap();
        Command::new("hg")
            .args(["add", "data.json", "lib.rs", "app.py", "cfg.yaml"])
            .current_dir(root)
            .output()
            .unwrap();
        Command::new("hg")
            .args([
                "commit",
                "-m",
                "mixed base",
                "data.json",
                "lib.rs",
                "app.py",
                "cfg.yaml",
            ])
            .current_dir(root)
            .output()
            .unwrap();
        fs::write(root.join("data.json"), "{ \"a\" : 1 }\n").unwrap();
        fs::write(root.join("lib.rs"), "fn x(){ }\n").unwrap();
        fs::write(root.join("app.py"), "x =  1\n").unwrap();
        fs::write(root.join("cfg.yaml"), "a:  1\n").unwrap();
    }

    fn hg_file<'a>(files: &'a [DiffFile], path: &str) -> Option<&'a DiffFile> {
        files
            .iter()
            .find(|file| file.display_path() == Path::new(path))
    }

    #[test]
    fn test_hg_auto_whitespace_mixed_extensions_and_filtered_patch() {
        let Some(temp) = setup_test_repo() else {
            eprintln!("Skipping test: hg command not available");
            return;
        };
        write_mixed_hg_files(temp.path());

        let auto = HgBackend::from_path(
            temp.path().to_path_buf(),
            DiffWhitespaceMode::Auto(crate::vcs::WhitespaceAutoPolicy::builtin()),
        )
        .expect("Failed to create hg backend");
        let files = auto
            .get_working_tree_diff(&SyntaxHighlighter::default())
            .expect("auto mixed hg diff");
        assert!(
            hg_file(&files, "data.json").is_none()
                || hg_file(&files, "data.json").unwrap().hunks.is_empty(),
            "json whitespace-only change should disappear from filtered hg patches"
        );
        assert!(
            hg_file(&files, "lib.rs").is_none()
                || hg_file(&files, "lib.rs").unwrap().hunks.is_empty()
        );
        assert!(
            !hg_file(&files, "app.py")
                .expect("python whitespace should remain")
                .hunks
                .is_empty()
        );
        assert!(
            !hg_file(&files, "cfg.yaml")
                .expect("yaml whitespace should remain")
                .hunks
                .is_empty()
        );
        assert!(
            hg_file(&files, "hello.txt").is_some(),
            "unrelated modified file should stay aligned with status metadata"
        );

        let ignore_all =
            HgBackend::from_path(temp.path().to_path_buf(), DiffWhitespaceMode::IgnoreAll)
                .expect("Failed to create hg backend");
        let files = ignore_all
            .get_working_tree_diff(&SyntaxHighlighter::default())
            .expect("ignore-all still has the original hello.txt change");
        assert!(
            hg_file(&files, "app.py").is_none()
                || hg_file(&files, "app.py").unwrap().hunks.is_empty()
        );

        let err = auto
            .get_commit_range_diff(
                &ResolvedRevisionRange::from_owned_commit_ids(
                    vec!["not-a-real-revision".into()],
                    RevisionDiffTarget::CommitList,
                ),
                &SyntaxHighlighter::default(),
            )
            .unwrap_err();
        assert!(
            !matches!(err, TuicrError::NoChanges),
            "unexpected hg command failure must not look like a clean review: {err}"
        );
    }

    #[test]
    fn test_hg_fetch_context_lines() {
        let Some(temp) = setup_test_repo() else {
            eprintln!("Skipping test: hg command not available");
            return;
        };

        // Use from_path directly to avoid set_current_dir race conditions
        let backend = HgBackend::from_path(temp.path().to_path_buf(), DiffWhitespaceMode::Normal)
            .expect("Failed to create hg backend");

        // Canonicalize temp path to handle macOS /var -> /private/var symlink
        let expected_path = temp.path().canonicalize().unwrap();
        assert_eq!(backend.info().root_path, expected_path);

        // Fetch context lines from working tree (modified file)
        let lines = backend
            .fetch_context_lines(Path::new("hello.txt"), FileStatus::Modified, None, 1, 2)
            .expect("Failed to fetch context lines");

        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].content, "hello world");
        assert_eq!(lines[1].content, "modified line");
    }

    /// Create a test repo with multiple commits (no pending changes).
    /// Returns None if hg is not available.
    fn setup_test_repo_with_commits() -> Option<tempfile::TempDir> {
        if !hg_available() {
            return None;
        }

        let temp_dir = tempfile::tempdir().expect("Failed to create temp dir");
        let root = temp_dir.path();

        // Initialize hg repo
        Command::new("hg")
            .args(["init"])
            .current_dir(root)
            .output()
            .expect("Failed to init hg repo");

        // First commit
        fs::write(root.join("file1.txt"), "first file\n").expect("Failed to write file");
        Command::new("hg")
            .args(["add", "file1.txt"])
            .current_dir(root)
            .output()
            .expect("Failed to add file");
        Command::new("hg")
            .args(["commit", "-m", "First commit"])
            .current_dir(root)
            .output()
            .expect("Failed to commit");

        // Second commit
        fs::write(root.join("file2.txt"), "second file\n").expect("Failed to write file");
        Command::new("hg")
            .args(["add", "file2.txt"])
            .current_dir(root)
            .output()
            .expect("Failed to add file");
        Command::new("hg")
            .args(["commit", "-m", "Second commit"])
            .current_dir(root)
            .output()
            .expect("Failed to commit");

        // Third commit - modify first file
        fs::write(root.join("file1.txt"), "first file\nmodified\n").expect("Failed to write file");
        Command::new("hg")
            .args(["commit", "-m", "Third commit"])
            .current_dir(root)
            .output()
            .expect("Failed to commit");

        Some(temp_dir)
    }

    #[test]
    fn test_hg_get_recent_commits() {
        let Some(temp) = setup_test_repo_with_commits() else {
            eprintln!("Skipping test: hg command not available");
            return;
        };

        let backend = HgBackend::from_path(temp.path().to_path_buf(), DiffWhitespaceMode::Normal)
            .expect("Failed to create hg backend");

        let commits = backend
            .get_recent_commits(0, 5)
            .expect("Failed to get commits");

        assert_eq!(commits.len(), 3);
        // Most recent commit should be first
        assert_eq!(commits[0].summary, "Third commit");
        assert_eq!(commits[1].summary, "Second commit");
        assert_eq!(commits[2].summary, "First commit");

        // All commits should have valid ids
        for commit in &commits {
            assert!(!commit.id.is_empty());
            assert!(!commit.short_id.is_empty());
            assert!(commit.short_id.len() <= commit.id.len());
        }
    }

    #[test]
    fn test_hg_resolve_revision_range_order() {
        let Some(temp) = setup_test_repo_with_commits() else {
            eprintln!("Skipping test: hg command not available");
            return;
        };

        let backend = HgBackend::from_path(temp.path().to_path_buf(), DiffWhitespaceMode::Normal)
            .expect("Failed to create hg backend");

        let commits = backend
            .get_recent_commits(0, 5)
            .expect("Failed to get commits");
        assert_eq!(commits.len(), 3);
        // commits[0] is newest ("Third"), commits[2] is oldest ("First")
        let first = &commits[2].id;
        let second = &commits[1].id;
        let third = &commits[0].id;

        // Whatever order the user writes the revset in, the resolved range
        // must be oldest-first.
        for revset in [
            // Ascending ranges print oldest-first already...
            format!("{first}:{third}"),
            format!("{first}+{second}+{third}"),
            // ...descending ranges print newest-first...
            format!("{third}:{first}"),
            format!("{third}+{second}+{first}"),
        ] {
            let range = backend
                .resolve_revision_range(&revset)
                .unwrap_or_else(|e| panic!("failed to resolve revset {revset}: {e:?}"));
            assert_eq!(
                range.commit_ids,
                vec![first.clone(), second.clone(), third.clone()],
                "revset {revset} resolved in the wrong order",
            );
        }

        // A single commit resolves to itself.
        let single = backend
            .resolve_revision_range(second)
            .expect("failed to resolve single revision");
        assert_eq!(single.commit_ids, vec![second.clone()]);
    }

    #[test]
    fn test_hg_resolve_revision_range_error_quotes_raw_revset() {
        let Some(temp) = setup_test_repo_with_commits() else {
            eprintln!("Skipping test: hg command not available");
            return;
        };

        let backend = HgBackend::from_path(temp.path().to_path_buf(), DiffWhitespaceMode::Normal)
            .expect("Failed to create hg backend");

        let error = backend
            .resolve_revision_range("foo(")
            .expect_err("malformed revset should fail")
            .to_string();

        assert!(
            error.contains("hg log -r foo("),
            "error should quote the user's revset: {error}"
        );
        assert!(
            !error.contains("sort("),
            "error should not quote the wrapper: {error}"
        );
    }

    #[test]
    fn test_hg_get_commit_range_diff() {
        let Some(temp) = setup_test_repo_with_commits() else {
            eprintln!("Skipping test: hg command not available");
            return;
        };

        let backend = HgBackend::from_path(temp.path().to_path_buf(), DiffWhitespaceMode::Normal)
            .expect("Failed to create hg backend");

        let commits = backend
            .get_recent_commits(0, 5)
            .expect("Failed to get commits");
        assert_eq!(commits.len(), 3);

        // Get diff for the last two commits (Second and Third)
        let commit_ids = vec![commits[1].id.clone(), commits[0].id.clone()];
        let diff_result = backend.get_commit_range_diff(
            &ResolvedRevisionRange::from_owned_commit_ids(
                commit_ids,
                RevisionDiffTarget::CommitList,
            ),
            &SyntaxHighlighter::default(),
        );

        // Note: Sapling (Meta's hg fork) may fail with "id_dag_snapshot()" error
        // in certain temporary directory configurations. Skip the test in that case.
        let diff = match diff_result {
            Ok(d) => d,
            Err(TuicrError::VcsCommand(msg)) if msg.contains("id_dag_snapshot") => {
                eprintln!("Skipping test: Sapling-specific issue with tempdir repos");
                return;
            }
            Err(e) => panic!("Failed to get commit range diff: {:?}", e),
        };

        // Should have changes from both commits
        // Second commit added file2.txt, Third modified file1.txt
        assert!(!diff.is_empty());

        let file_paths: Vec<_> = diff
            .iter()
            .filter_map(|f| f.new_path.as_ref().map(|p| p.to_string_lossy().to_string()))
            .collect();

        // Both files should be in the diff
        assert!(
            file_paths.contains(&"file2.txt".to_string()),
            "Expected file2.txt in diff, got {:?}",
            file_paths
        );
        assert!(
            file_paths.contains(&"file1.txt".to_string()),
            "Expected file1.txt in diff, got {:?}",
            file_paths
        );
    }

    /// Create a test repo with a renamed file (no content changes).
    fn setup_test_repo_with_rename() -> Option<tempfile::TempDir> {
        if !hg_available() {
            return None;
        }

        let temp_dir = tempfile::tempdir().expect("Failed to create temp dir");
        let root = temp_dir.path();

        // Initialize hg repo
        Command::new("hg")
            .args(["init"])
            .current_dir(root)
            .output()
            .expect("Failed to init hg repo");

        // Create and commit a file
        fs::write(root.join("original.txt"), "file content\n").expect("Failed to write file");
        Command::new("hg")
            .args(["add", "original.txt"])
            .current_dir(root)
            .output()
            .expect("Failed to add file");
        Command::new("hg")
            .args(["commit", "-m", "Add original file"])
            .current_dir(root)
            .output()
            .expect("Failed to commit");

        // Rename the file using hg rename
        Command::new("hg")
            .args(["rename", "original.txt", "renamed.txt"])
            .current_dir(root)
            .output()
            .expect("Failed to rename file");

        Some(temp_dir)
    }

    #[test]
    fn test_hg_renamed_file_without_content_changes() {
        let Some(temp) = setup_test_repo_with_rename() else {
            eprintln!("Skipping test: hg command not available");
            return;
        };

        let backend = HgBackend::from_path(temp.path().to_path_buf(), DiffWhitespaceMode::Normal)
            .expect("Failed to create hg backend");

        let files = backend
            .get_working_tree_diff(&SyntaxHighlighter::default())
            .expect("Failed to get diff");

        // hg should show the rename
        assert!(!files.is_empty(), "Expected at least one file change");

        // Verify we can get display_path without panic (the bug we fixed)
        for file in &files {
            let _path = file.display_path();
        }

        // Look for the renamed file
        let renamed_file = files.iter().find(|f| {
            f.new_path
                .as_ref()
                .is_some_and(|p| p.to_str() == Some("renamed.txt"))
        });
        assert!(
            renamed_file.is_some(),
            "Expected to find renamed.txt in diff"
        );
    }

    /// Create a test repo with a copied file.
    fn setup_test_repo_with_copy() -> Option<tempfile::TempDir> {
        if !hg_available() {
            return None;
        }

        let temp_dir = tempfile::tempdir().expect("Failed to create temp dir");
        let root = temp_dir.path();

        // Initialize hg repo
        Command::new("hg")
            .args(["init"])
            .current_dir(root)
            .output()
            .expect("Failed to init hg repo");

        // Create and commit a file
        fs::write(root.join("source.txt"), "source content\n").expect("Failed to write file");
        Command::new("hg")
            .args(["add", "source.txt"])
            .current_dir(root)
            .output()
            .expect("Failed to add file");
        Command::new("hg")
            .args(["commit", "-m", "Add source file"])
            .current_dir(root)
            .output()
            .expect("Failed to commit");

        // Copy the file using hg copy
        Command::new("hg")
            .args(["copy", "source.txt", "dest.txt"])
            .current_dir(root)
            .output()
            .expect("Failed to copy file");

        Some(temp_dir)
    }

    #[test]
    fn test_hg_copied_file() {
        let Some(temp) = setup_test_repo_with_copy() else {
            eprintln!("Skipping test: hg command not available");
            return;
        };

        let backend = HgBackend::from_path(temp.path().to_path_buf(), DiffWhitespaceMode::Normal)
            .expect("Failed to create hg backend");

        let files = backend
            .get_working_tree_diff(&SyntaxHighlighter::default())
            .expect("Failed to get diff");

        assert!(!files.is_empty(), "Expected at least one file change");

        // Verify we can get display_path without panic (the bug we fixed)
        for file in &files {
            let _path = file.display_path();
        }

        // Look for the copied file
        let copied_file = files.iter().find(|f| {
            f.new_path
                .as_ref()
                .is_some_and(|p| p.to_str() == Some("dest.txt"))
        });
        assert!(copied_file.is_some(), "Expected to find dest.txt in diff");
    }

    /// Create a test repo with a binary file.
    fn setup_test_repo_with_binary() -> Option<tempfile::TempDir> {
        if !hg_available() {
            return None;
        }

        let temp_dir = tempfile::tempdir().expect("Failed to create temp dir");
        let root = temp_dir.path();

        // Initialize hg repo
        Command::new("hg")
            .args(["init"])
            .current_dir(root)
            .output()
            .expect("Failed to init hg repo");

        // Create a binary file (PNG header bytes)
        let png_header: [u8; 8] = [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];
        fs::write(root.join("image.png"), png_header).expect("Failed to write binary file");

        // Add the file
        Command::new("hg")
            .args(["add", "image.png"])
            .current_dir(root)
            .output()
            .expect("Failed to add file");

        Some(temp_dir)
    }

    #[test]
    fn test_hg_binary_file_added() {
        let Some(temp) = setup_test_repo_with_binary() else {
            eprintln!("Skipping test: hg command not available");
            return;
        };

        let backend = HgBackend::from_path(temp.path().to_path_buf(), DiffWhitespaceMode::Normal)
            .expect("Failed to create hg backend");

        let files = backend
            .get_working_tree_diff(&SyntaxHighlighter::default())
            .expect("Failed to get diff");

        assert_eq!(files.len(), 1, "Expected one file");

        let file = &files[0];
        // Verify we can get display_path without panic (the bug we fixed)
        // Don't assert exact path/status as hg implementations differ (Sapling vs standard hg)
        let _path = file.display_path();
    }

    /// Set up an hg repo with a committed Vue file ready to be edited.
    fn setup_test_repo_with_vue() -> Option<tempfile::TempDir> {
        if !hg_available() {
            return None;
        }

        let temp_dir = tempfile::tempdir().expect("Failed to create temp dir");
        let root = temp_dir.path();

        Command::new("hg")
            .args(["init"])
            .current_dir(root)
            .output()
            .expect("Failed to init hg repo");

        let initial = "<template>\n  <div>{{ msg }}</div>\n</template>\n\n<script setup>\nimport { ref } from 'vue'\nconst msg = ref('hi')\nconst other = 1\n</script>\n";
        fs::write(root.join("App.vue"), initial).expect("Failed to write Vue file");

        Command::new("hg")
            .args(["add", "App.vue"])
            .current_dir(root)
            .output()
            .expect("Failed to add file");
        Command::new("hg")
            .args(["commit", "-m", "Add Vue file"])
            .current_dir(root)
            .output()
            .expect("Failed to commit");

        let edited = "<template>\n  <div>{{ msg }}</div>\n</template>\n\n<script setup>\nimport { ref } from 'vue'\nconst msg = ref('hello')\nconst other = 1\n</script>\n";
        fs::write(root.join("App.vue"), edited).expect("Failed to modify Vue file");

        Some(temp_dir)
    }

    #[test]
    fn test_hg_path_pattern_pins_names_to_verbatim_paths() {
        assert_eq!(
            hg_path_pattern(Path::new("routes/(app)/+page.svelte")),
            "path:routes/(app)/+page.svelte"
        );
        assert_eq!(
            hg_path_pattern(Path::new("re:weird.txt")),
            "path:re:weird.txt"
        );
    }

    /// Set up an hg repo whose only file is named like an hg pattern prefix, so
    /// an unprefixed argument would be reinterpreted as a regex instead of a
    /// file name. `:` is reserved on Windows, hence the unix gate.
    #[cfg(unix)]
    fn setup_test_repo_with_pattern_like_name() -> Option<(tempfile::TempDir, PathBuf)> {
        if !hg_available() {
            return None;
        }

        let temp_dir = tempfile::tempdir().expect("Failed to create temp dir");
        let root = temp_dir.path();

        Command::new("hg")
            .args(["init"])
            .current_dir(root)
            .output()
            .expect("Failed to init hg repo");

        // Vue so the diff goes through the container full-file highlight path,
        // which batches paths into a single `hg cat`.
        let rel = PathBuf::from("re:App.vue");
        let initial = "<template>\n  <div>{{ msg }}</div>\n</template>\n\n<script setup>\nimport { ref } from 'vue'\nconst msg = ref('hi')\nconst other = 1\n</script>\n";
        fs::write(root.join(&rel), initial).expect("Failed to write Vue file");

        Command::new("hg")
            .args(["add", "--", "path:re:App.vue"])
            .current_dir(root)
            .output()
            .expect("Failed to add file");
        Command::new("hg")
            .args(["commit", "-m", "Add Vue file"])
            .current_dir(root)
            .output()
            .expect("Failed to commit");

        let edited = "<template>\n  <div>{{ msg }}</div>\n</template>\n\n<script setup>\nimport { ref } from 'vue'\nconst msg = ref('hello')\nconst other = 1\n</script>\n";
        fs::write(root.join(&rel), edited).expect("Failed to modify Vue file");

        Some((temp_dir, rel))
    }

    #[cfg(unix)]
    #[test]
    fn test_hg_handles_paths_that_look_like_pattern_prefixes() {
        let Some((temp, rel)) = setup_test_repo_with_pattern_like_name() else {
            eprintln!("Skipping test: hg command not available");
            return;
        };

        let backend = HgBackend::from_path(temp.path().to_path_buf(), DiffWhitespaceMode::Normal)
            .expect("Failed to create hg backend");

        // The batched `hg cat` behind container highlighting must resolve the
        // name verbatim rather than treating `re:` as a regex pattern.
        let files = backend
            .get_working_tree_diff(&SyntaxHighlighter::default())
            .expect("diff should succeed for a pattern-like file name");
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].new_path.as_deref(), Some(rel.as_path()));

        let lines = backend
            .fetch_context_lines(&rel, FileStatus::Modified, Some("."), 1, 2)
            .expect("context lines should be fetchable for a pattern-like name");
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].content, "<template>");

        let count = backend
            .file_line_count(&rel, FileStatus::Modified, Some("."))
            .expect("line count should be readable for a pattern-like name");
        assert_eq!(count, 9);
    }

    #[test]
    fn test_hg_highlights_vue_script_hunk_using_full_file_context() {
        let Some(temp) = setup_test_repo_with_vue() else {
            eprintln!("Skipping test: hg command not available");
            return;
        };

        let backend = HgBackend::from_path(temp.path().to_path_buf(), DiffWhitespaceMode::Normal)
            .expect("Failed to create hg backend");
        let files = backend
            .get_working_tree_diff(&SyntaxHighlighter::default())
            .expect("Failed to get diff");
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
    fn test_hg_binary_file_deleted() {
        let Some(temp) = setup_test_repo_with_binary() else {
            eprintln!("Skipping test: hg command not available");
            return;
        };

        let root = temp.path();

        // Commit the binary file first
        Command::new("hg")
            .args(["commit", "-m", "Add binary file"])
            .current_dir(root)
            .output()
            .expect("Failed to commit");

        // Delete the binary file using hg remove
        Command::new("hg")
            .args(["remove", "image.png"])
            .current_dir(root)
            .output()
            .expect("Failed to remove file");

        let backend = HgBackend::from_path(temp.path().to_path_buf(), DiffWhitespaceMode::Normal)
            .expect("Failed to create hg backend");

        let files = backend
            .get_working_tree_diff(&SyntaxHighlighter::default())
            .expect("Failed to get diff");

        assert_eq!(files.len(), 1, "Expected one file");

        let file = &files[0];
        // Verify we can get display_path without panic (the bug we fixed)
        // Don't assert exact path/status as hg implementations differ (Sapling vs standard hg)
        let _path = file.display_path();
    }

    #[cfg(unix)]
    #[test]
    fn test_hg_context_and_line_count_do_not_follow_symlinks() {
        use std::os::unix::fs::symlink;

        let Some(temp) = setup_test_repo() else {
            eprintln!("Skipping test: hg command not available");
            return;
        };

        let outside = tempfile::tempdir().unwrap();
        let secret = outside.path().join("secret.txt");
        fs::write(&secret, "TOP_SECRET\nline 2\n").unwrap();
        symlink(&secret, temp.path().join("link.txt")).unwrap();

        let backend = HgBackend::from_path(temp.path().to_path_buf(), DiffWhitespaceMode::Normal)
            .expect("Failed to create hg backend");

        assert!(
            backend
                .file_line_count(Path::new("link.txt"), FileStatus::Added, None)
                .is_err(),
            "file_line_count must not follow symlinks"
        );
        assert!(
            backend
                .fetch_context_lines(Path::new("link.txt"), FileStatus::Added, None, 1, 2)
                .is_err(),
            "fetch_context_lines must not follow symlinks"
        );
    }

    #[test]
    fn test_hg_range_diffs_succeed_when_oldest_commit_is_a_merge() {
        let Some(temp) = setup_test_repo() else {
            eprintln!("Skipping test: hg command not available");
            return;
        };
        let root = temp.path();

        // Commit base
        fs::write(root.join("base.txt"), "base\n").unwrap();
        Command::new("hg")
            .args(["add", "base.txt"])
            .current_dir(root)
            .output()
            .unwrap();
        Command::new("hg")
            .args(["commit", "-m", "base"])
            .current_dir(root)
            .output()
            .unwrap();
        let base_rev = String::from_utf8(
            Command::new("hg")
                .args(["log", "-r", ".", "--template", "{node}"])
                .current_dir(root)
                .output()
                .unwrap()
                .stdout,
        )
        .unwrap();

        // Branch A commit
        fs::write(root.join("a.txt"), "from a\n").unwrap();
        Command::new("hg")
            .args(["add", "a.txt"])
            .current_dir(root)
            .output()
            .unwrap();
        Command::new("hg")
            .args(["commit", "-m", "branch a"])
            .current_dir(root)
            .output()
            .unwrap();
        let a_rev = String::from_utf8(
            Command::new("hg")
                .args(["log", "-r", ".", "--template", "{node}"])
                .current_dir(root)
                .output()
                .unwrap()
                .stdout,
        )
        .unwrap();

        // Branch B commit from base
        Command::new("hg")
            .args(["update", "-r", base_rev.trim()])
            .current_dir(root)
            .output()
            .unwrap();
        fs::write(root.join("b.txt"), "from b\n").unwrap();
        Command::new("hg")
            .args(["add", "b.txt"])
            .current_dir(root)
            .output()
            .unwrap();
        Command::new("hg")
            .args(["commit", "-m", "branch b"])
            .current_dir(root)
            .output()
            .unwrap();

        // Merge A into B (Sapling requires --noconflict when plain merge is disabled)
        let mut merge_out = Command::new("hg")
            .args(["merge", "-r", a_rev.trim()])
            .current_dir(root)
            .output()
            .unwrap();
        if !merge_out.status.success() {
            merge_out = Command::new("hg")
                .args(["merge", "--noconflict", "-r", a_rev.trim()])
                .current_dir(root)
                .output()
                .unwrap();
        }
        assert!(
            merge_out.status.success(),
            "hg merge failed: {}",
            String::from_utf8_lossy(&merge_out.stderr)
        );
        Command::new("hg")
            .args(["commit", "-m", "merge a into b"])
            .current_dir(root)
            .output()
            .unwrap();
        let merge_rev = String::from_utf8(
            Command::new("hg")
                .args(["log", "-r", ".", "--template", "{node}"])
                .current_dir(root)
                .output()
                .unwrap()
                .stdout,
        )
        .unwrap();

        let backend = HgBackend::from_path(root.to_path_buf(), DiffWhitespaceMode::Normal)
            .expect("Failed to create hg backend");
        let hl = SyntaxHighlighter::default();

        let merge_ids = [merge_rev.trim().to_string()];
        let range =
            ResolvedRevisionRange::from_commit_ids(&merge_ids, RevisionDiffTarget::CommitList);
        let range_files = backend
            .get_commit_range_diff(&range, &hl)
            .expect("get_commit_range_diff should succeed when oldest commit is a merge");
        assert!(
            range_files
                .iter()
                .any(|f| f.new_path.as_deref() == Some(Path::new("a.txt"))),
            "merge diff against p1 should include changes from p2"
        );

        // Also test get_working_tree_with_commits_diff with a working-tree edit
        fs::write(root.join("b.txt"), "from b\nworking tree edit\n").unwrap();
        let wt_files = backend
            .get_working_tree_with_commits_diff(&[merge_rev.trim().to_string()], &hl)
            .expect(
                "get_working_tree_with_commits_diff should succeed when oldest commit is a merge",
            );
        assert!(
            wt_files
                .iter()
                .any(|f| f.new_path.as_deref() == Some(Path::new("b.txt")))
        );
    }

    #[test]
    fn test_hg_parses_records_with_control_characters_and_rejects_malformed_ones() {
        let record =
            |date: &str| format!("abc\0ab\0\"odd \\u0001 \\u0000\\n\\nbody\"\0\"e2e\"\0{date}\x01");

        let commits =
            parse_commit_records(&(record("1577934245 0") + &record("-5 -3600"))).unwrap();
        assert_eq!(commits.len(), 2);
        assert_eq!(commits[0].summary, "odd \u{1} \0");
        assert_eq!(commits[0].body.as_deref(), Some("body"));
        assert_eq!(commits[0].author, "e2e");
        assert_eq!(commits[0].time.timestamp(), 1_577_934_245);
        assert_eq!(commits[1].time.timestamp(), -5);

        assert!(parse_commit_records("").unwrap().is_empty());
        assert!(parse_commit_records(&record("yesterday")).is_err());
        assert!(parse_commit_records("abc\0ab\x01").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn test_hg_path_pattern_keeps_bytes_that_are_not_utf8() {
        use std::os::unix::ffi::OsStrExt;

        let path = Path::new(OsStr::from_bytes(b"caf\xe9.vue"));
        assert_eq!(hg_path_pattern(path).as_bytes(), b"path:caf\xe9.vue");
    }

    #[test]
    fn test_hg_range_diffs_fail_for_an_unknown_commit() {
        let Some(temp_dir) = setup_test_repo() else {
            eprintln!("Skipping test: hg command not available");
            return;
        };
        let backend = discover_in(temp_dir.path()).unwrap();
        fs::write(temp_dir.path().join("hello.txt"), "edited\n").unwrap();
        let highlighter = SyntaxHighlighter::default();
        let unknown = ["deadbeefdeadbeef".to_string()];

        let error = backend
            .get_working_tree_with_commits_diff(&unknown, &highlighter)
            .unwrap_err();
        assert!(matches!(error, TuicrError::VcsCommand(_)), "{error}");

        // a root commit has no parent, so its diff is still taken from `null`
        let root = backend.resolve_revision_range("0").or_else(|_| {
            // Sapling has no revision numbers
            backend.resolve_revision_range(".")
        });
        let files = backend
            .get_working_tree_with_commits_diff(&root.unwrap().commit_ids, &highlighter)
            .unwrap();
        assert_eq!(files[0].status, FileStatus::Added);
    }

    // Windows drops trailing spaces from directory names.
    #[cfg(unix)]
    #[test]
    fn test_hg_opens_a_repository_whose_directory_ends_in_a_space() {
        if !hg_available() {
            eprintln!("Skipping test: hg command not available");
            return;
        }
        let temp_dir = tempfile::tempdir().unwrap();
        let root = temp_dir.path().join("repo ");
        fs::create_dir(&root).unwrap();
        let init = Command::new("hg")
            .arg("init")
            .current_dir(&root)
            .output()
            .unwrap();
        assert!(init.status.success());

        let backend = HgBackend::discover_from(&root, DiffWhitespaceMode::Normal).unwrap();
        assert_eq!(backend.info().root_path, root.canonicalize().unwrap());
    }
}
