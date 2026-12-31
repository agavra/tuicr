//! Jujutsu (jj) backend implementation using CLI commands.

use std::borrow::Cow;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use chrono::{TimeZone, Utc};

use crate::error::{Result, TuicrError};
use crate::model::{DiffFile, DiffLine, FileStatus};
use crate::syntax::SyntaxHighlighter;
use crate::vcs::diff_parser;
use crate::vcs::git::raw::{FileMetadata, pair_metadata_with_patch};
use crate::vcs::traits::{
    CommitInfo, DiffWhitespaceMode, ResolvedRevisionRange, RevisionDiffTarget, VcsBackend, VcsInfo,
    VcsType, WorkingCopyModel,
};
use crate::vcs::whitespace::{WhitespaceComparison, materialize_diff};
use crate::vcs::{
    BATCH_BOUNDARY, apply_container_full_file_highlight, decode_json_field, parse_batched_files,
    path_from_line_output, slice_context_lines, split_commit_message,
};

/// Split a jj description into (summary, optional body). The placeholder
/// applies only when the whole description is blank.
fn summary_and_body(desc: &str) -> (String, Option<String>) {
    if desc.trim().is_empty() {
        return ("(no description set)".to_string(), None);
    }
    let (subject, body) = split_commit_message(desc);
    (subject.to_string(), body)
}

/// Jujutsu backend implementation using jj CLI commands
pub struct JjBackend {
    info: VcsInfo,
    whitespace_mode: DiffWhitespaceMode,
}

impl JjBackend {
    /// Discover a Jujutsu repository from the current directory
    pub fn discover(whitespace_mode: DiffWhitespaceMode) -> Result<Self> {
        // Use `jj root` to find the repository root
        // This handles being called from subdirectories
        let root_output = Command::new("jj")
            .args(["root", "--color=never"])
            .output()
            .map_err(|e| TuicrError::VcsCommand(format!("Failed to run jj: {}", e)))?;

        if !root_output.status.success() {
            return Err(TuicrError::NotARepository);
        }

        let root_path = path_from_line_output(&root_output.stdout);

        Self::from_path(root_path, whitespace_mode)
    }

    /// Discover a Jujutsu repository from `path` rather than the current directory.
    pub(crate) fn discover_from(path: &Path, whitespace_mode: DiffWhitespaceMode) -> Result<Self> {
        let root_output = Command::new("jj")
            .args(["root", "--color=never"])
            .current_dir(path)
            .output()
            .map_err(|e| TuicrError::VcsCommand(format!("Failed to run jj: {}", e)))?;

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

        // Get current change id (jj uses change IDs rather than commit hashes)
        let head_commit = run_jj_command(
            &root_path,
            ["log", "-r", "@", "--no-graph", "-T", "change_id.short()"],
        )
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|_| "unknown".to_string());

        // jj doesn't have branches in the traditional sense, but we can show the bookmark if set
        // First check if @ has a bookmark directly, otherwise find the closest ancestor bookmark
        let branch_name = run_jj_command(
            &root_path,
            ["log", "-r", "@", "--no-graph", "-T", "bookmarks"],
        )
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            // Find the closest bookmark in ancestors using heads(::@ & bookmarks())
            run_jj_command(
                &root_path,
                [
                    "log",
                    "-r",
                    "heads(::@ & bookmarks())",
                    "--no-graph",
                    "-T",
                    "bookmarks",
                    "--limit",
                    "1",
                ],
            )
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
        })
        // Extract first local bookmark (filter out remote tracking like "name@upstream")
        .map(|s| {
            s.split_whitespace()
                .find(|b| !b.contains('@'))
                .unwrap_or_else(|| s.split_whitespace().next().unwrap_or(&s))
                .to_string()
        });

        let info = VcsInfo {
            root_path,
            head_commit,
            branch_name,
            vcs_type: VcsType::Jujutsu,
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
        let mut snapshot_done = false;
        materialize_diff(&self.whitespace_mode, |comparison| {
            let ignore_working_copy = snapshot_done;
            snapshot_done = true;
            self.load_diff_with_comparison(diff_args, comparison, highlighter, ignore_working_copy)
        })
    }

    fn load_diff_with_comparison(
        &self,
        diff_args: &[&str],
        comparison: WhitespaceComparison,
        _highlighter: &SyntaxHighlighter,
        ignore_working_copy: bool,
    ) -> Result<Vec<DiffFile>> {
        let args = Self::diff_args(comparison, diff_args);
        let mut metadata_args: Vec<&str> = args.iter().copied().collect();
        if ignore_working_copy {
            metadata_args.insert(1, "--ignore-working-copy");
        }
        metadata_args.extend(["-T", JJ_DIFF_METADATA_TEMPLATE]);
        // The first command snapshots the working copy when needed. Later
        // Auto-mode passes pass `--ignore-working-copy` so metadata and hunks
        // stay on that same operation.
        let metadata_output = run_jj_command(&self.info.root_path, metadata_args)?;
        let metadata = parse_jj_diff_metadata(&metadata_output)?;
        if metadata.is_empty() {
            return Err(TuicrError::NoChanges);
        }

        let mut patch_args: Vec<&str> = args.iter().copied().collect();
        patch_args.extend(["--git", "--ignore-working-copy"]);
        let patch = run_jj_command(&self.info.root_path, patch_args)?;
        let patches = pair_metadata_with_patch(metadata, patch.as_bytes())?;
        diff_parser::parse_file_patches(patches)
    }
}

const JJ_DIFF_METADATA_TEMPLATE: &str =
    r#"status_char ++ "\0" ++ source.path() ++ "\0" ++ target.path() ++ "\0""#;

fn parse_jj_diff_metadata(output: &str) -> Result<Vec<FileMetadata>> {
    let fields: Vec<&str> = output.split('\0').collect();
    let records = fields.strip_suffix(&[""]).unwrap_or(&fields);
    if !records.len().is_multiple_of(3) {
        return Err(TuicrError::VcsCommand(format!(
            "invalid jj diff metadata: expected status/source/target triples, got {} fields",
            records.len()
        )));
    }

    records
        .as_chunks::<3>()
        .0
        .iter()
        .map(|record| {
            let source = (!record[1].is_empty()).then(|| PathBuf::from(record[1]));
            let target = (!record[2].is_empty()).then(|| PathBuf::from(record[2]));
            let (old_path, new_path, status) = match record[0] {
                "A" => (None, target, FileStatus::Added),
                "D" => (source, None, FileStatus::Deleted),
                "M" => (source, target, FileStatus::Modified),
                "R" => (source, target, FileStatus::Renamed),
                "C" => (source, target, FileStatus::Copied),
                status => {
                    return Err(TuicrError::VcsCommand(format!(
                        "invalid jj diff metadata status `{status}`"
                    )));
                }
            };
            Ok(FileMetadata {
                old_path,
                new_path,
                status,
            })
        })
        .collect()
}

impl VcsBackend for JjBackend {
    fn info(&self) -> &VcsInfo {
        &self.info
    }

    fn working_copy_model(&self) -> WorkingCopyModel {
        WorkingCopyModel::WorkingCopyCommit
    }

    fn get_working_tree_diff(&self, highlighter: &SyntaxHighlighter) -> Result<Vec<DiffFile>> {
        let mut files = self.load_diff(&["diff"], highlighter)?;
        apply_container_full_file_highlight(
            &self.info.root_path,
            "@-",
            None,
            &mut files,
            highlighter,
            jj_show_batch_unless_merge(is_merge(&self.info.root_path, "@")?),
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

        let content = self.read_file_content(file_path, file_status, ref_commit)?;
        Ok(slice_context_lines(&content, start_line, end_line))
    }

    fn file_line_count(
        &self,
        file_path: &Path,
        file_status: FileStatus,
        ref_commit: Option<&str>,
    ) -> Result<u32> {
        let content = self.read_file_content(file_path, file_status, ref_commit)?;
        Ok(content.lines().count() as u32)
    }

    fn resolve_revision_range(&self, revisions: &str) -> Result<ResolvedRevisionRange<'static>> {
        // Use jj log to resolve the revisions to commit IDs, reverse-chronological by default.
        // We reverse the result so the oldest commit is first (matching get_commit_range_diff expectations).
        let output = run_jj_command(
            &self.info.root_path,
            [
                "log",
                "-r",
                revisions,
                "--no-graph",
                "-T",
                r#"change_id ++ if(divergent, "/" ++ change_offset) ++ "\n""#,
            ],
        )?;

        let mut commit_ids: Vec<String> = output
            .lines()
            .map(|l| l.trim())
            .filter(|l| !l.is_empty())
            .map(|l| l.to_string())
            .collect();

        if commit_ids.is_empty() {
            return Err(TuicrError::NoChanges);
        }

        // jj log outputs newest first; reverse so oldest is first
        commit_ids.reverse();
        Ok(ResolvedRevisionRange::from_owned_commit_ids(
            commit_ids,
            RevisionDiffTarget::CommitList,
        ))
    }

    fn get_recent_commits(&self, offset: usize, limit: usize) -> Result<Vec<CommitInfo>> {
        // A commit is identified by its change id, which survives `jj describe`, `jj squash`,
        // rebases and other rewrites, so comments and sessions keyed on it follow the change.
        //
        // jj log doesn't have a --skip option, so we fetch offset+limit commits
        // and skip the first `offset` in Rust code
        let fetch_count = offset + limit;
        let template = COMMIT_INFO_TEMPLATE;
        let output = run_jj_command(
            &self.info.root_path,
            [
                "log",
                "-r",
                "::@",
                "--limit",
                &fetch_count.to_string(),
                "--no-graph",
                "-T",
                template,
            ],
        )?;

        let commits = parse_commit_records(&output)?
            .into_iter()
            .map(|(commit, _)| commit);
        Ok(commits.skip(offset).collect())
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
        let oldest = &commit_ids[0];
        let newest = commit_ids.last().unwrap();

        // Get the parent of the oldest commit to include its changes
        // In jj, we use {commit}- to get the parent(s)
        let from_rev = format!("{}-", oldest);
        // `--from` takes exactly one revision, so a merge's parents can't be
        // named there. `jj diff -r` diffs against the merged parents instead,
        // as `jj show` does.
        let merge = is_merge(&self.info.root_path, oldest)?;
        let range = format!("{}::{}", oldest, newest);
        let diff_args: Vec<&str> = if merge {
            vec!["diff", "-r", &range]
        } else {
            vec!["diff", "--from", &from_rev, "--to", newest]
        };
        let mut files = self.load_diff(&diff_args, highlighter)?;
        apply_container_full_file_highlight(
            &self.info.root_path,
            &from_rev,
            Some(newest),
            &mut files,
            highlighter,
            jj_show_batch_unless_merge(merge),
        )?;
        Ok(files)
    }

    fn get_commits_info(&self, ids: &[String]) -> Result<Vec<CommitInfo>> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        // Use jj log with a revset matching the given IDs
        let revset = ids
            .iter()
            .map(|id| id.as_str())
            .collect::<Vec<_>>()
            .join(" | ");
        let template = COMMIT_INFO_TEMPLATE;
        let output = run_jj_command(
            &self.info.root_path,
            ["log", "-r", &revset, "--no-graph", "-T", template],
        )?;

        let mut by_id: HashMap<String, CommitInfo> = HashMap::new();
        for (info, commit_id) in parse_commit_records(&output)? {
            // Sessions saved before commits were identified by change id hold commit ids.
            // Keep resolving them, under the id they were saved with.
            by_id.insert(
                commit_id.clone(),
                CommitInfo {
                    id: commit_id,
                    ..info.clone()
                },
            );
            by_id.insert(info.id.clone(), info);
        }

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

        // Diff from the parent of the oldest commit to the working copy (@)
        let from_rev = format!("{}-", oldest);
        let merge = is_merge(&self.info.root_path, oldest)?;
        let range = format!("{}::@", oldest);
        let diff_args: Vec<&str> = if merge {
            vec!["diff", "-r", &range]
        } else {
            vec!["diff", "--from", &from_rev, "--to", "@"]
        };
        let mut files = self.load_diff(&diff_args, highlighter)?;
        apply_container_full_file_highlight(
            &self.info.root_path,
            &from_rev,
            None,
            &mut files,
            highlighter,
            jj_show_batch_unless_merge(merge),
        )?;
        Ok(files)
    }
}

/// Template for one commit: `id`, `short_id`, description, author email, committer time, commit id.
///
/// U+0000 separates fields and U+0001 ends a record, so free text is printed as JSON, which escapes
/// both. The time is in Unix seconds: jj's default format (`2026-12-31 08:27:45.000 +00:00`) is
/// not RFC 3339.
///
/// The id is the change id, not the commit id: jj rewrites commit ids on every amend, so
/// anything keyed on them (comments, sessions) would be orphaned. jj revsets accept change
/// ids wherever they accept commit ids. A divergent change id names several commits, so it
/// carries its `/<offset>` suffix, which pins one of them.
const COMMIT_INFO_TEMPLATE: &str = r#"change_id ++ if(divergent, "/" ++ change_offset) ++ "\x00" ++ change_id.short() ++ if(divergent, "/" ++ change_offset) ++ "\x00" ++ description.escape_json() ++ "\x00" ++ stringify(author.email()).escape_json() ++ "\x00" ++ committer.timestamp().format("%s") ++ "\x00" ++ commit_id ++ "\x01""#;

/// Parse the output of [`COMMIT_INFO_TEMPLATE`] into commits and their commit ids.
fn parse_commit_records(output: &str) -> Result<Vec<(CommitInfo, String)>> {
    output
        .split_terminator('\x01')
        .map(|record| {
            let fields: Vec<&str> = record.split('\x00').collect();
            let [id, short_id, desc, author, time, commit_id] = fields[..] else {
                return Err(TuicrError::VcsCommand(format!(
                    "invalid jj log record: expected 6 fields, got {}",
                    fields.len()
                )));
            };
            let (summary, body) = summary_and_body(&decode_json_field(desc)?);
            let time = time
                .parse::<i64>()
                .ok()
                .and_then(|seconds| Utc.timestamp_opt(seconds, 0).single())
                .ok_or_else(|| {
                    TuicrError::VcsCommand(format!("invalid time `{time}` in jj log for {id}"))
                })?;
            let commit = CommitInfo {
                id: id.to_string(),
                short_id: short_id.to_string(),
                branch_name: None,
                summary,
                body,
                author: decode_json_field(author)?,
                time,
            };
            Ok((commit, commit_id.to_string()))
        })
        .collect()
}

/// Render `path` as a jj fileset argument that matches it and nothing else.
///
/// jj parses positional path arguments as fileset expressions, so a file name
/// containing meta characters (`(`, `)`, `|`, `&`, `~`, whitespace, ...) is a
/// syntax error when passed bare -- see
/// <https://github.com/agavra/tuicr/issues/602>. Wrapping the name in a quoted
/// string literal keeps it out of the expression grammar, and the `root-file:`
/// prefix pins it to an exact workspace-relative path (the paths we pass come
/// from diff output, which is always workspace-relative).
fn jj_fileset_arg(path: &Path) -> String {
    let escaped = path
        .to_string_lossy()
        .replace('\\', "\\\\")
        .replace('"', "\\\"");
    format!("root-file:\"{escaped}\"")
}

/// Fetch the full content of `paths` at `rev` in a single `jj file show`
/// subprocess. jj is much cheaper per-call than hg, but batching still avoids
/// repeated process startup when there are many container files in a diff.
fn jj_show_batch(root: &Path, rev: &str, paths: &[PathBuf]) -> Result<HashMap<PathBuf, String>> {
    if paths.is_empty() {
        return Ok(HashMap::new());
    }
    let template = format!("\"\\n{BATCH_BOUNDARY}\\n\" ++ path ++ \"\\n\"");
    let filesets: Vec<String> = paths.iter().map(|p| jj_fileset_arg(p)).collect();
    let mut args: Vec<&str> = vec!["file", "show", "-r", rev, "-T", &template];
    args.extend(filesets.iter().map(String::as_str));
    let output = run_jj_command(root, &args)?;
    Ok(parse_batched_files(output.as_bytes()))
}

impl JjBackend {
    fn read_file_content(
        &self,
        file_path: &Path,
        file_status: FileStatus,
        ref_commit: Option<&str>,
    ) -> Result<String> {
        let fileset = jj_fileset_arg(file_path);
        if let Some(commit) = ref_commit {
            run_jj_command(
                &self.info.root_path,
                ["file", "show", "-r", commit, &fileset],
            )
        } else if file_status == FileStatus::Deleted {
            if is_merge(&self.info.root_path, "@")? {
                // `@-` resolves to multiple revisions on a merge working copy,
                // so `jj file show -r @-` fails. Probe each parent individually
                // and degrade to empty content if no single parent holds it.
                for parent in parent_commit_ids(&self.info.root_path, "@")? {
                    if let Ok(content) = run_jj_command(
                        &self.info.root_path,
                        ["file", "show", "-r", &parent, &fileset],
                    ) {
                        return Ok(content);
                    }
                }
                Ok(String::new())
            } else {
                run_jj_command(&self.info.root_path, ["file", "show", "-r", "@-", &fileset])
            }
        } else {
            crate::vcs::read_workdir_file(&self.info.root_path, file_path).ok_or_else(|| {
                TuicrError::VcsCommand(format!(
                    "failed to read {} from the working tree",
                    file_path.to_string_lossy()
                ))
            })
        }
    }
}

fn parent_commit_ids(root: &Path, rev: &str) -> Result<Vec<String>> {
    let revset = format!("parents({})", rev);
    let output = run_jj_command(
        root,
        [
            "log",
            "-r",
            &revset,
            "--no-graph",
            "-T",
            "commit_id ++ \"\\n\"",
        ],
    )?;
    Ok(output
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect())
}

/// Whether `rev` has more than one parent, so that `{rev}-` names several
/// revisions and can't be passed where jj expects exactly one.
fn is_merge(root: &Path, rev: &str) -> Result<bool> {
    Ok(parent_commit_ids(root, rev)?.len() > 1)
}

/// `jj_show_batch`, except that a merge's base has no single revision to
/// show, so the old side keeps its per-hunk highlighting instead.
fn jj_show_batch_unless_merge(
    merge: bool,
) -> impl Fn(&Path, &str, &[PathBuf]) -> Result<HashMap<PathBuf, String>> {
    move |root, rev, paths| {
        if merge && rev.ends_with('-') {
            Ok(HashMap::new())
        } else {
            jj_show_batch(root, rev, paths)
        }
    }
}

/// Run a jj command and return its stdout.
fn run_jj_command<I, S>(root: &Path, args: I) -> Result<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<std::ffi::OsStr>,
{
    let args: Vec<S> = args.into_iter().collect();
    let output = Command::new("jj")
        .arg("--color=never")
        .current_dir(root)
        .args(args.iter().map(|arg| arg.as_ref()))
        .output()
        .map_err(|e| TuicrError::VcsCommand(format!("Failed to run jj: {}", e)))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let rendered_args = args
            .iter()
            .map(|arg| arg.as_ref().to_string_lossy())
            .collect::<Vec<_>>()
            .join(" ");
        return Err(TuicrError::VcsCommand(format!(
            "jj {} failed: {}",
            rendered_args, stderr
        )));
    }

    Ok(String::from_utf8_lossy(&output.stdout).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::LineOrigin;
    use crate::vcs::RevisionDiffTarget;
    use std::fs;
    use std::sync::OnceLock;

    /// Check if jj command is available
    fn jj_available() -> bool {
        Command::new("jj")
            .arg("--version")
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
    }

    /// Point `JJ_CONFIG` at a throwaway config file that disables commit
    /// signing, for the lifetime of this test process.
    ///
    /// `--config signing.behavior=drop` on `jj_cmd()`'s own invocations
    /// isn't enough: `JjBackend` methods under test (e.g.
    /// `get_working_tree_diff`) shell out to `jj` themselves via
    /// `run_jj_command`, and that production code path must stay
    /// unmodified so real users' signing config keeps working. Overriding
    /// `JJ_CONFIG` on the test process's environment means every `jj`
    /// child process spawned for the rest of this run inherits it,
    /// including ones spawned by the backend under test, without ever
    /// touching the developer's real `~/.config/jj`. This keeps
    /// contributors with `signing.behavior = "own"` configured globally
    /// from being prompted to sign throwaway commits in temp repos.
    fn disable_jj_signing_for_tests() {
        static CONFIG_DIR: OnceLock<tempfile::TempDir> = OnceLock::new();
        CONFIG_DIR.get_or_init(|| {
            let dir = tempfile::Builder::new()
                .prefix("tuicr-test-jj-config-")
                .tempdir()
                .expect("failed to create temp dir for jj test config");
            let config_path = dir.path().join("jj-config.toml");
            fs::write(
                &config_path,
                "signing.behavior = \"drop\"\n\
                 user.name = \"Tuicr Test\"\n\
                 user.email = \"tuicr@example.com\"\n",
            )
            .expect("failed to write throwaway jj test config");
            let _env_guard = crate::TEST_ENV_LOCK
                .lock()
                .unwrap_or_else(|err| err.into_inner());
            // SAFETY: serialized via `TEST_ENV_LOCK` and `OnceLock`, so this
            // runs once per process without racing against other env-mutating
            // tests; nothing else in this crate reads or writes `JJ_CONFIG`.
            unsafe {
                std::env::set_var("JJ_CONFIG", &config_path);
            }
            dir
        });
    }

    /// `jj` invocation with commit signing disabled. Overrides any global
    /// `signing.behavior = "own"` config so contributors who sign their own
    /// commits aren't prompted to sign throwaway commits in these temp repos.
    fn jj_cmd() -> Command {
        disable_jj_signing_for_tests();
        let mut cmd = Command::new("jj");
        cmd.args(["--config", "signing.behavior=drop"]);
        cmd
    }

    /// Discover a Jujutsu repository from a specific directory
    fn discover_in(path: &Path) -> Result<JjBackend> {
        let root_output = jj_cmd()
            .args(["root", "--color=never"])
            .current_dir(path)
            .output()
            .map_err(|e| TuicrError::VcsCommand(format!("Failed to run jj: {}", e)))?;

        if !root_output.status.success() {
            return Err(TuicrError::NotARepository);
        }

        let root_path = path_from_line_output(&root_output.stdout);

        JjBackend::from_path(root_path, DiffWhitespaceMode::Normal)
    }

    /// Create a temporary jj repo for testing.
    /// Returns None if jj is not available.
    fn setup_test_repo() -> Option<tempfile::TempDir> {
        if !jj_available() {
            return None;
        }

        let temp_dir = tempfile::tempdir().expect("Failed to create temp dir");
        let root = temp_dir.path();

        // Initialize jj repo (jj init creates a git-backed repo by default)
        let output = jj_cmd()
            .args(["git", "init"])
            .current_dir(root)
            .output()
            .expect("Failed to init jj repo");

        if !output.status.success() {
            eprintln!(
                "jj git init failed: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            return None;
        }

        // Create initial file
        fs::write(root.join("hello.txt"), "hello world\n").expect("Failed to write file");

        // Snapshot the changes (jj auto-tracks files)
        jj_cmd()
            .args(["commit", "-m", "Initial commit"])
            .current_dir(root)
            .output()
            .expect("Failed to commit");

        // Make a modification
        fs::write(root.join("hello.txt"), "hello world\nmodified line\n")
            .expect("Failed to modify file");

        Some(temp_dir)
    }

    /// `--all-files` stays Git-only: jj keeps the trait defaults, and a
    /// colocated repository reaches Git through `detect_tracked_paths_vcs`.
    #[test]
    fn should_not_list_tracked_paths_for_all_files() {
        let Some(temp) = setup_test_repo() else {
            eprintln!("Skipping test: jj command not available");
            return;
        };
        let backend = discover_in(temp.path()).expect("discover jj");
        assert!(matches!(
            backend.list_tracked_paths(temp.path()),
            Err(TuicrError::UnsupportedOperation(_))
        ));
        assert_eq!(backend.short_head_id(), "none");
    }

    #[test]
    fn empty_description_uses_jj_wording() {
        assert_eq!(
            summary_and_body(""),
            ("(no description set)".to_string(), None)
        );
        assert_eq!(
            summary_and_body("  \n"),
            ("(no description set)".to_string(), None)
        );
        // Only an entirely blank description gets the placeholder.
        assert_eq!(
            summary_and_body("\nBody"),
            (String::new(), Some("Body".to_string()))
        );
    }

    #[test]
    fn should_report_a_working_copy_commit_without_drafts() {
        let Some(temp) = setup_test_repo() else {
            eprintln!("Skipping test: jj command not available");
            return;
        };

        let backend = discover_in(temp.path()).expect("Failed to discover jj repo");

        assert_eq!(
            backend.working_copy_model(),
            WorkingCopyModel::WorkingCopyCommit
        );
        crate::vcs::traits::assert_revision_drafts_unsupported(&backend);
    }

    #[test]
    fn test_jj_discover() {
        let Some(temp) = setup_test_repo() else {
            eprintln!("Skipping test: jj command not available");
            return;
        };

        // Use discover_in to avoid set_current_dir race conditions
        let backend = discover_in(temp.path()).expect("Failed to discover jj repo");
        let info = backend.info();

        // Canonicalize temp path to handle macOS /var -> /private/var symlink
        let expected_path = temp.path().canonicalize().unwrap();
        assert_eq!(info.root_path, expected_path);
        assert_eq!(info.vcs_type, VcsType::Jujutsu);
        assert!(!info.head_commit.is_empty());
    }

    #[test]
    fn test_jj_working_tree_diff() {
        let Some(temp) = setup_test_repo() else {
            eprintln!("Skipping test: jj command not available");
            return;
        };

        // Use from_path directly to avoid set_current_dir race conditions
        let backend = JjBackend::from_path(temp.path().to_path_buf(), DiffWhitespaceMode::Normal)
            .expect("Failed to create jj backend");

        // Canonicalize temp path to handle macOS /var -> /private/var symlink
        let expected_path = temp.path().canonicalize().unwrap();
        assert_eq!(backend.info().root_path, expected_path);
        assert_eq!(backend.info().vcs_type, VcsType::Jujutsu);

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
    fn test_jj_uses_template_paths_instead_of_git_headers() {
        let Some(temp) = setup_test_repo() else {
            eprintln!("Skipping test: jj command not available");
            return;
        };
        let path = PathBuf::from("日本語 b/left and right.txt");
        fs::create_dir_all(temp.path().join(path.parent().unwrap())).unwrap();
        fs::write(temp.path().join(&path), "base\n").unwrap();
        jj_cmd()
            .args(["commit", "-m", "add ambiguous path"])
            .current_dir(temp.path())
            .output()
            .unwrap();
        fs::write(temp.path().join(&path), "base\nchanged\n").unwrap();

        let backend = JjBackend::from_path(temp.path().to_path_buf(), DiffWhitespaceMode::Normal)
            .expect("Failed to create jj backend");
        let files = backend
            .get_working_tree_diff(&SyntaxHighlighter::default())
            .expect("structured jj diff should parse");

        assert_eq!(files.len(), 1);
        assert_eq!(files[0].new_path.as_deref(), Some(path.as_path()));
    }

    #[test]
    fn test_jj_diff_surfaces_noop_file_when_whitespace_only_diff_is_empty() {
        let Some(temp) = setup_test_repo() else {
            eprintln!("Skipping test: jj command not available");
            return;
        };

        fs::write(temp.path().join("hello.txt"), " hello world \n")
            .expect("Failed to write whitespace-only edit");
        let backend =
            JjBackend::from_path(temp.path().to_path_buf(), DiffWhitespaceMode::IgnoreAll)
                .expect("Failed to create jj backend");

        let files = backend
            .get_working_tree_diff(&SyntaxHighlighter::default())
            .expect("whitespace-only edit may surface as a no-op diff file");
        assert_eq!(files.len(), 1);
        assert!(files[0].hunks.is_empty());

        fs::write(temp.path().join("hello.txt"), " hello ship \n")
            .expect("Failed to write non-whitespace edit");
        let files = backend
            .get_working_tree_diff(&SyntaxHighlighter::default())
            .expect("non-whitespace edit should still produce a diff");
        assert_eq!(files.len(), 1);
    }

    #[test]
    fn test_jj_working_tree_with_commits_surfaces_noop_file_for_whitespace_only_diff() {
        let Some(temp) = setup_test_repo() else {
            eprintln!("Skipping test: jj command not available");
            return;
        };

        fs::write(temp.path().join("hello.txt"), " hello world \n")
            .expect("Failed to write whitespace-only edit");
        let output = jj_cmd()
            .args(["commit", "-m", "Whitespace commit"])
            .current_dir(temp.path())
            .output()
            .expect("Failed to commit whitespace edit");
        assert!(
            output.status.success(),
            "jj commit failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );

        let backend =
            JjBackend::from_path(temp.path().to_path_buf(), DiffWhitespaceMode::IgnoreAll)
                .expect("Failed to create jj backend");
        let commits = backend
            .get_recent_commits(0, 10)
            .expect("Failed to get commits");
        let whitespace_commit = commits
            .iter()
            .find(|commit| commit.summary == "Whitespace commit")
            .expect("Expected whitespace commit");

        let files = backend
            .get_working_tree_with_commits_diff(
                std::slice::from_ref(&whitespace_commit.id),
                &SyntaxHighlighter::default(),
            )
            .expect("whitespace-only edit may surface as a no-op diff file");
        assert_eq!(files.len(), 1);
        assert!(files[0].hunks.is_empty());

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

    fn write_mixed_jj_files(root: &Path) {
        fs::write(root.join("data.json"), "{\"a\":1}\n").unwrap();
        fs::write(root.join("lib.rs"), "fn x(){}\n").unwrap();
        fs::write(root.join("app.py"), "x = 1\n").unwrap();
        fs::write(root.join("cfg.yaml"), "a: 1\n").unwrap();
        jj_cmd()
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

    fn jj_file<'a>(files: &'a [DiffFile], path: &str) -> Option<&'a DiffFile> {
        files
            .iter()
            .find(|file| file.display_path() == Path::new(path))
    }

    #[test]
    fn test_jj_auto_whitespace_mixed_extensions_and_noop_files() {
        let Some(temp) = setup_test_repo() else {
            eprintln!("Skipping test: jj command not available");
            return;
        };
        write_mixed_jj_files(temp.path());

        let auto = JjBackend::from_path(
            temp.path().to_path_buf(),
            DiffWhitespaceMode::Auto(crate::vcs::WhitespaceAutoPolicy::builtin()),
        )
        .expect("Failed to create jj backend");
        let files = auto
            .get_working_tree_diff(&SyntaxHighlighter::default())
            .expect("auto mixed jj diff");
        let json = jj_file(&files, "data.json").expect("jj keeps noop files in metadata");
        assert!(
            json.hunks.is_empty(),
            "json whitespace-only change should be a jj no-op file"
        );
        let rust = jj_file(&files, "lib.rs").expect("jj keeps rust noop files");
        assert!(rust.hunks.is_empty());
        assert!(
            !jj_file(&files, "app.py")
                .expect("python whitespace should remain")
                .hunks
                .is_empty()
        );
        assert!(
            !jj_file(&files, "cfg.yaml")
                .expect("yaml whitespace should remain")
                .hunks
                .is_empty()
        );
        assert!(
            jj_file(&files, "hello.txt").is_some(),
            "metadata and patch alignment should keep the original modified file"
        );

        let ignore_all =
            JjBackend::from_path(temp.path().to_path_buf(), DiffWhitespaceMode::IgnoreAll)
                .expect("Failed to create jj backend");
        let files = ignore_all
            .get_working_tree_diff(&SyntaxHighlighter::default())
            .expect("ignore-all still has files");
        assert!(
            jj_file(&files, "app.py")
                .map(|file| file.hunks.is_empty())
                .unwrap_or(true)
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
            "unexpected jj command failure must not look like a clean review: {err}"
        );
    }

    #[test]
    fn test_jj_fetch_context_lines() {
        let Some(temp) = setup_test_repo() else {
            eprintln!("Skipping test: jj command not available");
            return;
        };

        // Use from_path directly to avoid set_current_dir race conditions
        let backend = JjBackend::from_path(temp.path().to_path_buf(), DiffWhitespaceMode::Normal)
            .expect("Failed to create jj backend");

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
    /// Returns None if jj is not available.
    fn setup_test_repo_with_commits() -> Option<tempfile::TempDir> {
        if !jj_available() {
            return None;
        }

        let temp_dir = tempfile::tempdir().expect("Failed to create temp dir");
        let root = temp_dir.path();

        // Initialize jj repo
        let output = jj_cmd()
            .args(["git", "init"])
            .current_dir(root)
            .output()
            .expect("Failed to init jj repo");

        if !output.status.success() {
            eprintln!(
                "jj git init failed: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            return None;
        }

        // First commit
        fs::write(root.join("file1.txt"), "first file\n").expect("Failed to write file");
        jj_cmd()
            .args(["commit", "-m", "First commit"])
            .current_dir(root)
            .output()
            .expect("Failed to commit");

        // Second commit
        fs::write(root.join("file2.txt"), "second file\n").expect("Failed to write file");
        jj_cmd()
            .args(["commit", "-m", "Second commit"])
            .current_dir(root)
            .output()
            .expect("Failed to commit");

        // Third commit - modify first file
        fs::write(root.join("file1.txt"), "first file\nmodified\n").expect("Failed to write file");
        jj_cmd()
            .args(["commit", "-m", "Third commit"])
            .current_dir(root)
            .output()
            .expect("Failed to commit");

        Some(temp_dir)
    }

    /// Stdout of a `jj log` template evaluated on `revset`.
    fn jj_log(root: &Path, revset: &str, template: &str) -> String {
        let output = jj_cmd()
            .args(["log", "-r", revset, "--no-graph", "-T", template])
            .current_dir(root)
            .output()
            .expect("Failed to run jj log");
        assert!(
            output.status.success(),
            "jj log failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    }

    #[test]
    fn test_jj_commit_ids_are_change_ids_that_survive_amends() {
        let Some(temp) = setup_test_repo_with_commits() else {
            eprintln!("Skipping test: jj command not available");
            return;
        };
        let root = temp.path();
        let backend = JjBackend::from_path(root.to_path_buf(), DiffWhitespaceMode::Normal)
            .expect("Failed to create jj backend");
        let second_change = jj_log(root, r#"description(substring:"Second")"#, "change_id");
        let second_commit = jj_log(root, r#"description(substring:"Second")"#, "commit_id");

        let id_of_second = |backend: &JjBackend| {
            backend
                .get_recent_commits(0, 10)
                .expect("Failed to get commits")
                .into_iter()
                .find(|c| c.summary.starts_with("Second"))
                .expect("Second commit is listed")
        };
        let before = id_of_second(&backend);
        assert_eq!(before.id, second_change);
        assert!(second_change.starts_with(&before.short_id));

        // Rewriting the commit changes its commit id but not its change id.
        let status = jj_cmd()
            .args(["describe", "-r", &second_change, "-m", "Second, reworded"])
            .current_dir(root)
            .output()
            .expect("Failed to describe");
        assert!(status.status.success());
        assert_ne!(
            jj_log(root, &second_change, "commit_id"),
            second_commit,
            "describe should rewrite the commit id"
        );
        let after = id_of_second(&backend);
        assert_eq!(after.id, before.id, "the id must survive the amend");

        // The stored id still resolves to the amended commit and diffs.
        let resolved = backend
            .get_commits_info(std::slice::from_ref(&before.id))
            .expect("Failed to resolve the id");
        assert_eq!(resolved.len(), 1);
        assert_eq!(resolved[0].summary, "Second, reworded");
        let files = backend
            .get_commit_range_diff(
                &ResolvedRevisionRange::from_commit_ids(
                    std::slice::from_ref(&before.id),
                    RevisionDiffTarget::CommitList,
                ),
                &SyntaxHighlighter::default(),
            )
            .expect("Failed to diff the change id");
        let paths: Vec<_> = files
            .iter()
            .map(|f| f.display_path().to_path_buf())
            .collect();
        assert_eq!(paths, [PathBuf::from("file2.txt")]);
    }

    #[test]
    fn test_jj_resolve_revision_range_returns_change_ids() {
        let Some(temp) = setup_test_repo_with_commits() else {
            eprintln!("Skipping test: jj command not available");
            return;
        };
        let root = temp.path();
        let backend = JjBackend::from_path(root.to_path_buf(), DiffWhitespaceMode::Normal)
            .expect("Failed to create jj backend");

        let range = backend
            .resolve_revision_range(
                r#"description(substring:"Second")::description(substring:"Third")"#,
            )
            .expect("Failed to resolve range");
        let expected = jj_log(
            root,
            r#"description(substring:"Second")::description(substring:"Third")"#,
            r#"change_id ++ " ""#,
        );
        let mut expected: Vec<&str> = expected.split_whitespace().collect();
        expected.reverse(); // oldest first
        assert_eq!(range.commit_ids.as_ref(), expected);
    }

    #[test]
    fn test_jj_get_commits_info_still_resolves_saved_commit_ids() {
        let Some(temp) = setup_test_repo_with_commits() else {
            eprintln!("Skipping test: jj command not available");
            return;
        };
        let root = temp.path();
        let backend = JjBackend::from_path(root.to_path_buf(), DiffWhitespaceMode::Normal)
            .expect("Failed to create jj backend");
        let commit_id = jj_log(root, r#"description(substring:"Second")"#, "commit_id");

        // A session written before change ids were used holds the commit id.
        let resolved = backend
            .get_commits_info(std::slice::from_ref(&commit_id))
            .expect("Failed to resolve the commit id");
        assert_eq!(resolved.len(), 1);
        assert_eq!(resolved[0].id, commit_id);
        assert_eq!(resolved[0].summary, "Second commit");
    }

    #[test]
    fn test_jj_divergent_change_ids_name_one_commit_each() {
        let Some(temp) = setup_test_repo_with_commits() else {
            eprintln!("Skipping test: jj command not available");
            return;
        };
        let root = temp.path();
        let backend = JjBackend::from_path(root.to_path_buf(), DiffWhitespaceMode::Normal)
            .expect("Failed to create jj backend");
        let change = jj_log(root, r#"description(substring:"Second")"#, "change_id");
        // Rewriting the commit from an operation that predates another rewrite leaves two
        // visible commits with one change id.
        let op = jj_log_op(root);
        for message in ["Second, reworded", "Second, other"] {
            let mut cmd = jj_cmd();
            if message == "Second, other" {
                cmd.arg(format!("--at-op={op}"));
            }
            let describe = cmd
                .args(["describe", "-r", &change, "-m", message])
                .current_dir(root)
                .output()
                .expect("Failed to describe");
            assert!(
                describe.status.success(),
                "{}",
                String::from_utf8_lossy(&describe.stderr)
            );
        }
        let ids = jj_log(
            root,
            &format!("change_id({change})"),
            r#"change_id ++ "/" ++ change_offset ++ " ""#,
        );
        let ids: Vec<String> = ids.split_whitespace().map(str::to_string).collect();
        assert_eq!(ids.len(), 2, "expected a divergent change: {ids:?}");

        let resolved = backend.get_commits_info(&ids).expect("Failed to resolve");
        let mut summaries: Vec<&str> = resolved.iter().map(|c| c.summary.as_str()).collect();
        summaries.sort_unstable();
        assert_eq!(summaries, ["Second, other", "Second, reworded"]);
        assert_eq!(
            resolved.iter().map(|c| c.id.clone()).collect::<Vec<_>>(),
            ids
        );
    }

    /// Short id of the newest jj operation.
    fn jj_log_op(root: &Path) -> String {
        let output = jj_cmd()
            .args(["op", "log", "--no-graph", "-n1", "-T", "id.short(12)"])
            .current_dir(root)
            .output()
            .expect("Failed to run jj op log");
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    }

    #[test]
    fn test_jj_get_recent_commits() {
        let Some(temp) = setup_test_repo_with_commits() else {
            eprintln!("Skipping test: jj command not available");
            return;
        };

        let backend = JjBackend::from_path(temp.path().to_path_buf(), DiffWhitespaceMode::Normal)
            .expect("Failed to create jj backend");

        let commits = backend
            .get_recent_commits(0, 5)
            .expect("Failed to get commits");

        // jj creates a working copy commit on top, so we may have 4 commits
        assert!(commits.len() >= 3, "Expected at least 3 commits");

        // All commits should have valid ids
        for commit in &commits {
            assert!(!commit.id.is_empty());
            assert!(!commit.short_id.is_empty());
        }

        // Check that our commit messages are present (may not be in exact order due to working copy)
        let summaries: Vec<_> = commits.iter().map(|c| c.summary.as_str()).collect();
        assert!(
            summaries.iter().any(|s| s.contains("First commit")),
            "Expected 'First commit' in {:?}",
            summaries
        );
        assert!(
            summaries.iter().any(|s| s.contains("Second commit")),
            "Expected 'Second commit' in {:?}",
            summaries
        );
        assert!(
            summaries.iter().any(|s| s.contains("Third commit")),
            "Expected 'Third commit' in {:?}",
            summaries
        );
    }

    #[test]
    fn test_jj_get_commit_range_diff() {
        let Some(temp) = setup_test_repo_with_commits() else {
            eprintln!("Skipping test: jj command not available");
            return;
        };

        let backend = JjBackend::from_path(temp.path().to_path_buf(), DiffWhitespaceMode::Normal)
            .expect("Failed to create jj backend");

        let commits = backend
            .get_recent_commits(0, 10)
            .expect("Failed to get commits");
        assert!(commits.len() >= 3, "Expected at least 3 commits");

        // Find the commits with our messages (skip empty working copy commit)
        let named_commits: Vec<_> = commits
            .iter()
            .filter(|c| {
                c.summary.contains("First commit")
                    || c.summary.contains("Second commit")
                    || c.summary.contains("Third commit")
            })
            .collect();

        if named_commits.len() >= 2 {
            // Get diff for two commits
            let oldest = &named_commits[named_commits.len() - 1]; // First commit
            let newest = &named_commits[0]; // Third commit

            let commit_ids = vec![oldest.id.clone(), newest.id.clone()];
            let diff = backend
                .get_commit_range_diff(
                    &ResolvedRevisionRange::from_owned_commit_ids(
                        commit_ids,
                        RevisionDiffTarget::CommitList,
                    ),
                    &SyntaxHighlighter::default(),
                )
                .expect("Failed to get commit range diff");

            // Should have changes
            assert!(!diff.is_empty(), "Expected non-empty diff");
        }
    }

    /// Repo from issue #786: `@` is a merge of `left` and `right` that edits
    /// an MDX file (full-file highlighted) and adds `merge.txt`.
    fn setup_test_repo_with_merge() -> Option<tempfile::TempDir> {
        if !jj_available() {
            return None;
        }
        let temp_dir = tempfile::tempdir().expect("Failed to create temp dir");
        let root = temp_dir.path();
        let jj = |args: &[&str]| {
            let out = jj_cmd()
                .args(args)
                .current_dir(root)
                .output()
                .expect("Failed to run jj");
            assert!(
                out.status.success(),
                "jj {:?} failed: {}",
                args,
                String::from_utf8_lossy(&out.stderr)
            );
        };
        jj(&["git", "init"]);
        fs::write(root.join("doc.mdx"), "# Notes\n\n<Callout>hi</Callout>\n").unwrap();
        jj(&["commit", "-m", "base"]);
        fs::write(root.join("left.txt"), "left\n").unwrap();
        jj(&["commit", "-m", "left"]);
        jj(&["bookmark", "create", "left", "-r", "@-"]);
        jj(&["new", "@--"]);
        fs::write(root.join("right.txt"), "right\n").unwrap();
        jj(&["commit", "-m", "right"]);
        jj(&["bookmark", "create", "right", "-r", "@-"]);
        jj(&["new", "left", "right", "-m", "merge"]);
        fs::write(root.join("merge.txt"), "merge\n").unwrap();
        fs::write(
            root.join("doc.mdx"),
            "# Notes\n\n<Callout>hello</Callout>\n",
        )
        .unwrap();
        Some(temp_dir)
    }

    fn sorted_paths(files: &[DiffFile]) -> Vec<String> {
        let mut paths: Vec<String> = files
            .iter()
            .map(|f| f.display_path().to_string_lossy().into_owned())
            .collect();
        paths.sort();
        paths
    }

    #[test]
    fn test_jj_merge_commit_diffs_against_merged_parents() {
        let Some(temp) = setup_test_repo_with_merge() else {
            eprintln!("Skipping test: jj command not available");
            return;
        };
        let backend = JjBackend::from_path(temp.path().to_path_buf(), DiffWhitespaceMode::Normal)
            .expect("Failed to create jj backend");
        let expected = vec!["doc.mdx".to_string(), "merge.txt".to_string()];

        // `tuicr -w`
        let files = backend
            .get_working_tree_diff(&SyntaxHighlighter::default())
            .expect("working-copy merge diff");
        assert_eq!(sorted_paths(&files), expected);

        // Selecting the merge commit in the commit list
        let merge = backend
            .get_recent_commits(0, 10)
            .expect("Failed to get commits")
            .into_iter()
            .find(|c| c.summary == "merge")
            .expect("Expected merge commit");
        let files = backend
            .get_commit_range_diff(
                &ResolvedRevisionRange::from_owned_commit_ids(
                    vec![merge.id.clone()],
                    RevisionDiffTarget::CommitList,
                ),
                &SyntaxHighlighter::default(),
            )
            .expect("merge commit diff");
        assert_eq!(sorted_paths(&files), expected);

        let files = backend
            .get_working_tree_with_commits_diff(
                std::slice::from_ref(&merge.id),
                &SyntaxHighlighter::default(),
            )
            .expect("merge commit plus working copy diff");
        assert_eq!(sorted_paths(&files), expected);
    }

    /// Create a test repo with a renamed file (no content changes).
    fn setup_test_repo_with_rename() -> Option<tempfile::TempDir> {
        if !jj_available() {
            return None;
        }

        let temp_dir = tempfile::tempdir().expect("Failed to create temp dir");
        let root = temp_dir.path();

        // Initialize jj repo
        let output = jj_cmd()
            .args(["git", "init"])
            .current_dir(root)
            .output()
            .expect("Failed to init jj repo");

        if !output.status.success() {
            return None;
        }

        // Create and commit a file
        fs::write(root.join("original.txt"), "file content\n").expect("Failed to write file");
        jj_cmd()
            .args(["commit", "-m", "Add original file"])
            .current_dir(root)
            .output()
            .expect("Failed to commit");

        // Rename the file using jj file track after manual rename
        fs::rename(root.join("original.txt"), root.join("renamed.txt"))
            .expect("Failed to rename file");

        Some(temp_dir)
    }

    #[test]
    fn test_jj_renamed_file_without_content_changes() {
        let Some(temp) = setup_test_repo_with_rename() else {
            eprintln!("Skipping test: jj command not available");
            return;
        };

        let backend = JjBackend::from_path(temp.path().to_path_buf(), DiffWhitespaceMode::Normal)
            .expect("Failed to create jj backend");

        let files = backend
            .get_working_tree_diff(&SyntaxHighlighter::default())
            .expect("Failed to get diff");

        // jj should detect the rename
        // Note: jj may show this as delete + add if it doesn't detect the rename
        assert!(!files.is_empty(), "Expected at least one file change");

        // Verify we can get display_path without panic (the bug we fixed)
        for file in &files {
            let _path = file.display_path();
        }
    }

    /// Create a test repo with a binary file.
    fn setup_test_repo_with_binary() -> Option<tempfile::TempDir> {
        if !jj_available() {
            return None;
        }

        let temp_dir = tempfile::tempdir().expect("Failed to create temp dir");
        let root = temp_dir.path();

        // Initialize jj repo
        let output = jj_cmd()
            .args(["git", "init"])
            .current_dir(root)
            .output()
            .expect("Failed to init jj repo");

        if !output.status.success() {
            return None;
        }

        // Create a binary file (PNG header bytes)
        let png_header: [u8; 8] = [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];
        fs::write(root.join("image.png"), png_header).expect("Failed to write binary file");

        Some(temp_dir)
    }

    #[test]
    fn test_jj_binary_file_added() {
        let Some(temp) = setup_test_repo_with_binary() else {
            eprintln!("Skipping test: jj command not available");
            return;
        };

        let backend = JjBackend::from_path(temp.path().to_path_buf(), DiffWhitespaceMode::Normal)
            .expect("Failed to create jj backend");

        let files = backend
            .get_working_tree_diff(&SyntaxHighlighter::default())
            .expect("Failed to get diff");

        assert_eq!(files.len(), 1, "Expected one file");

        let file = &files[0];
        // Verify we can get display_path without panic (the bug we fixed)
        let path = file.display_path();
        assert_eq!(path.to_str().unwrap(), "image.png");
        assert_eq!(file.status, FileStatus::Added);
    }

    #[test]
    fn test_jj_binary_file_deleted() {
        let Some(temp) = setup_test_repo_with_binary() else {
            eprintln!("Skipping test: jj command not available");
            return;
        };

        let root = temp.path();

        // Commit the binary file first
        jj_cmd()
            .args(["commit", "-m", "Add binary file"])
            .current_dir(root)
            .output()
            .expect("Failed to commit");

        // Delete the binary file
        fs::remove_file(root.join("image.png")).expect("Failed to delete file");

        let backend = JjBackend::from_path(temp.path().to_path_buf(), DiffWhitespaceMode::Normal)
            .expect("Failed to create jj backend");

        let files = backend
            .get_working_tree_diff(&SyntaxHighlighter::default())
            .expect("Failed to get diff");

        assert_eq!(files.len(), 1, "Expected one file");

        let file = &files[0];
        // Verify we can get display_path without panic (the bug we fixed)
        let path = file.display_path();
        assert_eq!(path.to_str().unwrap(), "image.png");
        assert_eq!(file.status, FileStatus::Deleted);
    }

    /// Create a test repo with a bookmark on the current revision.
    fn setup_test_repo_with_bookmark_on_current() -> Option<tempfile::TempDir> {
        if !jj_available() {
            return None;
        }

        let temp_dir = tempfile::tempdir().expect("Failed to create temp dir");
        let root = temp_dir.path();

        // Initialize jj repo
        let output = jj_cmd()
            .args(["git", "init"])
            .current_dir(root)
            .output()
            .expect("Failed to init jj repo");

        if !output.status.success() {
            return None;
        }

        // Create initial file and commit
        fs::write(root.join("file.txt"), "content\n").expect("Failed to write file");
        jj_cmd()
            .args(["commit", "-m", "Initial commit"])
            .current_dir(root)
            .output()
            .expect("Failed to commit");

        // Create a bookmark on @
        jj_cmd()
            .args(["bookmark", "create", "my-feature", "-r", "@"])
            .current_dir(root)
            .output()
            .expect("Failed to create bookmark");

        Some(temp_dir)
    }

    /// Set up a jj repo with a committed Vue file ready to be edited.
    fn setup_test_repo_with_vue() -> Option<tempfile::TempDir> {
        if !jj_available() {
            return None;
        }

        let temp_dir = tempfile::tempdir().expect("Failed to create temp dir");
        let root = temp_dir.path();

        let output = jj_cmd()
            .args(["git", "init"])
            .current_dir(root)
            .output()
            .expect("Failed to init jj repo");
        if !output.status.success() {
            return None;
        }

        let initial = "<template>\n  <div>{{ msg }}</div>\n</template>\n\n<script setup>\nimport { ref } from 'vue'\nconst msg = ref('hi')\nconst other = 1\n</script>\n";
        fs::write(root.join("App.vue"), initial).expect("Failed to write Vue file");

        jj_cmd()
            .args(["commit", "-m", "Add Vue file"])
            .current_dir(root)
            .output()
            .expect("Failed to commit");

        let edited = "<template>\n  <div>{{ msg }}</div>\n</template>\n\n<script setup>\nimport { ref } from 'vue'\nconst msg = ref('hello')\nconst other = 1\n</script>\n";
        fs::write(root.join("App.vue"), edited).expect("Failed to modify Vue file");

        Some(temp_dir)
    }

    #[test]
    fn test_jj_highlights_vue_script_hunk_using_full_file_context() {
        let Some(temp) = setup_test_repo_with_vue() else {
            eprintln!("Skipping test: jj command not available");
            return;
        };

        let backend = JjBackend::from_path(temp.path().to_path_buf(), DiffWhitespaceMode::Normal)
            .expect("Failed to create jj backend");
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

    /// Create a repo whose only file lives under a directory with fileset meta
    /// characters in its name, so every `jj file show` call has to quote it.
    fn setup_test_repo_with_meta_char_path() -> Option<(tempfile::TempDir, PathBuf)> {
        if !jj_available() {
            return None;
        }

        let temp_dir = tempfile::tempdir().expect("Failed to create temp dir");
        let root = temp_dir.path();

        let output = jj_cmd()
            .args(["git", "init"])
            .current_dir(root)
            .output()
            .expect("Failed to init jj repo");
        if !output.status.success() {
            return None;
        }

        // Vue so the diff goes through the container full-file highlight path,
        // which batches paths into a single `jj file show`.
        let rel = PathBuf::from("routes/(app)/+page.vue");
        fs::create_dir_all(root.join(rel.parent().unwrap())).expect("Failed to create dir");
        let initial = "<template>\n  <div>{{ msg }}</div>\n</template>\n\n<script setup>\nimport { ref } from 'vue'\nconst msg = ref('hi')\nconst other = 1\n</script>\n";
        fs::write(root.join(&rel), initial).expect("Failed to write Vue file");

        jj_cmd()
            .args(["commit", "-m", "Add Vue file"])
            .current_dir(root)
            .output()
            .expect("Failed to commit");

        let edited = "<template>\n  <div>{{ msg }}</div>\n</template>\n\n<script setup>\nimport { ref } from 'vue'\nconst msg = ref('hello')\nconst other = 1\n</script>\n";
        fs::write(root.join(&rel), edited).expect("Failed to modify Vue file");

        Some((temp_dir, rel))
    }

    #[test]
    fn test_jj_fileset_arg_quotes_meta_characters() {
        assert_eq!(
            jj_fileset_arg(Path::new("routes/(app)/+page.svelte")),
            r#"root-file:"routes/(app)/+page.svelte""#
        );
        assert_eq!(
            jj_fileset_arg(Path::new(r#"we"ird\name.txt"#)),
            r#"root-file:"we\"ird\\name.txt""#
        );
    }

    #[test]
    fn test_jj_handles_paths_with_fileset_meta_characters() {
        let Some((temp, rel)) = setup_test_repo_with_meta_char_path() else {
            eprintln!("Skipping test: jj command not available");
            return;
        };

        let backend = JjBackend::from_path(temp.path().to_path_buf(), DiffWhitespaceMode::Normal)
            .expect("Failed to create jj backend");

        // The batched `jj file show` behind container highlighting must not
        // choke on the parentheses in the path.
        let files = backend
            .get_working_tree_diff(&SyntaxHighlighter::default())
            .expect("diff should succeed for a path with fileset meta characters");
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].new_path.as_deref(), Some(rel.as_path()));

        let lines = backend
            .fetch_context_lines(&rel, FileStatus::Modified, Some("@-"), 1, 2)
            .expect("context lines should be fetchable for a meta-character path");
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].content, "<template>");

        let count = backend
            .file_line_count(&rel, FileStatus::Modified, Some("@-"))
            .expect("line count should be readable for a meta-character path");
        assert_eq!(count, 9);
    }

    #[test]
    fn test_jj_bookmark_on_current_revision() {
        let Some(temp) = setup_test_repo_with_bookmark_on_current() else {
            eprintln!("Skipping test: jj command not available");
            return;
        };

        let backend = JjBackend::from_path(temp.path().to_path_buf(), DiffWhitespaceMode::Normal)
            .expect("Failed to create jj backend");
        let info = backend.info();

        assert_eq!(
            info.branch_name.as_deref(),
            Some("my-feature"),
            "Expected bookmark 'my-feature' to be detected"
        );
    }

    /// Create a test repo with a bookmark on an ancestor revision.
    fn setup_test_repo_with_bookmark_on_ancestor() -> Option<tempfile::TempDir> {
        if !jj_available() {
            return None;
        }

        let temp_dir = tempfile::tempdir().expect("Failed to create temp dir");
        let root = temp_dir.path();

        // Initialize jj repo
        let output = jj_cmd()
            .args(["git", "init"])
            .current_dir(root)
            .output()
            .expect("Failed to init jj repo");

        if !output.status.success() {
            return None;
        }

        // Create initial file and commit
        fs::write(root.join("file.txt"), "content\n").expect("Failed to write file");
        jj_cmd()
            .args(["commit", "-m", "Initial commit"])
            .current_dir(root)
            .output()
            .expect("Failed to commit");

        // Create a bookmark on the commit we just made (now @-)
        jj_cmd()
            .args(["bookmark", "create", "main", "-r", "@-"])
            .current_dir(root)
            .output()
            .expect("Failed to create bookmark");

        // Make another commit so @ is ahead of the bookmark
        fs::write(root.join("file2.txt"), "more content\n").expect("Failed to write file");
        jj_cmd()
            .args(["commit", "-m", "Second commit"])
            .current_dir(root)
            .output()
            .expect("Failed to commit");

        Some(temp_dir)
    }

    #[test]
    fn test_jj_bookmark_on_ancestor_revision() {
        let Some(temp) = setup_test_repo_with_bookmark_on_ancestor() else {
            eprintln!("Skipping test: jj command not available");
            return;
        };

        let backend = JjBackend::from_path(temp.path().to_path_buf(), DiffWhitespaceMode::Normal)
            .expect("Failed to create jj backend");
        let info = backend.info();

        assert_eq!(
            info.branch_name.as_deref(),
            Some("main"),
            "Expected ancestor bookmark 'main' to be detected"
        );
    }

    /// Create a test repo with no bookmarks.
    fn setup_test_repo_without_bookmarks() -> Option<tempfile::TempDir> {
        if !jj_available() {
            return None;
        }

        let temp_dir = tempfile::tempdir().expect("Failed to create temp dir");
        let root = temp_dir.path();

        // Initialize jj repo
        let output = jj_cmd()
            .args(["git", "init"])
            .current_dir(root)
            .output()
            .expect("Failed to init jj repo");

        if !output.status.success() {
            return None;
        }

        // Create initial file and commit (no bookmarks)
        fs::write(root.join("file.txt"), "content\n").expect("Failed to write file");
        jj_cmd()
            .args(["commit", "-m", "Initial commit"])
            .current_dir(root)
            .output()
            .expect("Failed to commit");

        Some(temp_dir)
    }

    #[test]
    fn test_jj_no_bookmarks() {
        let Some(temp) = setup_test_repo_without_bookmarks() else {
            eprintln!("Skipping test: jj command not available");
            return;
        };

        let backend = JjBackend::from_path(temp.path().to_path_buf(), DiffWhitespaceMode::Normal)
            .expect("Failed to create jj backend");
        let info = backend.info();

        assert!(
            info.branch_name.is_none(),
            "Expected no bookmark when none exist, got {:?}",
            info.branch_name
        );
    }

    #[test]
    fn test_jj_revision_ids_are_not_colored() {
        let Some(temp) = setup_test_repo_with_commits() else {
            eprintln!("Skipping test: jj command not available");
            return;
        };

        // Force color output regardless of whether stdout is a tty
        let output = Command::new("jj")
            .args(["config", "set", "--repo", "ui.color", "always"])
            .current_dir(temp.path())
            .output()
            .expect("Failed to configure jj colors");

        assert!(
            output.status.success(),
            "Failed to enable colors: {}",
            String::from_utf8_lossy(&output.stderr)
        );

        let backend = JjBackend::from_path(temp.path().to_path_buf(), DiffWhitespaceMode::Normal)
            .expect("Failed to create backend");

        let commits = backend
            .get_recent_commits(0, 10)
            .expect("Failed to get commits");

        assert!(
            !commits.is_empty(),
            "Expected at least one commit from setup_test_repo_with_commits"
        );

        for commit in commits {
            assert!(
                !commit.id.contains('\x1b'),
                "Commit id contains ANSI escapes: {:?}",
                commit.id
            );

            assert!(
                !commit.short_id.contains('\x1b'),
                "Short id contains ANSI escapes: {:?}",
                commit.short_id
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn test_jj_context_and_line_count_do_not_follow_symlinks() {
        use std::os::unix::fs::symlink;

        let Some(temp) = setup_test_repo() else {
            eprintln!("Skipping test: jj command not available");
            return;
        };

        let outside = tempfile::tempdir().unwrap();
        let secret = outside.path().join("secret.txt");
        fs::write(
            &secret,
            "TOP_SECRET
line 2
",
        )
        .unwrap();
        symlink(&secret, temp.path().join("link.txt")).unwrap();

        let backend = JjBackend::from_path(temp.path().to_path_buf(), DiffWhitespaceMode::Normal)
            .expect("Failed to create backend");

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
    fn test_jj_deleted_file_context_and_line_count_on_merge_working_copy() {
        let Some(temp) = setup_test_repo_with_merge() else {
            eprintln!("Skipping test: jj command not available");
            return;
        };
        // Delete a file that came from one of the merge parents while @ is a merge.
        fs::remove_file(temp.path().join("right.txt")).unwrap();

        let backend = JjBackend::from_path(temp.path().to_path_buf(), DiffWhitespaceMode::Normal)
            .expect("Failed to create jj backend");

        let count = backend
            .file_line_count(Path::new("right.txt"), FileStatus::Deleted, None)
            .expect("file_line_count on deleted file in merge working copy should succeed");
        assert_eq!(count, 1);

        let lines = backend
            .fetch_context_lines(Path::new("right.txt"), FileStatus::Deleted, None, 1, 1)
            .expect("fetch_context_lines on deleted file in merge working copy should succeed");
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].content, "right");
    }

    #[test]
    fn test_jj_rejects_malformed_records() {
        assert!(parse_commit_records("").unwrap().is_empty());
        assert!(parse_commit_records("id\0id\0\"text\"\x01").is_err());
        let error = parse_commit_records("id\0id\0\"text\"\0\"a@b\"\x002026-12-31 08:27:45\0c\x01")
            .unwrap_err();
        assert!(error.to_string().contains("invalid time"), "{error}");
    }

    #[test]
    fn test_jj_reads_commit_times_and_control_characters() {
        let Some(temp_dir) = setup_test_repo() else {
            eprintln!("Skipping test: jj command not available");
            return;
        };
        let root = temp_dir.path();
        let described = jj_cmd()
            .args([
                "--config",
                "debug.commit-timestamp='2020-01-02T03:04:05+01:00'",
                "describe",
                "-m",
                "odd \u{1} \"subject\"\n\nbody",
            ])
            .current_dir(root)
            .output()
            .unwrap();
        assert!(described.status.success(), "{described:?}");
        let backend = discover_in(root).unwrap();

        let recent = backend.get_recent_commits(0, 5).unwrap();
        let by_id = backend.get_commits_info(&[recent[0].id.clone()]).unwrap();

        for commit in [&recent[0], &by_id[0]] {
            assert_eq!(commit.summary, "odd \u{1} \"subject\"");
            assert_eq!(commit.body.as_deref(), Some("body"));
            assert_eq!(commit.author, "tuicr@example.com");
            assert_eq!(commit.time.to_rfc3339(), "2020-01-02T02:04:05+00:00");
        }
    }

    // Windows drops trailing spaces from directory names.
    #[cfg(unix)]
    #[test]
    fn test_jj_opens_a_repository_whose_directory_ends_in_a_space() {
        if !jj_available() {
            eprintln!("Skipping test: jj command not available");
            return;
        }
        let temp_dir = tempfile::tempdir().unwrap();
        let root = temp_dir.path().join("repo ");
        fs::create_dir(&root).unwrap();
        let init = jj_cmd()
            .args(["git", "init"])
            .current_dir(&root)
            .output()
            .unwrap();
        assert!(init.status.success(), "{init:?}");

        let backend = JjBackend::discover_from(&root, DiffWhitespaceMode::Normal).unwrap();
        assert_eq!(backend.info().root_path, root.canonicalize().unwrap());
    }
}
