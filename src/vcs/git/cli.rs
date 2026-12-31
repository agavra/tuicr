use std::collections::HashMap;
use std::ffi::OsStr;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use chrono::{TimeZone, Utc};

use crate::error::{Result, TuicrError};
use crate::model::{DiffFile, DiffHunk, DiffLine, FileStatus, LineOrigin, LineSide};
use crate::syntax::SyntaxHighlighter;
use crate::vcs::diff_parser;
use crate::vcs::git::raw::{
    FileMetadata, NO_USER_DIFF_CONFIG, pair_metadata_with_patch,
    parse_raw_metadata_from_patch_output, parse_raw_patch_output, patch_text_from_raw_patch_output,
    path_buf_from_bytes, split_patch_blocks, unmerged_file_patch,
};
use crate::vcs::whitespace::{WhitespaceComparison, materialize_diff};
use crate::vcs::{
    ChangeKind, CommitInfo, DiffWhitespaceMode, ResolvedRevisionRange, RevisionDiffTarget,
    VcsBackend, VcsChangeStatus, VcsInfo, WorkingCopyModel,
};
use crate::vcs::{
    container_file_paths, enhance_with_full_file_highlight, path_from_line_output,
    slice_context_lines, tabify,
};

use super::repository::summary_and_body;
use super::{
    GitRepoMode, RevisionExpression, git_bool_config_enabled, git_command_error, git_config_entry,
    git_fsmonitor_config_enabled, run_git_command, use_literal_pathspecs,
};

// Untracked files larger than this are shown in the file list but their
// content is not parsed: they are likely logs, dumps, or build artefacts.
const MAX_UNTRACKED_FILE_SIZE: u64 = 10 * 1_024 * 1_024;

// `%H` id, `%h` short id, `%aN` author name (respects `.mailmap`), `%ct` timestamp, `%B` body.
const COMMIT_FORMAT: &str = "--format=%H%x00%h%x00%aN%x00%ct%x00%B%x1e";

#[derive(Debug)]
pub struct GitCliBackend {
    root_path: PathBuf,
    info: VcsInfo,
    repo_mode: GitRepoMode,
    untracked_cache: bool,
    fsmonitor: bool,
    whitespace_mode: DiffWhitespaceMode,
    include_untracked: bool,
}

#[derive(Clone, Copy)]
enum GitContentSource<'a> {
    None,
    Workdir,
    Index,
    Revision(&'a str),
}

impl GitCliBackend {
    pub(super) fn discover_from(
        cwd: &Path,
        whitespace_mode: DiffWhitespaceMode,
        include_untracked: bool,
    ) -> Result<Self> {
        let root_path = path_from_line_output(
            run_git_command(cwd, &["rev-parse", "--show-toplevel"])?.as_bytes(),
        );
        let repo_mode = GitRepoMode::detect(&root_path)?;
        let head_commit = run_git_command(&root_path, &["rev-parse", "HEAD"])
            .map(|head| head.trim().to_string())
            .unwrap_or_else(|_| "HEAD".to_string());
        let branch_name =
            run_git_command(&root_path, &["symbolic-ref", "--quiet", "--short", "HEAD"])
                .ok()
                .map(|branch| branch.trim().to_string())
                .filter(|branch| !branch.is_empty());
        let (untracked_cache, fsmonitor) = detect_git_runtime_flags(&root_path);

        let info = VcsInfo {
            root_path: root_path.clone(),
            head_commit,
            branch_name,
            vcs_type: crate::vcs::traits::VcsType::Git,
        };

        Ok(Self {
            root_path,
            info,
            repo_mode,
            untracked_cache,
            fsmonitor,
            whitespace_mode,
            include_untracked,
        })
    }

    pub fn repo_mode(&self) -> GitRepoMode {
        self.repo_mode
    }

    /// The old side of a range diff. It is the expression's own base, else the oldest commit's parent.
    fn range_base_rev(&self, revision_range: &ResolvedRevisionRange<'_>) -> Result<String> {
        match &revision_range.diff_target {
            RevisionDiffTarget::Explicit {
                base: Some(base), ..
            } => Ok(base.clone()),
            RevisionDiffTarget::Explicit { base: None, .. } => empty_tree_oid(&self.root_path),
            RevisionDiffTarget::CommitList => {
                parent_rev_or_empty(&self.root_path, &revision_range.commit_ids[0])
            }
        }
    }

    fn get_cli_diff(
        &self,
        args: Vec<String>,
        include_untracked: bool,
        old_source: GitContentSource<'_>,
        new_source: GitContentSource<'_>,
        highlighter: &SyntaxHighlighter,
    ) -> Result<Vec<DiffFile>> {
        materialize_diff(&self.whitespace_mode, |comparison| {
            self.get_cli_diff_with_comparison(
                args.clone(),
                include_untracked,
                old_source,
                new_source,
                highlighter,
                comparison,
            )
        })
    }

    fn get_cli_diff_with_comparison(
        &self,
        mut args: Vec<String>,
        include_untracked: bool,
        old_source: GitContentSource<'_>,
        new_source: GitContentSource<'_>,
        highlighter: &SyntaxHighlighter,
        comparison: WhitespaceComparison,
    ) -> Result<Vec<DiffFile>> {
        // Paths and status come from Git's NUL-delimited raw records. Patch
        // headers remain display-only and may follow any user quoting/prefix
        // configuration without affecting file identity.
        args.insert(1, "--no-color".to_string());
        // Hunks must show the file itself: comments and gap expansion use its
        // line numbers.
        args.insert(1, "--no-textconv".to_string());
        args.insert(1, "-z".to_string());
        args.insert(1, "--raw".to_string());
        args.insert(1, "--patch".to_string());
        if comparison.ignores_all() {
            args.insert(1, "--ignore-all-space".to_string());
        }
        let mut files = match run_git_diff_command(
            &self.root_path,
            args,
            comparison.ignores_all(),
            highlighter,
        ) {
            Ok(files) => files,
            Err(TuicrError::NoChanges) => Vec::new(),
            Err(err) => return Err(err),
        };

        if include_untracked {
            append_untracked_cli_diffs(&self.root_path, &mut files)?;
        }
        normalize_git_cli_paths(&mut files);

        if files.is_empty() {
            return Err(TuicrError::NoChanges);
        }

        let old_cache =
            git_source_content_cache(&self.root_path, old_source, &files, LineSide::Old);
        let new_cache =
            git_source_content_cache(&self.root_path, new_source, &files, LineSide::New);
        enhance_with_full_file_highlight(
            &mut files,
            highlighter,
            |path| {
                read_path_from_git_source_cached(
                    &self.root_path,
                    old_source,
                    old_cache.as_ref(),
                    path,
                )
            },
            |path| {
                read_path_from_git_source_cached(
                    &self.root_path,
                    new_source,
                    new_cache.as_ref(),
                    path,
                )
            },
        );
        Ok(files)
    }

    fn read_file_content(
        &self,
        file_path: &Path,
        file_status: FileStatus,
        ref_commit: Option<&str>,
    ) -> Result<String> {
        let path_str = file_path.to_string_lossy();
        if let Some(commit) = ref_commit {
            read_git_object(&self.root_path, &format!("{commit}:{path_str}")).ok_or_else(|| {
                TuicrError::VcsCommand(format!("failed to read {path_str} at {commit}"))
            })
        } else if file_status == FileStatus::Deleted {
            read_git_object(&self.root_path, &format!("HEAD:{path_str}")).ok_or_else(|| {
                TuicrError::VcsCommand("failed to read deleted file from HEAD".into())
            })
        } else {
            // Never follow an untracked symlink out of the repository.
            crate::vcs::read_workdir_file(&self.root_path, file_path).ok_or_else(|| {
                TuicrError::VcsCommand(format!("failed to read {path_str} from the working tree"))
            })
        }
    }
}

impl VcsBackend for GitCliBackend {
    fn info(&self) -> &VcsInfo {
        &self.info
    }

    fn startup_warnings(&self) -> Vec<String> {
        if !self.repo_mode().is_sparse_checkout() {
            return Vec::new();
        }

        let mut warnings = vec!["Sparse checkout detected; using Git CLI backend.".to_string()];

        if !self.untracked_cache {
            let fsmonitor_state = if self.fsmonitor {
                "enabled"
            } else {
                "not enabled"
            };
            warnings.push(format!(
                "Sparse checkout without core.untrackedCache can make untracked scans slow; run `git update-index --test-untracked-cache` then `git config core.untrackedCache true` if it passes (fsmonitor: {fsmonitor_state})."
            ));
        }

        warnings
    }

    fn working_copy_model(&self) -> WorkingCopyModel {
        WorkingCopyModel::StagingIndex
    }

    fn supports_revision_drafts(&self) -> bool {
        true
    }

    fn list_tracked_paths(&self, cwd: &Path) -> Result<Vec<PathBuf>> {
        super::tracked::collect_tracked_paths(cwd)
    }

    fn short_head_id(&self) -> String {
        super::tracked::head_short_sha(&self.info.root_path)
    }

    fn resolve_revision_draft_paths(&self, paths: &[String]) -> Result<Vec<PathBuf>> {
        super::drafts::resolve_paths(&self.info.root_path, paths)
    }

    fn load_revision_draft_diff(
        &self,
        paths: &[PathBuf],
        highlighter: &SyntaxHighlighter,
    ) -> Result<Vec<DiffFile>> {
        super::drafts::load_diff(&self.info.root_path, paths, highlighter)
    }

    fn supports_sparse_checkout(&self) -> bool {
        true
    }

    fn get_working_tree_diff(&self, highlighter: &SyntaxHighlighter) -> Result<Vec<DiffFile>> {
        // An unborn HEAD is not a revision: diff against the empty tree.
        let (base, old_source) =
            if run_git_command(&self.root_path, &["rev-parse", "--verify", "HEAD"]).is_ok() {
                ("HEAD".to_string(), GitContentSource::Revision("HEAD"))
            } else {
                (empty_tree_oid(&self.root_path)?, GitContentSource::None)
            };
        self.get_cli_diff(
            vec![
                "diff".into(),
                "--no-ext-diff".into(),
                "--binary".into(),
                base,
                "--".into(),
            ],
            self.include_untracked,
            old_source,
            GitContentSource::Workdir,
            highlighter,
        )
    }

    fn get_staged_diff(&self, highlighter: &SyntaxHighlighter) -> Result<Vec<DiffFile>> {
        let old_source =
            if run_git_command(&self.root_path, &["rev-parse", "--verify", "HEAD"]).is_ok() {
                GitContentSource::Revision("HEAD")
            } else {
                GitContentSource::None
            };
        self.get_cli_diff(
            strings(["diff", "--no-ext-diff", "--binary", "--cached", "--"]),
            false,
            old_source,
            GitContentSource::Index,
            highlighter,
        )
    }

    fn get_unstaged_diff(&self, highlighter: &SyntaxHighlighter) -> Result<Vec<DiffFile>> {
        self.get_cli_diff(
            strings(["diff", "--no-ext-diff", "--binary", "--"]),
            self.include_untracked,
            GitContentSource::Index,
            GitContentSource::Workdir,
            highlighter,
        )
    }

    fn get_change_status(&self) -> Result<VcsChangeStatus> {
        if self.repo_mode == GitRepoMode::Standard {
            return get_cli_change_status(&self.root_path, self.include_untracked);
        }

        // Keep sparse probes pathspec-scoped. Plain `git status` reports
        // out-of-cone untracked files and would show an empty Unstaged row.
        let staged = has_diff_changes(&self.root_path, &["diff", "--quiet", "--cached", "--"])?;
        let tracked_unstaged = has_diff_changes(&self.root_path, &["diff", "--quiet", "--"])?;
        let untracked_pathspecs = if tracked_unstaged || !self.include_untracked {
            Vec::new()
        } else {
            sparse_checkout_untracked_pathspecs(&self.root_path)?
        };
        let unstaged = tracked_unstaged
            || (self.include_untracked
                && has_untracked_changes(&self.root_path, &untracked_pathspecs)?);

        Ok(VcsChangeStatus { staged, unstaged })
    }

    fn list_changed_paths(&self, kind: ChangeKind) -> Result<Vec<PathBuf>> {
        match kind {
            ChangeKind::Staged => list_diff_paths(
                &self.root_path,
                &["diff", "--cached", "--name-only", "-z", "--"],
            ),
            ChangeKind::Unstaged => {
                let mut paths =
                    list_diff_paths(&self.root_path, &["diff", "--name-only", "-z", "--"])?;
                if self.include_untracked {
                    let untracked_pathspecs = sparse_checkout_untracked_pathspecs(&self.root_path)?;
                    paths.extend(list_untracked_paths(&self.root_path, &untracked_pathspecs)?);
                }
                Ok(paths)
            }
        }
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

    fn get_recent_commits(&self, offset: usize, limit: usize) -> Result<Vec<CommitInfo>> {
        // Unborn HEAD (fresh `git init` / `git clone` of an empty remote):
        // `git log` returns 128 with "does not have any commits yet". Detect
        // that up-front and return an empty list so startup can fall through
        // to the staged/unstaged paths.
        if run_git_command(&self.root_path, &["rev-parse", "--verify", "HEAD"]).is_err() {
            return Ok(Vec::new());
        }
        let branch_tip_names = get_branch_tip_names(&self.root_path);
        let output = run_git_command_args(
            &self.root_path,
            [
                OsStr::new("log"),
                OsStr::new(&format!("--skip={offset}")),
                OsStr::new(&format!("--max-count={limit}")),
                OsStr::new(COMMIT_FORMAT),
            ],
        )?;

        Ok(parse_commit_records(&output, &branch_tip_names))
    }

    fn resolve_revision_range(&self, revisions: &str) -> Result<ResolvedRevisionRange<'static>> {
        resolve_revision_range_cli(&self.root_path, revisions)
    }

    fn get_commit_range_diff(
        &self,
        revision_range: &ResolvedRevisionRange<'_>,
        highlighter: &SyntaxHighlighter,
    ) -> Result<Vec<DiffFile>> {
        if revision_range.commit_ids.is_empty() {
            return Err(TuicrError::NoChanges);
        }

        let base_rev = self.range_base_rev(revision_range)?;
        let newest_rev = match &revision_range.diff_target {
            RevisionDiffTarget::CommitList => revision_range.commit_ids.last().unwrap().clone(),
            RevisionDiffTarget::Explicit { head, .. } => head.clone(),
        };
        self.get_cli_diff(
            vec![
                "diff".into(),
                "--no-ext-diff".into(),
                "--binary".into(),
                base_rev.clone(),
                newest_rev.clone(),
                "--".into(),
            ],
            false,
            GitContentSource::Revision(&base_rev),
            GitContentSource::Revision(&newest_rev),
            highlighter,
        )
    }

    fn get_commits_info(&self, ids: &[String]) -> Result<Vec<CommitInfo>> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }

        let branch_tip_names = get_branch_tip_names(&self.root_path);
        let mut args = vec![
            "show".to_string(),
            "-s".to_string(),
            COMMIT_FORMAT.to_string(),
        ];
        args.extend(ids.iter().cloned());
        let output = run_git_command_strings(&self.root_path, args)?;

        Ok(parse_commit_records(&output, &branch_tip_names))
    }

    fn get_working_tree_with_commits_diff(
        &self,
        commit_ids: &[String],
        highlighter: &SyntaxHighlighter,
    ) -> Result<Vec<DiffFile>> {
        self.get_working_tree_with_range_diff(
            &ResolvedRevisionRange::from_commit_ids(commit_ids, RevisionDiffTarget::CommitList),
            highlighter,
        )
    }

    fn get_working_tree_with_range_diff(
        &self,
        revision_range: &ResolvedRevisionRange<'_>,
        highlighter: &SyntaxHighlighter,
    ) -> Result<Vec<DiffFile>> {
        if revision_range.commit_ids.is_empty() {
            return self.get_working_tree_diff(highlighter);
        }

        let base_rev = self.range_base_rev(revision_range)?;
        self.get_cli_diff(
            vec![
                "diff".into(),
                "--no-ext-diff".into(),
                "--binary".into(),
                base_rev.clone(),
                "--".into(),
            ],
            self.include_untracked,
            GitContentSource::Revision(&base_rev),
            GitContentSource::Workdir,
            highlighter,
        )
    }

    fn stage_file(&self, path: &Path) -> Result<()> {
        // A name such as `[id].tsx` must not match other files.
        let output = use_literal_pathspecs(&mut Command::new("git"))
            .current_dir(&self.root_path)
            .args(["add", "--"])
            .arg(path)
            .output()
            .map_err(|e| TuicrError::VcsCommand(format!("Failed to run git: {e}")))?;

        if !output.status.success() {
            return Err(TuicrError::VcsCommand(
                String::from_utf8_lossy(&output.stderr).trim().to_string(),
            ));
        }

        Ok(())
    }
}

fn strings<const N: usize>(args: [&str; N]) -> Vec<String> {
    args.into_iter().map(str::to_string).collect()
}

fn detect_git_runtime_flags(workdir: &Path) -> (bool, bool) {
    let output = run_git_command(
        workdir,
        &[
            "config",
            "--get-regexp",
            r"^(core\.untrackedcache|core\.fsmonitor|feature\.manyfiles)$",
        ],
    )
    .unwrap_or_default();

    parse_git_runtime_flags(&output)
}

fn parse_git_runtime_flags(output: &str) -> (bool, bool) {
    let mut untracked_cache = None;
    let mut fsmonitor = false;
    let mut many_files = false;

    for line in output.lines() {
        let (key, value) = git_config_entry(line);
        match key {
            "core.untrackedcache" => untracked_cache = Some(git_bool_config_enabled(value)),
            "core.fsmonitor" => fsmonitor = git_fsmonitor_config_enabled(value),
            "feature.manyfiles" => many_files = git_bool_config_enabled(value),
            _ => {}
        }
    }

    // `feature.manyFiles` makes core.untrackedCache default to true, but
    // `git config --get core.untrackedCache` does not print that implied value.
    (untracked_cache.unwrap_or(many_files), fsmonitor)
}

fn get_cli_change_status(workdir: &Path, include_untracked: bool) -> Result<VcsChangeStatus> {
    let output = Command::new("git")
        .current_dir(workdir)
        .args(["status", "--porcelain=v1", "-z"])
        .arg(if include_untracked {
            "--untracked-files=normal"
        } else {
            "--untracked-files=no"
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| TuicrError::VcsCommand(format!("Failed to run git: {e}")))?;

    if !output.status.success() {
        return Err(TuicrError::VcsCommand(
            String::from_utf8_lossy(&output.stderr).trim().to_string(),
        ));
    }

    Ok(parse_porcelain_status(&output.stdout))
}

/// Parse NUL-delimited porcelain v1 records into staged and unstaged flags.
/// The first two bytes are the index and worktree states. Rename and copy
/// records include a second pathname record, which the parser skips.
fn parse_porcelain_status(output: &[u8]) -> VcsChangeStatus {
    let mut status = VcsChangeStatus::default();
    let mut entries = output.split(|byte| *byte == 0);
    while let Some(entry) = entries.next() {
        if entry.len() < 2 {
            continue;
        }
        status.staged |= !matches!(entry[0], b' ' | b'?');
        status.unstaged |= entry[1] != b' ';
        if matches!(entry[0], b'R' | b'C') || matches!(entry[1], b'R' | b'C') {
            entries.next();
        }
    }
    status
}

fn has_diff_changes(workdir: &Path, args: &[&str]) -> Result<bool> {
    let output = Command::new("git")
        .current_dir(workdir)
        .args(args)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| TuicrError::VcsCommand(format!("Failed to run git: {e}")))?;

    match output.status.code() {
        Some(0) => Ok(false),
        Some(1) => Ok(true),
        _ => Err(TuicrError::VcsCommand(
            String::from_utf8_lossy(&output.stderr).trim().to_string(),
        )),
    }
}

/// Parse a `\0`-separated NUL-byte stream of paths (the output of e.g.
/// `git diff -z --name-only`) into a Vec<PathBuf>. Empty paths skipped.
fn split_nul_paths(bytes: &[u8]) -> Vec<PathBuf> {
    bytes
        .split(|b| *b == 0)
        .filter(|chunk| !chunk.is_empty())
        .map(path_buf_from_bytes)
        .collect()
}

fn list_diff_paths(workdir: &Path, args: &[&str]) -> Result<Vec<PathBuf>> {
    let output = Command::new("git")
        .current_dir(workdir)
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| TuicrError::VcsCommand(format!("Failed to run git: {e}")))?;

    if !output.status.success() {
        return Err(TuicrError::VcsCommand(
            String::from_utf8_lossy(&output.stderr).trim().to_string(),
        ));
    }

    Ok(split_nul_paths(&output.stdout))
}

fn list_untracked_paths(workdir: &Path, pathspecs: &[String]) -> Result<Vec<PathBuf>> {
    let mut args: Vec<&str> = vec!["ls-files", "--others", "--exclude-standard", "-z"];
    if !pathspecs.is_empty() {
        args.push("--");
        args.extend(pathspecs.iter().map(String::as_str));
    }

    let output = Command::new("git")
        .current_dir(workdir)
        .args(&args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| TuicrError::VcsCommand(format!("Failed to run git: {e}")))?;

    if !output.status.success() {
        return Err(TuicrError::VcsCommand(
            String::from_utf8_lossy(&output.stderr).trim().to_string(),
        ));
    }

    Ok(split_nul_paths(&output.stdout))
}

fn has_untracked_changes(workdir: &Path, pathspecs: &[String]) -> Result<bool> {
    let mut args = vec![
        "ls-files",
        "--others",
        "--exclude-standard",
        "-z",
        "--directory",
        "--no-empty-directory",
    ];
    if !pathspecs.is_empty() {
        args.push("--");
        args.extend(pathspecs.iter().map(String::as_str));
    }

    let mut child = Command::new("git")
        .current_dir(workdir)
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| TuicrError::VcsCommand(format!("Failed to run git: {e}")))?;

    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| TuicrError::VcsCommand("git ls-files stdout unavailable".into()))?;
    let mut reader = BufReader::new(stdout);
    let mut record = Vec::new();
    if reader.read_until(0, &mut record)? > 0 {
        let _ = child.kill();
        let _ = child.wait();
        return Ok(true);
    }

    let output = child
        .wait_with_output()
        .map_err(|e| TuicrError::VcsCommand(format!("git ls-files failed: {e}")))?;

    if !output.status.success() {
        return Err(TuicrError::VcsCommand(
            String::from_utf8_lossy(&output.stderr).trim().to_string(),
        ));
    }

    Ok(false)
}

fn run_git_diff_command(
    workdir: &Path,
    args: Vec<String>,
    suppress_header_only_content_changes: bool,
    _highlighter: &SyntaxHighlighter,
) -> Result<Vec<DiffFile>> {
    let output = run_git_diff_bytes(workdir, &args, &[])?;
    let patches = match parse_raw_patch_output(&output) {
        Ok(patches) => patches,
        Err(_) if suppress_header_only_content_changes => {
            parse_whitespace_filtered_patches(workdir, &args, &output)?
        }
        Err(error) => return Err(error),
    };
    diff_parser::parse_file_patches(patches)
}

fn run_git_diff_bytes(workdir: &Path, args: &[String], pathspecs: &[&Path]) -> Result<Vec<u8>> {
    let mut command = Command::new("git");
    command.current_dir(workdir).args(NO_USER_DIFF_CONFIG);
    if !pathspecs.is_empty() {
        use_literal_pathspecs(&mut command);
    }
    let mut child = command
        .args(args)
        .args(pathspecs)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| TuicrError::VcsCommand(format!("Failed to run git: {e}")))?;

    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| TuicrError::VcsCommand("git diff stdout unavailable".into()))?;
    let mut stderr = child
        .stderr
        .take()
        .ok_or_else(|| TuicrError::VcsCommand("git diff stderr unavailable".into()))?;
    let stderr_reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = stderr.read_to_end(&mut bytes);
        bytes
    });

    let mut output = Vec::new();
    stdout.read_to_end(&mut output)?;

    let status = child.wait()?;
    let stderr = stderr_reader
        .join()
        .map_err(|_| TuicrError::VcsCommand("git diff stderr reader panicked".into()))?;

    if !status.success() {
        return Err(TuicrError::VcsCommand(format!(
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&stderr)
        )));
    }

    Ok(output)
}

fn parse_whitespace_filtered_patches(
    workdir: &Path,
    args: &[String],
    combined_output: &[u8],
) -> Result<Vec<crate::model::FilePatch>> {
    // Raw records are not filtered by `--ignore-all-space`, while patch
    // bodies are. If that makes the two ordered streams differ, ask Git for
    // each authoritative path independently. A zero-block result is a
    // whitespace-only content change; one block can be paired without ever
    // decoding a display header.
    let records = parse_raw_metadata_from_patch_output(combined_output)?;
    let mut patches = Vec::new();

    for record in records {
        if !record.has_patch {
            patches.push(unmerged_file_patch(record.metadata));
            continue;
        }
        let file = record.metadata;
        let mut paths = Vec::new();
        if let Some(path) = file.old_path.as_deref() {
            paths.push(path);
        }
        if let Some(path) = file.new_path.as_deref()
            && !paths.contains(&path)
        {
            paths.push(path);
        }

        let output = run_git_diff_bytes(workdir, args, &paths)?;
        let sub_records: Vec<FileMetadata> = parse_raw_metadata_from_patch_output(&output)?
            .into_iter()
            .filter(|record| record.has_patch)
            .map(|record| record.metadata)
            .collect();
        let blocks = split_patch_blocks(patch_text_from_raw_patch_output(&output)?);

        if blocks.is_empty() {
            continue;
        }
        if sub_records.len() == blocks.len() {
            if let Some((_, block)) = sub_records
                .iter()
                .zip(blocks.iter())
                .find(|(sub_record, _)| *sub_record == &file)
            {
                patches.extend(pair_metadata_with_patch(vec![file], block)?);
            }
            continue;
        }
        if let [block] = blocks.as_slice() {
            // Two paths were queried for a rename/copy and one of the two
            // records was suppressed as whitespace-only. Query `old_path`
            // alone to determine whether this single block belongs to it or
            // to `file`.
            if paths.len() == 2
                && let Some(old_path) = file.old_path.as_deref()
            {
                let old_output = run_git_diff_bytes(workdir, args, &[old_path])?;
                let old_blocks = split_patch_blocks(patch_text_from_raw_patch_output(&old_output)?);
                if old_blocks.is_empty() {
                    patches.extend(pair_metadata_with_patch(vec![file], block)?);
                }
                continue;
            }
            patches.extend(pair_metadata_with_patch(vec![file], block)?);
            continue;
        }
        return Err(TuicrError::VcsCommand(format!(
            "structured diff path query emitted {} patch blocks for one file",
            blocks.len()
        )));
    }

    Ok(patches)
}

fn append_untracked_cli_diffs(workdir: &Path, files: &mut Vec<DiffFile>) -> Result<usize> {
    let pathspecs = sparse_checkout_untracked_pathspecs(workdir)?;
    let previous_len = files.len();
    for_each_untracked_path(workdir, &pathspecs, |path| {
        let full_path = workdir.join(&path);
        let Some(file) = build_untracked_diff_file(&path, &full_path) else {
            return Ok(());
        };
        files.push(file);
        Ok(())
    })?;
    Ok(files.len().saturating_sub(previous_len))
}

pub(super) fn is_git_config_true(workdir: &Path, key: &str) -> bool {
    run_git_command(workdir, &["config", "--bool", "--get", key])
        .is_ok_and(|value| value.trim() == "true")
}

fn sparse_checkout_untracked_pathspecs(workdir: &Path) -> Result<Vec<String>> {
    // Simple cone sparse patterns can narrow `git ls-files --others` to the
    // checked-out cones. Complex patterns fall back to Git's full scan so we do
    // not accidentally hide valid untracked files.
    if !is_git_config_true(workdir, "core.sparseCheckout") {
        return Ok(Vec::new());
    }

    let output = Command::new("git")
        .current_dir(workdir)
        .args(["sparse-checkout", "list"])
        .output()
        .map_err(|e| TuicrError::VcsCommand(format!("Failed to run git: {e}")))?;

    if !output.status.success() {
        return Ok(Vec::new());
    }

    let cone_mode = is_git_config_true(workdir, "core.sparseCheckoutCone");
    let mut pathspecs = Vec::new();
    let mut push_unique = |spec: String| {
        if !pathspecs.contains(&spec) {
            pathspecs.push(spec);
        }
    };

    if cone_mode {
        // In cone mode, direct children of the repository root are always part
        // of the cone even though `git sparse-checkout list` omits the root.
        push_unique(":(glob)*".to_string());
    }

    for line in String::from_utf8_lossy(&output.stdout).lines() {
        let pattern = line.trim();
        if pattern.is_empty() {
            continue;
        }

        if !is_simple_sparse_path(pattern) {
            return Ok(Vec::new());
        }

        let pathspec = pattern.trim_start_matches('/').trim_end_matches('/');
        if !pathspec.is_empty() {
            if cone_mode {
                // Cone mode also includes direct children of every ancestor
                // directory leading to a nested cone (e.g. `a/*` for `a/b`).
                let mut ancestor = Path::new(pathspec);
                while let Some(parent) = ancestor.parent() {
                    if parent.as_os_str().is_empty() {
                        break;
                    }
                    push_unique(format!(":(glob){}/*", parent.to_string_lossy()));
                    ancestor = parent;
                }
            }
            push_unique(pathspec.to_string());
        }
    }

    Ok(pathspecs)
}

fn is_simple_sparse_path(pattern: &str) -> bool {
    !pattern.starts_with('!')
        && !pattern.contains('*')
        && !pattern.contains('?')
        && !pattern.contains('[')
        && !pattern.contains('\\')
}

pub(super) fn build_untracked_diff_file(path: &Path, full_path: &Path) -> Option<DiffFile> {
    // Never follow the link: its target may be outside the repository or a
    // device that never ends. Like Git, show the link text itself.
    let metadata = full_path.symlink_metadata().ok()?;
    let bytes = if metadata.file_type().is_symlink() {
        fs::read_link(full_path)
            .ok()?
            .to_string_lossy()
            .into_owned()
            .into_bytes()
    } else if !metadata.file_type().is_file() {
        return None;
    } else if metadata.len() > MAX_UNTRACKED_FILE_SIZE {
        let identity = crate::vcs::large_file_identity(&metadata);
        return Some(diff_file_without_hunks(path, false, true, &identity));
    } else {
        fs::read(full_path).ok()?
    };
    if bytes.contains(&0) {
        return Some(diff_file_without_hunks(path, true, false, &bytes));
    }

    let content = String::from_utf8_lossy(&bytes);
    let lines: Vec<String> = content
        .lines()
        .map(|line| line.trim_end_matches('\r').to_string())
        .collect();

    if lines.is_empty() {
        return Some(diff_file_without_hunks(path, false, false, &bytes));
    }

    let diff_lines: Vec<DiffLine> = lines
        .into_iter()
        .enumerate()
        .map(|(idx, content)| DiffLine {
            origin: LineOrigin::Addition,
            raw_content: content.contains('\t').then(|| content.clone()),
            content: tabify(&content),
            old_lineno: None,
            new_lineno: Some((idx + 1) as u32),
            highlighted_spans: None,
            stage: None,
        })
        .collect();

    let new_count = diff_lines.len() as u32;
    let hunks = vec![DiffHunk {
        header: format!("@@ -0,0 +1,{new_count} @@"),
        lines: diff_lines,
        old_start: 0,
        old_count: 0,
        new_start: 1,
        new_count,
    }];
    let content_hash = DiffFile::compute_content_hash(&hunks);

    Some(DiffFile {
        is_unavailable: false,
        old_path: None,
        new_path: Some(path.to_path_buf()),
        status: FileStatus::Added,
        hunks,
        is_binary: false,
        is_too_large: false,
        is_commit_message: false,
        content_hash,
    })
}

fn diff_file_without_hunks(
    path: &Path,
    is_binary: bool,
    is_too_large: bool,
    identity: &[u8],
) -> DiffFile {
    let path_bytes = path.to_string_lossy().into_owned().into_bytes();
    DiffFile {
        is_unavailable: false,
        old_path: None,
        new_path: Some(path.to_path_buf()),
        status: FileStatus::Added,
        hunks: Vec::new(),
        is_binary,
        is_too_large,
        is_commit_message: false,
        content_hash: DiffFile::compute_identity_hash(&[], &[identity, &path_bytes]),
    }
}

fn normalize_git_cli_paths(files: &mut [DiffFile]) {
    for file in files {
        match file.status {
            FileStatus::Added if file.old_path.is_none() => {
                file.old_path = file.new_path.clone();
            }
            FileStatus::Deleted if file.new_path.is_none() => {
                file.new_path = file.old_path.clone();
            }
            _ => {}
        }
    }
}

fn for_each_untracked_path<F>(workdir: &Path, pathspecs: &[String], visit: F) -> Result<()>
where
    F: FnMut(PathBuf) -> Result<()>,
{
    let mut args = vec!["ls-files", "--others", "--exclude-standard", "-z"];
    if !pathspecs.is_empty() {
        args.push("--");
        args.extend(pathspecs.iter().map(String::as_str));
    }

    let mut child = Command::new("git")
        .current_dir(workdir)
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| TuicrError::VcsCommand(format!("Failed to run git: {e}")))?;

    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| TuicrError::VcsCommand("git ls-files stdout unavailable".into()))?;
    for_each_nul_path(stdout, visit)?;

    let output = child
        .wait_with_output()
        .map_err(|e| TuicrError::VcsCommand(format!("git ls-files failed: {e}")))?;
    if !output.status.success() {
        return Err(TuicrError::VcsCommand(
            String::from_utf8_lossy(&output.stderr).trim().to_string(),
        ));
    }

    Ok(())
}

fn for_each_nul_path<R, F>(mut reader: R, mut visit: F) -> Result<()>
where
    R: Read,
    F: FnMut(PathBuf) -> Result<()>,
{
    let mut buffer = [0; 8192];
    let mut path = Vec::new();

    loop {
        let read = reader.read(&mut buffer)?;
        if read == 0 {
            break;
        }

        for &byte in &buffer[..read] {
            if byte == 0 {
                if !path.is_empty() {
                    visit(path_buf_from_bytes(&path))?;
                    path.clear();
                }
            } else {
                path.push(byte);
            }
        }
    }

    if !path.is_empty() {
        visit(path_buf_from_bytes(&path))?;
    }

    Ok(())
}

fn read_path_from_git_source(
    workdir: &Path,
    source: GitContentSource<'_>,
    path: &Path,
) -> Option<String> {
    match source {
        GitContentSource::None => None,
        GitContentSource::Workdir => crate::vcs::read_workdir_file(workdir, path),
        GitContentSource::Index => {
            read_git_object(workdir, &format!(":0:{}", path.to_string_lossy()))
        }
        GitContentSource::Revision(rev) => {
            read_git_object(workdir, &format!("{rev}:{}", path.to_string_lossy()))
        }
    }
}

fn read_path_from_git_source_cached(
    workdir: &Path,
    source: GitContentSource<'_>,
    cache: Option<&HashMap<PathBuf, String>>,
    path: &Path,
) -> Option<String> {
    cache
        .and_then(|contents| contents.get(path).cloned())
        .or_else(|| read_path_from_git_source(workdir, source, path))
}

fn git_source_content_cache(
    workdir: &Path,
    source: GitContentSource<'_>,
    files: &[DiffFile],
    side: LineSide,
) -> Option<HashMap<PathBuf, String>> {
    let paths = container_file_paths(files, side);
    match source {
        GitContentSource::Revision(rev) => {
            let requests = paths
                .into_iter()
                .map(|path| {
                    let spec = format!("{rev}:{}", path.to_string_lossy());
                    (path, spec)
                })
                .collect();
            read_git_objects(workdir, requests).ok()
        }
        GitContentSource::Index => {
            let requests = paths
                .into_iter()
                .map(|path| {
                    let spec = format!(":0:{}", path.to_string_lossy());
                    (path, spec)
                })
                .collect();
            read_git_objects(workdir, requests).ok()
        }
        GitContentSource::None | GitContentSource::Workdir => None,
    }
}

/// Read many `<rev>:<path>` object specs with one `git cat-file --batch`
/// process, keyed by the caller's key. Missing objects, non-blobs and specs
/// the line-based protocol cannot carry are left out of the map.
pub(crate) fn read_git_objects<K: Eq + std::hash::Hash>(
    workdir: &Path,
    requests: Vec<(K, String)>,
) -> Result<HashMap<K, String>> {
    read_git_objects_with_lazy_fetch(workdir, requests, true)
}

/// Like [`read_git_objects`], but a missing object is reported as missing
/// instead of triggering a promisor fetch. Forge reads use this so a PR whose
/// commits are absent from a `blob:none` clone falls back to the API instead
/// of fetching the missing history with `noop` negotiation.
pub(crate) fn read_git_objects_without_lazy_fetch<K: Eq + std::hash::Hash>(
    workdir: &Path,
    requests: Vec<(K, String)>,
) -> Result<HashMap<K, String>> {
    read_git_objects_with_lazy_fetch(workdir, requests, false)
}

fn read_git_objects_with_lazy_fetch<K: Eq + std::hash::Hash>(
    workdir: &Path,
    mut requests: Vec<(K, String)>,
    allow_lazy_fetch: bool,
) -> Result<HashMap<K, String>> {
    // Git reads one spec per line. A path holding a newline would be answered
    // twice, and every later key would get the content of the one before it.
    requests.retain(|(_, spec)| !spec.contains('\n'));
    if requests.is_empty() {
        return Ok(HashMap::new());
    }

    let mut command = Command::new("git");
    command
        .current_dir(workdir)
        .args(["cat-file", "--batch"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    if !allow_lazy_fetch {
        command.env("GIT_NO_LAZY_FETCH", "1");
    }
    let mut child = command
        .spawn()
        .map_err(|e| TuicrError::VcsCommand(format!("Failed to run git: {e}")))?;

    // Feed stdin from its own thread: git answers each spec as it reads it, so
    // once its output fills the pipe it stops reading, and writing every spec
    // before reading any output would deadlock on a large batch.
    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| TuicrError::VcsCommand("git cat-file stdin unavailable".into()))?;
    let specs: String = requests
        .iter()
        .map(|(_, spec)| format!("{spec}\n"))
        .collect();
    let writer = std::thread::spawn(move || stdin.write_all(specs.as_bytes()));

    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| TuicrError::VcsCommand("git cat-file stdout unavailable".into()))?;
    let mut reader = BufReader::new(stdout);
    let mut contents = HashMap::new();

    for (key, _) in requests {
        let mut header = String::new();
        if reader.read_line(&mut header)? == 0 {
            break;
        }

        let header = header.trim_end();
        if header.ends_with(" missing") {
            continue;
        }

        let mut parts = header.split_whitespace();
        let _oid = parts.next();
        let kind = parts.next();
        let size = parts
            .next()
            .and_then(|value| value.parse::<usize>().ok())
            .ok_or_else(|| TuicrError::VcsCommand("invalid git cat-file header".into()))?;

        let mut bytes = vec![0; size];
        reader.read_exact(&mut bytes)?;
        let mut trailing_newline = [0; 1];
        reader.read_exact(&mut trailing_newline)?;

        if kind == Some("blob") {
            contents.insert(key, String::from_utf8_lossy(&bytes).into_owned());
        }
    }

    writer
        .join()
        .map_err(|_| TuicrError::VcsCommand("git cat-file stdin writer panicked".into()))??;
    let status = child.wait()?;
    if !status.success() {
        return Err(TuicrError::VcsCommand(format!(
            "git cat-file failed with status {status}"
        )));
    }

    Ok(contents)
}

fn read_git_object(workdir: &Path, spec: &str) -> Option<String> {
    run_git_command(workdir, &["show", spec]).ok()
}

fn get_branch_tip_names(workdir: &Path) -> HashMap<String, Vec<String>> {
    let output = run_git_command(
        workdir,
        &[
            "for-each-ref",
            "--format=%(objectname)%00%(refname:short)",
            "refs/heads",
        ],
    )
    .unwrap_or_default();
    let mut names_by_tip: HashMap<String, Vec<String>> = HashMap::new();

    for line in output.lines() {
        if let Some((oid, name)) = line.split_once('\0') {
            names_by_tip
                .entry(oid.to_string())
                .or_default()
                .push(name.to_string());
        }
    }

    for names in names_by_tip.values_mut() {
        names.sort_unstable();
    }

    names_by_tip
}

fn parse_commit_records(
    output: &str,
    branch_tip_names: &HashMap<String, Vec<String>>,
) -> Vec<CommitInfo> {
    output
        .split('\x1e')
        .filter_map(|record| parse_commit_record(record, branch_tip_names))
        .collect()
}

fn parse_commit_record(
    record: &str,
    branch_tip_names: &HashMap<String, Vec<String>>,
) -> Option<CommitInfo> {
    let record = record.trim_start_matches('\n').trim_end_matches('\n');
    if record.is_empty() {
        return None;
    }

    let mut fields = record.splitn(5, '\0');
    let id = fields.next()?.to_string();
    let short_id = fields.next()?.to_string();
    let author = fields.next().unwrap_or("Unknown").to_string();
    let timestamp = fields
        .next()
        .and_then(|value| value.parse::<i64>().ok())
        .unwrap_or_default();
    let full_message = fields.next().unwrap_or("(no message)");
    let (summary, body) = summary_and_body(full_message);
    let branch_name = branch_tip_names
        .get(&id)
        .and_then(|names| names.first().cloned());
    let time = Utc
        .timestamp_opt(timestamp, 0)
        .single()
        .unwrap_or_else(Utc::now);

    Some(CommitInfo {
        id,
        short_id,
        branch_name,
        summary,
        body,
        author,
        time,
    })
}

fn empty_tree_oid(workdir: &Path) -> Result<String> {
    // Command::output closes stdin. Hash empty tree bytes in the repository's
    // object format without writing an object into the reviewed repository.
    run_git_command(workdir, &["hash-object", "-t", "tree", "--stdin"])
        .map(|oid| oid.trim().to_string())
}

fn parent_rev_or_empty(workdir: &Path, commit_id: &str) -> Result<String> {
    let parent_spec = format!("{commit_id}^");
    run_git_command(workdir, &["rev-parse", &parent_spec])
        .map(|rev| rev.trim().to_string())
        .or_else(|_| empty_tree_oid(workdir))
}

fn resolve_revision_range_cli(
    workdir: &Path,
    revisions: &str,
) -> Result<ResolvedRevisionRange<'static>> {
    match RevisionExpression::parse(revisions)? {
        RevisionExpression::Single(revision) => {
            // `HEAD`
            let head = resolve_commit_id_cli(workdir, revision)?;
            let base = parent_rev(workdir, &head)?;
            Ok(ResolvedRevisionRange::from_owned_commit_ids(
                vec![head.clone()],
                RevisionDiffTarget::Explicit { base, head },
            ))
        }
        RevisionExpression::Range { base, head } => {
            // `A..B`, `A..`, or `..B`
            let base = resolve_commit_id_cli(workdir, base)?;
            let head = resolve_commit_id_cli(workdir, head)?;
            let commit_ids = rev_list_range(workdir, &base, &head)?;
            Ok(ResolvedRevisionRange::from_owned_commit_ids(
                commit_ids,
                RevisionDiffTarget::Explicit {
                    base: Some(base),
                    head,
                },
            ))
        }
        RevisionExpression::MergeBaseRange { left, right } => {
            // `A...B`
            let left = resolve_commit_id_cli(workdir, left)?;
            let right = resolve_commit_id_cli(workdir, right)?;
            let base = run_git_command(workdir, &["merge-base", &left, &right])?
                .trim()
                .to_string();
            let commit_ids = rev_list_range(workdir, &base, &right)?;
            Ok(ResolvedRevisionRange::from_owned_commit_ids(
                commit_ids,
                RevisionDiffTarget::Explicit {
                    base: Some(base),
                    head: right,
                },
            ))
        }
    }
}

fn resolve_commit_id_cli(workdir: &Path, revision: &str) -> Result<String> {
    let revision = format!("{revision}^{{commit}}");
    Ok(
        run_git_command(workdir, &["rev-parse", "--verify", &revision])?
            .trim()
            .to_string(),
    )
}

// Single-revision reviews diff the commit against its first parent.
// Root commits have no parent,
// so callers represent the old side as the empty tree with None.
fn parent_rev(workdir: &Path, commit_id: &str) -> Result<Option<String>> {
    let parent_spec = format!("{commit_id}^");
    match run_git_command(workdir, &["rev-parse", &parent_spec]) {
        Ok(rev) => Ok(Some(rev.trim().to_string())),
        Err(_) => Ok(None),
    }
}

fn rev_list_range(workdir: &Path, base: &str, head: &str) -> Result<Vec<String>> {
    let revset = format!("{base}..{head}");
    let output = run_git_command(workdir, &["rev-list", "--topo-order", "--reverse", &revset])?;
    let commit_ids: Vec<String> = output
        .lines()
        .filter(|line| !line.is_empty())
        .map(str::to_string)
        .collect();

    Ok(commit_ids)
}

fn run_git_command_strings(workdir: &Path, args: Vec<String>) -> Result<String> {
    run_git_command_args(workdir, args.iter().map(String::as_str))
}

fn run_git_command_args<I, S>(workdir: &Path, args: I) -> Result<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    crate::process::run_command_output("git", Some(workdir), args).map_err(git_command_error)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vcs::git::{diff, repository};

    fn git(workdir: &Path, args: &[&str]) {
        // `-c commit.gpgsign=false` overrides any global signing config so
        // contributors with commit signing enabled aren't prompted to sign
        // throwaway commits in these temp repos.
        let output = Command::new("git")
            .current_dir(workdir)
            .args([
                "-c",
                "commit.gpgsign=false",
                "-c",
                "init.defaultRefFormat=files",
            ])
            .args(args)
            .output()
            .expect("failed to run git");
        assert!(
            output.status.success(),
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[test]
    fn should_read_more_objects_than_a_pipe_buffer_holds() {
        // given — enough specs that neither stdin nor stdout fits in a pipe
        // buffer, so writing them all before reading would deadlock
        let temp_dir = tempfile::tempdir().expect("failed to create temp dir");
        let root = temp_dir.path();
        git(root, &["init", "--quiet"]);
        let name = format!("{}.rs", "a".repeat(100));
        fs::write(root.join(&name), "line\n".repeat(500)).expect("write file");
        git(root, &["add", name.as_str()]);
        git(
            root,
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "commit",
                "--quiet",
                "-m",
                "a",
            ],
        );
        let requests: Vec<(usize, String)> =
            (0..3000).map(|i| (i, format!("HEAD:{name}"))).collect();
        // when
        let objects = read_git_objects(root, requests).expect("read objects");
        // then
        assert_eq!(objects.len(), 3000);
    }

    #[test]
    fn should_keep_batch_keys_aligned_past_a_path_with_a_newline() {
        let temp_dir = tempfile::tempdir().expect("failed to create temp dir");
        let root = temp_dir.path();
        git(root, &["init", "--quiet"]);
        fs::write(root.join("a.txt"), "a\n").expect("write file");
        fs::write(root.join("b.txt"), "b\n").expect("write file");
        git(root, &["add", "a.txt", "b.txt"]);

        let requests = vec![
            ("newline", ":0:a.txt\n:0:a.txt".to_string()),
            ("a", ":0:a.txt".to_string()),
            ("b", ":0:b.txt".to_string()),
        ];
        let objects = read_git_objects(root, requests).expect("read objects");

        assert_eq!(objects.get("newline"), None);
        assert_eq!(objects["a"], "a\n");
        assert_eq!(objects["b"], "b\n");
    }

    #[test]
    fn should_stage_a_name_with_glob_characters_literally() {
        let (temp_dir, backend, _repo, _ids) = setup_standard_parity_repo();
        let root = temp_dir.path();
        git(root, &["reset", "--quiet", "--hard"]);
        write_file(root, "f[1].txt", "reviewed\n");
        write_file(root, "f1.txt", "not reviewed\n");

        backend.stage_file(Path::new("f[1].txt")).expect("stage");

        assert_eq!(
            backend.list_changed_paths(ChangeKind::Staged).unwrap(),
            [PathBuf::from("f[1].txt")]
        );
    }

    #[test]
    fn should_not_apply_textconv_filters() {
        let (temp_dir, backend, _repo, _ids) = setup_standard_parity_repo();
        let root = temp_dir.path();
        git(root, &["reset", "--quiet", "--hard"]);
        write_file(root, ".gitattributes", "*.txt diff=shout\n");
        write_file(root, "shout.sh", "echo CONVERTED\ntr a-z A-Z < \"$1\"\n");
        git(root, &["config", "diff.shout.textconv", "sh ./shout.sh"]);
        write_file(root, "modified.txt", "edited\n");

        let added = |hunks: &[DiffHunk]| {
            hunks
                .iter()
                .flat_map(|hunk| &hunk.lines)
                .filter(|line| line.origin == LineOrigin::Addition)
                .map(|line| (line.new_lineno, line.content.clone()))
                .collect::<Vec<_>>()
        };
        let files = backend
            .get_working_tree_diff(&SyntaxHighlighter::default())
            .expect("diff");
        let file = files
            .iter()
            .find(|file| file.display_path() == Path::new("modified.txt"))
            .expect("modified.txt is in the diff");
        assert_eq!(added(&file.hunks), [(Some(1), "edited".to_string())]);

        // The same builder serves the forge backends' local diffs.
        let patches =
            crate::vcs::git::raw::run_git_diff(root, &["HEAD", "--", "modified.txt"]).unwrap();
        let files = diff_parser::parse_file_patches(patches).unwrap();
        assert_eq!(added(&files[0].hunks), [(Some(1), "edited".to_string())]);
    }

    #[test]
    fn should_not_report_an_empty_untracked_directory_as_a_change() {
        let temp_dir = tempfile::tempdir().expect("failed to create temp dir");
        let root = temp_dir.path();
        git(root, &["init", "--quiet"]);
        fs::create_dir(root.join("empty")).unwrap();
        assert!(!has_untracked_changes(root, &[]).unwrap());

        write_file(root, "empty/new.txt", "new\n");
        assert!(has_untracked_changes(root, &[]).unwrap());
    }

    // Windows drops trailing spaces from directory names.
    #[cfg(unix)]
    #[test]
    fn should_open_a_repository_whose_directory_ends_in_a_space() {
        let temp_dir = tempfile::tempdir().expect("failed to create temp dir");
        let root = temp_dir.path().join("repo ");
        fs::create_dir(&root).unwrap();
        git(&root, &["init", "--quiet"]);

        let backend = GitCliBackend::discover_from(&root, DiffWhitespaceMode::Normal, true)
            .expect("discover");

        assert_eq!(
            backend.info().root_path.canonicalize().unwrap(),
            root.canonicalize().unwrap()
        );
    }

    #[test]
    fn git_log_format_respects_mailmap() {
        // given a commit authored as "Raw Author <raw@example.test>" and a
        // worktree `.mailmap` rewriting that identity to "Mapped <mapped@example.invalid>"
        let temp_dir = tempfile::tempdir().expect("failed to create temp dir");
        let root = temp_dir.path();

        git(root, &["init", "--quiet"]);
        fs::write(root.join("a.txt"), "a\n").expect("failed to write file");
        git(root, &["add", "a.txt"]);
        git(
            root,
            &[
                "-c",
                "user.name=Raw Author",
                "-c",
                "user.email=raw@example.test",
                "commit",
                "--quiet",
                "-m",
                "first",
            ],
        );
        fs::write(
            root.join(".mailmap"),
            "Mapped <mapped@example.invalid> Raw Author <raw@example.test>\n",
        )
        .expect("failed to write mailmap");

        // when running git log with the same format tuicr uses (%aN respects .mailmap)
        let output = run_git_command_args(root, ["log", "--max-count=1", COMMIT_FORMAT])
            .expect("failed to run git log");

        let commits = parse_commit_records(&output, &HashMap::new());

        // then the mapped author name is used, not the raw one
        assert_eq!(commits.len(), 1);
        assert_eq!(commits[0].author, "Mapped");
        assert_ne!(commits[0].author, "Raw Author");
    }

    #[test]
    fn should_not_lazy_fetch_missing_objects_in_a_partial_clone_batch() {
        use crate::forge::local_git::test_support::{clone_without_blobs, init_repo_with_commit};

        let dir = tempfile::tempdir().expect("tempdir");
        let origin = dir.path().join("origin");
        fs::create_dir(&origin).expect("origin dir");
        let sha = init_repo_with_commit(&origin, &["add file"]);
        let clone = dir.path().join("clone");
        clone_without_blobs(&origin, &clone);

        // `git cat-file --batch` would otherwise fetch the missing blob from
        // the promisor remote and return it.
        let objects =
            read_git_objects_without_lazy_fetch(&clone, vec![(0usize, format!("{sha}:file.txt"))])
                .expect("batch read");
        assert!(objects.is_empty(), "missing blob was read: {objects:?}");
    }

    #[test]
    fn parses_porcelain_status_sides() {
        assert_eq!(
            parse_porcelain_status(b"M  staged\0 M unstaged\0?? untracked\0"),
            VcsChangeStatus {
                staged: true,
                unstaged: true,
            }
        );
        assert_eq!(parse_porcelain_status(b""), VcsChangeStatus::default());
    }

    fn write_file(workdir: &Path, path: &str, content: &str) {
        let full_path = workdir.join(path);
        fs::create_dir_all(full_path.parent().expect("test path should have parent"))
            .expect("failed to create parent");
        fs::write(full_path, content).expect("failed to write file");
    }

    fn remove_file(workdir: &Path, path: &str) {
        fs::remove_file(workdir.join(path)).expect("failed to remove file");
    }

    fn summarize_files(
        files: Vec<DiffFile>,
    ) -> Vec<(Option<PathBuf>, Option<PathBuf>, FileStatus)> {
        let mut summary: Vec<_> = files
            .into_iter()
            .map(|file| (file.old_path, file.new_path, file.status))
            .collect();
        summary.sort_by(|left, right| {
            left.0
                .cmp(&right.0)
                .then_with(|| left.1.cmp(&right.1))
                .then_with(|| left.2.as_char().cmp(&right.2.as_char()))
        });
        summary
    }

    fn setup_sparse_index_repo() -> (tempfile::TempDir, GitCliBackend, Vec<String>) {
        let temp_dir = tempfile::tempdir().expect("failed to create temp dir");
        let workdir = temp_dir.path();

        git(workdir, &["init"]);
        git(workdir, &["config", "user.email", "test@example.com"]);
        git(workdir, &["config", "user.name", "Test User"]);
        write_file(workdir, "keep/file.txt", "keep base\n");
        write_file(workdir, "hidden/file.txt", "hidden base\n");
        git(workdir, &["add", "."]);
        git(workdir, &["commit", "-m", "initial"]);
        let first_id = run_git_command(workdir, &["rev-parse", "HEAD"])
            .expect("failed to resolve first commit")
            .trim()
            .to_string();

        write_file(workdir, "keep/file.txt", "keep next\n");
        git(workdir, &["add", "."]);
        git(workdir, &["commit", "-m", "second"]);
        let second_id = run_git_command(workdir, &["rev-parse", "HEAD"])
            .expect("failed to resolve second commit")
            .trim()
            .to_string();

        git(workdir, &["sparse-checkout", "init", "--cone"]);
        git(workdir, &["sparse-checkout", "set", "keep"]);
        git(workdir, &["sparse-checkout", "reapply", "--sparse-index"]);
        git(workdir, &["config", "advice.sparseIndexExpanded", "false"]);

        let backend = GitCliBackend::discover_from(workdir, DiffWhitespaceMode::Normal, true)
            .expect("failed to discover backend");
        (temp_dir, backend, vec![first_id, second_id])
    }

    fn setup_standard_parity_repo() -> (
        tempfile::TempDir,
        GitCliBackend,
        git2::Repository,
        Vec<String>,
    ) {
        let temp_dir = tempfile::tempdir().expect("failed to create temp dir");
        let workdir = temp_dir.path();

        git(workdir, &["init"]);
        git(workdir, &["config", "user.email", "test@example.com"]);
        git(workdir, &["config", "user.name", "Test User"]);
        write_file(workdir, "modified.txt", "modified base\n");
        write_file(workdir, "deleted.txt", "deleted base\n");
        write_file(workdir, "staged.txt", "staged base\n");
        write_file(workdir, "range.txt", "range base\n");
        git(workdir, &["add", "."]);
        git(workdir, &["commit", "-m", "initial"]);
        let first_id = run_git_command(workdir, &["rev-parse", "HEAD"])
            .expect("failed to resolve first commit")
            .trim()
            .to_string();

        write_file(workdir, "range.txt", "range changed\n");
        git(workdir, &["add", "range.txt"]);
        git(workdir, &["commit", "-m", "second"]);
        let second_id = run_git_command(workdir, &["rev-parse", "HEAD"])
            .expect("failed to resolve second commit")
            .trim()
            .to_string();

        write_file(workdir, "modified.txt", "modified changed\n");
        remove_file(workdir, "deleted.txt");
        write_file(workdir, "staged.txt", "staged changed\n");
        git(workdir, &["add", "staged.txt"]);
        write_file(workdir, "untracked.txt", "untracked\n");

        let cli_backend = GitCliBackend::discover_from(workdir, DiffWhitespaceMode::Normal, true)
            .expect("failed to discover cli backend");
        let repo = git2::Repository::open(workdir).expect("failed to open git2 repo");
        (temp_dir, cli_backend, repo, vec![first_id, second_id])
    }

    fn setup_merge_range_repo() -> (
        tempfile::TempDir,
        GitCliBackend,
        git2::Repository,
        String,
        String,
    ) {
        let temp_dir = tempfile::tempdir().expect("failed to create temp dir");
        let workdir = temp_dir.path();

        git(workdir, &["init"]);
        git(workdir, &["config", "user.email", "test@example.com"]);
        git(workdir, &["config", "user.name", "Test User"]);
        git(workdir, &["config", "commit.gpgsign", "false"]);
        write_file(workdir, "shared.txt", "base\n");
        git(workdir, &["add", "."]);
        git(workdir, &["commit", "-m", "base"]);
        let base_id = run_git_command(workdir, &["rev-parse", "HEAD"])
            .expect("failed to resolve base commit")
            .trim()
            .to_string();

        git(workdir, &["switch", "-c", "side"]);
        write_file(workdir, "side.txt", "side\n");
        git(workdir, &["add", "."]);
        git(workdir, &["commit", "-m", "side"]);

        git(workdir, &["switch", "-c", "trunk", &base_id]);
        write_file(workdir, "shared.txt", "base\ntrunk-only\n");
        git(workdir, &["add", "."]);
        git(workdir, &["commit", "-m", "trunk only"]);
        let left_id = run_git_command(workdir, &["rev-parse", "HEAD"])
            .expect("failed to resolve left commit")
            .trim()
            .to_string();

        git(workdir, &["merge", "--no-ff", "side", "-m", "merge side"]);
        let right_id = run_git_command(workdir, &["rev-parse", "HEAD"])
            .expect("failed to resolve right commit")
            .trim()
            .to_string();

        let cli_backend = GitCliBackend::discover_from(workdir, DiffWhitespaceMode::Normal, true)
            .expect("failed to discover cli backend");
        let repo = git2::Repository::open(workdir).expect("failed to open git2 repo");
        (temp_dir, cli_backend, repo, left_id, right_id)
    }

    #[test]
    fn parses_git_runtime_flags_across_config_shapes() {
        // (config_output, expected (untracked_cache, fsmonitor)): a single config read
        // with a path-valued fsmonitor; feature.manyfiles enables untracked cache by
        // default and is overridden by an explicit core.untrackedcache; valueless
        // booleans and mixed casing.
        let rows: &[(&str, (bool, bool))] = &[
            (
                "core.untrackedcache true\ncore.fsmonitor .git/hooks/fsmonitor-watchman\n",
                (true, true),
            ),
            ("feature.manyfiles true\n", (true, false)),
            (
                "feature.manyfiles true\ncore.untrackedcache keep\n",
                (false, false),
            ),
            ("core.untrackedcache\ncore.fsmonitor\n", (true, true)),
            (
                "core.untrackedcache Yes\ncore.fsmonitor False\n",
                (true, false),
            ),
        ];
        for (output, expected) in rows {
            assert_eq!(
                parse_git_runtime_flags(output),
                *expected,
                "output={output:?}"
            );
        }
    }

    #[test]
    fn discovers_sparse_index_repo_mode() {
        let (_temp_dir, backend, _ids) = setup_sparse_index_repo();

        assert_eq!(backend.repo_mode(), GitRepoMode::SparseIndex);
    }

    #[test]
    fn gets_recent_commits_in_sparse_index() {
        let (_temp_dir, backend, _ids) = setup_sparse_index_repo();

        let commits = backend
            .get_recent_commits(0, 10)
            .expect("failed to get commits");

        assert_eq!(commits.len(), 2);
        assert_eq!(commits[0].summary, "second");
        assert_eq!(commits[1].summary, "initial");
    }

    #[test]
    fn resolves_revisions_in_sparse_index() {
        let (_temp_dir, backend, ids) = setup_sparse_index_repo();
        let revset = format!("{}..{}", ids[0], ids[1]);

        let resolved = backend
            .resolve_revision_range(&revset)
            .expect("failed to resolve revisions");

        assert_eq!(resolved.commit_ids.as_ref(), &[ids[1].clone()]);
    }

    #[test]
    fn reads_commit_range_diff_in_sparse_index() {
        let (_temp_dir, backend, ids) = setup_sparse_index_repo();

        let files = backend
            .get_commit_range_diff(
                &ResolvedRevisionRange::from_owned_commit_ids(
                    vec![ids[1].clone()],
                    RevisionDiffTarget::CommitList,
                ),
                &SyntaxHighlighter::default(),
            )
            .expect("failed to get sparse commit range diff");

        assert_eq!(files.len(), 1);
        assert_eq!(
            files[0].new_path.as_deref(),
            Some(Path::new("keep/file.txt"))
        );
    }

    #[test]
    fn returns_no_changes_for_clean_sparse_index() {
        let (_temp_dir, backend, _ids) = setup_sparse_index_repo();

        assert!(matches!(
            backend.get_working_tree_diff(&SyntaxHighlighter::default()),
            Err(TuicrError::NoChanges)
        ));
    }

    #[test]
    fn reads_working_tree_diff_and_untracked_files_in_sparse_index() {
        let (temp_dir, backend, _ids) = setup_sparse_index_repo();
        let workdir = temp_dir.path();
        write_file(workdir, "keep/file.txt", "keep changed\n");
        write_file(workdir, "keep/new.txt", "new sparse file\n");
        write_file(workdir, "hidden/outside.txt", "outside cone\n");

        let files = backend
            .get_working_tree_diff(&SyntaxHighlighter::default())
            .expect("failed to get sparse working tree diff");

        let paths: Vec<_> = files
            .iter()
            .filter_map(|file| file.new_path.as_deref())
            .collect();
        assert!(paths.contains(&Path::new("keep/file.txt")));
        assert!(paths.contains(&Path::new("keep/new.txt")));
        assert!(!paths.contains(&Path::new("hidden/outside.txt")));
    }

    #[test]
    fn reads_verbatim_paths_that_are_ambiguous_in_display_headers() {
        let temp_dir = tempfile::tempdir().expect("failed to create temp dir");
        let workdir = temp_dir.path();

        git(workdir, &["init"]);
        git(workdir, &["config", "user.email", "test@example.com"]);
        git(workdir, &["config", "user.name", "Test User"]);
        write_file(workdir, "日本語 b/and name.txt", "base\n");
        write_file(workdir, "old b/left and right.txt", "rename me\n");
        let binary_path = workdir.join("binary and b/image and data.bin");
        fs::create_dir_all(binary_path.parent().unwrap()).unwrap();
        fs::write(&binary_path, [0, 1, 2, 3]).unwrap();
        git(workdir, &["add", "."]);
        git(workdir, &["commit", "-m", "initial"]);

        write_file(workdir, "日本語 b/and name.txt", "base\nchanged\n");
        fs::create_dir_all(workdir.join("renamed b")).unwrap();
        git(
            workdir,
            &[
                "mv",
                "old b/left and right.txt",
                "renamed b/right and left.txt",
            ],
        );
        fs::write(&binary_path, [0, 1, 9, 3]).unwrap();

        let backend = GitCliBackend::discover_from(workdir, DiffWhitespaceMode::Normal, true)
            .expect("failed to discover CLI backend");
        let files = backend
            .get_working_tree_diff(&SyntaxHighlighter::default())
            .expect("failed to parse structured Git diff");

        assert!(files.iter().any(|file| {
            file.new_path.as_deref() == Some(Path::new("日本語 b/and name.txt"))
        }));
        let renamed = files
            .iter()
            .find(|file| {
                file.new_path.as_deref() == Some(Path::new("renamed b/right and left.txt"))
            })
            .expect("renamed path should come from raw metadata");
        assert_eq!(
            renamed.old_path.as_deref(),
            Some(Path::new("old b/left and right.txt"))
        );
        let binary = files
            .iter()
            .find(|file| {
                file.new_path.as_deref() == Some(Path::new("binary and b/image and data.bin"))
            })
            .expect("binary file should be present");
        assert!(binary.is_binary);
    }

    #[test]
    fn reads_staged_diff_and_stages_files_in_sparse_index() {
        let (temp_dir, backend, _ids) = setup_sparse_index_repo();
        let workdir = temp_dir.path();
        write_file(workdir, "keep/file.txt", "keep staged\n");

        backend
            .stage_file(Path::new("keep/file.txt"))
            .expect("failed to stage file");
        let files = backend
            .get_staged_diff(&SyntaxHighlighter::default())
            .expect("failed to get sparse staged diff");

        assert_eq!(files.len(), 1);
        assert_eq!(
            files[0].new_path.as_deref(),
            Some(Path::new("keep/file.txt"))
        );
    }

    #[test]
    fn detects_change_status_without_loading_diff() {
        let (temp_dir, backend, _ids) = setup_sparse_index_repo();
        write_file(temp_dir.path(), "keep/file.txt", "keep modified\n");

        let status = backend
            .get_change_status()
            .expect("failed to get change status");

        assert_eq!(
            status,
            VcsChangeStatus {
                staged: false,
                unstaged: true,
            }
        );
    }

    #[test]
    fn detects_untracked_files_when_git_status_hides_them() {
        let temp_dir = tempfile::tempdir().expect("failed to create temp dir");
        let workdir = temp_dir.path();
        git(workdir, &["init"]);
        git(workdir, &["config", "status.showUntrackedFiles", "no"]);
        write_file(workdir, "untracked.txt", "untracked\n");
        let backend = GitCliBackend::discover_from(workdir, DiffWhitespaceMode::Normal, true)
            .expect("failed to discover cli backend");

        let status = backend
            .get_change_status()
            .expect("failed to get change status");

        assert_eq!(
            status,
            VcsChangeStatus {
                staged: false,
                unstaged: true,
            }
        );
    }

    #[test]
    fn ignores_untracked_files_outside_sparse_cone_in_change_status() {
        let (temp_dir, backend, _ids) = setup_sparse_index_repo();
        write_file(temp_dir.path(), "hidden/outside.txt", "outside cone\n");

        let status = backend
            .get_change_status()
            .expect("failed to get change status");

        assert_eq!(status, VcsChangeStatus::default());
    }

    #[test]
    fn detects_untracked_files_inside_sparse_cone_in_change_status() {
        let (temp_dir, mut backend, _ids) = setup_sparse_index_repo();
        write_file(temp_dir.path(), "keep/new.txt", "inside cone\n");

        let status = backend
            .get_change_status()
            .expect("failed to get change status");

        assert_eq!(
            status,
            VcsChangeStatus {
                staged: false,
                unstaged: true,
            }
        );
        backend.include_untracked = false;
        assert_eq!(
            backend.get_change_status().unwrap(),
            VcsChangeStatus::default()
        );
        assert!(
            backend
                .list_changed_paths(ChangeKind::Unstaged)
                .unwrap()
                .is_empty()
        );
        assert!(matches!(
            backend.get_unstaged_diff(&SyntaxHighlighter::plain()),
            Err(TuicrError::NoChanges)
        ));
    }

    #[test]
    fn cli_diff_outputs_match_libgit2_for_shared_git_operations() {
        let (_temp_dir, cli_backend, repo, ids) = setup_standard_parity_repo();
        let highlighter = SyntaxHighlighter::default();

        assert_eq!(
            summarize_files(cli_backend.get_working_tree_diff(&highlighter).unwrap()),
            summarize_files(
                diff::get_working_tree_diff(&repo, &DiffWhitespaceMode::Normal, true, &highlighter)
                    .unwrap()
            )
        );
        assert_eq!(
            summarize_files(cli_backend.get_staged_diff(&highlighter).unwrap()),
            summarize_files(
                diff::get_staged_diff(&repo, &DiffWhitespaceMode::Normal, &highlighter).unwrap()
            )
        );
        assert_eq!(
            summarize_files(cli_backend.get_unstaged_diff(&highlighter).unwrap()),
            summarize_files(
                diff::get_unstaged_diff(&repo, &DiffWhitespaceMode::Normal, true, &highlighter)
                    .unwrap()
            )
        );
        assert_eq!(
            summarize_files(
                cli_backend
                    .get_commit_range_diff(
                        &ResolvedRevisionRange::from_owned_commit_ids(
                            vec![ids[1].clone()],
                            RevisionDiffTarget::CommitList,
                        ),
                        &highlighter
                    )
                    .unwrap()
            ),
            summarize_files(
                diff::get_commit_range_diff(
                    &repo,
                    &ResolvedRevisionRange::from_owned_commit_ids(
                        vec![ids[1].clone()],
                        RevisionDiffTarget::CommitList,
                    ),
                    &DiffWhitespaceMode::Normal,
                    &highlighter,
                )
                .unwrap()
            )
        );
        assert_eq!(
            summarize_files(
                cli_backend
                    .get_working_tree_with_commits_diff(&[ids[1].clone()], &highlighter)
                    .unwrap()
            ),
            summarize_files(
                diff::get_working_tree_with_commits_diff(
                    &repo,
                    &[ids[1].clone()],
                    &DiffWhitespaceMode::Normal,
                    true,
                    &highlighter
                )
                .unwrap()
            )
        );

        let cli_commits = cli_backend.get_recent_commits(0, 10).unwrap();
        let libgit2_commits = repository::get_recent_commits(&repo, 0, 10).unwrap();
        assert_eq!(
            cli_commits
                .iter()
                .map(|commit| (&commit.id, &commit.summary, &commit.body))
                .collect::<Vec<_>>(),
            libgit2_commits
                .iter()
                .map(|commit| (&commit.id, &commit.summary, &commit.body))
                .collect::<Vec<_>>()
        );

        let revset = format!("{}..{}", ids[0], ids[1]);
        assert_eq!(
            cli_backend.resolve_revision_range(&revset).unwrap(),
            repository::resolve_revision_range(&repo, &revset).unwrap()
        );

        let cli_commit_info = cli_backend.get_commits_info(&ids).unwrap();
        let libgit2_commit_info = repository::get_commits_info(&repo, &ids).unwrap();
        assert_eq!(
            cli_commit_info
                .iter()
                .map(|commit| (&commit.id, &commit.summary, &commit.body))
                .collect::<Vec<_>>(),
            libgit2_commit_info
                .iter()
                .map(|commit| (&commit.id, &commit.summary, &commit.body))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn commit_range_with_merge_excludes_changes_already_in_left_ref() {
        // A range whose head is a merge commit must diff the requested
        // endpoints, not the first selected commit's parent.
        // Otherwise changes already present in the left ref appear in review.
        let (_temp_dir, cli_backend, repo, left_id, right_id) = setup_merge_range_repo();
        let highlighter = SyntaxHighlighter::default();
        let revisions = format!("{left_id}..{right_id}");

        let cli_range = cli_backend
            .resolve_revision_range(&revisions)
            .expect("failed to resolve cli revisions");
        assert_eq!(
            cli_range.diff_target,
            RevisionDiffTarget::Explicit {
                base: Some(left_id.clone()),
                head: right_id.clone(),
            }
        );
        let cli_files = cli_backend
            .get_commit_range_diff(&cli_range, &highlighter)
            .expect("failed to get cli range diff");

        let libgit2_range =
            repository::resolve_revision_range(&repo, &revisions).expect("failed to resolve range");
        assert_eq!(
            libgit2_range.diff_target,
            RevisionDiffTarget::Explicit {
                base: Some(left_id),
                head: right_id,
            }
        );
        let libgit2_files = diff::get_commit_range_diff(
            &repo,
            &libgit2_range,
            &DiffWhitespaceMode::Normal,
            &highlighter,
        )
        .expect("failed to get libgit2 range diff");

        assert_eq!(
            summarize_files(cli_files),
            vec![(
                Some(PathBuf::from("side.txt")),
                Some(PathBuf::from("side.txt")),
                FileStatus::Added,
            )]
        );
        assert_eq!(
            summarize_files(libgit2_files),
            vec![(
                Some(PathBuf::from("side.txt")),
                Some(PathBuf::from("side.txt")),
                FileStatus::Added,
            )]
        );
    }

    #[test]
    fn cli_diff_ignores_all_whitespace_when_configured() {
        let temp_dir = tempfile::tempdir().expect("failed to create temp dir");
        let workdir = temp_dir.path();

        git(workdir, &["init"]);
        git(workdir, &["config", "user.email", "test@example.com"]);
        git(workdir, &["config", "user.name", "Test User"]);
        git(workdir, &["config", "commit.gpgsign", "false"]);
        write_file(workdir, "file.txt", "alpha\nbeta\n");
        git(workdir, &["add", "."]);
        git(workdir, &["commit", "-m", "initial"]);

        let backend = GitCliBackend::discover_from(workdir, DiffWhitespaceMode::IgnoreAll, true)
            .expect("failed to discover cli backend");

        write_file(workdir, "file.txt", " alpha \n beta\n");
        assert!(matches!(
            backend.get_working_tree_diff(&SyntaxHighlighter::default()),
            Err(TuicrError::NoChanges)
        ));

        write_file(workdir, "file.txt", " alpha \ngamma\n");
        let files = backend
            .get_working_tree_diff(&SyntaxHighlighter::default())
            .expect("non-whitespace edit should still produce a diff");
        assert_eq!(files.len(), 1);
    }

    #[test]
    fn whitespace_filter_pairs_remaining_patch_with_its_verbatim_path() {
        let temp_dir = tempfile::tempdir().expect("failed to create temp dir");
        let workdir = temp_dir.path();
        let substantive_path = "dir b/literal [and] name.txt";

        git(workdir, &["init"]);
        git(workdir, &["config", "user.email", "test@example.com"]);
        git(workdir, &["config", "user.name", "Test User"]);
        git(workdir, &["config", "commit.gpgsign", "false"]);
        write_file(workdir, "whitespace.txt", "alpha\nbeta\n");
        write_file(workdir, substantive_path, "before\n");
        git(workdir, &["add", "."]);
        git(workdir, &["commit", "-m", "initial"]);

        write_file(workdir, "whitespace.txt", " alpha \n beta\n");
        write_file(workdir, substantive_path, "after\n");

        let backend = GitCliBackend::discover_from(workdir, DiffWhitespaceMode::IgnoreAll, true)
            .expect("failed to discover cli backend");
        let files = backend
            .get_working_tree_diff(&SyntaxHighlighter::default())
            .expect("substantive edit should produce a diff");

        assert_eq!(files.len(), 1);
        assert_eq!(
            files[0].new_path.as_deref(),
            Some(Path::new(substantive_path))
        );
    }

    fn init_repo(workdir: &Path) {
        git(workdir, &["init"]);
        git(workdir, &["config", "user.email", "test@example.com"]);
        git(workdir, &["config", "user.name", "Test User"]);
    }

    fn cli(workdir: &Path) -> GitCliBackend {
        GitCliBackend::discover_from(workdir, DiffWhitespaceMode::default(), true).unwrap()
    }

    #[test]
    fn ignores_user_color_and_blank_line_diff_config() {
        let temp_dir = tempfile::tempdir().unwrap();
        let workdir = temp_dir.path();
        init_repo(workdir);
        git(workdir, &["config", "color.ui", "always"]);
        git(workdir, &["config", "diff.suppressBlankEmpty", "true"]);
        write_file(workdir, "f.txt", "a\n\nb\n");
        git(workdir, &["add", "."]);
        git(workdir, &["commit", "-m", "initial"]);
        write_file(workdir, "f.txt", "a\n\nc\n");

        let files = cli(workdir)
            .get_working_tree_diff(&SyntaxHighlighter::default())
            .unwrap();
        assert_eq!(files.len(), 1);
        let raw = crate::vcs::git::raw::run_git_diff(workdir, &[]).unwrap();
        assert_eq!(raw.len(), 1);
        let parsed = diff_parser::parse_file_patches(raw).unwrap();
        // suppressBlankEmpty would drop the blank context line's leading space.
        assert_eq!(parsed[0].hunks[0].lines.len(), 4);
    }

    fn make_conflict(workdir: &Path) {
        init_repo(workdir);
        write_file(workdir, "conflict.txt", "base\n");
        write_file(workdir, "clean.txt", "one\n");
        git(workdir, &["add", "."]);
        git(workdir, &["commit", "-m", "base"]);
        git(workdir, &["checkout", "-b", "other"]);
        write_file(workdir, "conflict.txt", "other\n");
        git(workdir, &["commit", "-am", "other"]);
        git(workdir, &["checkout", "-"]);
        write_file(workdir, "conflict.txt", "main\n");
        git(workdir, &["commit", "-am", "main"]);
        let status = Command::new("git")
            .current_dir(workdir)
            .args(["merge", "other"])
            .output()
            .unwrap();
        assert!(!status.status.success());
        write_file(workdir, "clean.txt", "two\n");
    }

    #[test]
    fn shows_merge_conflicts_as_modified_without_hunks() {
        let temp_dir = tempfile::tempdir().unwrap();
        let workdir = temp_dir.path();
        make_conflict(workdir);
        let backend = cli(workdir);
        let hl = SyntaxHighlighter::default();

        let unstaged = backend.get_unstaged_diff(&hl).unwrap();
        let conflict = unstaged
            .iter()
            .find(|f| f.new_path.as_deref() == Some(Path::new("conflict.txt")))
            .unwrap();
        assert_eq!(conflict.status, FileStatus::Modified);
        assert!(conflict.hunks.is_empty());
        assert!(unstaged.iter().any(|f| f.hunks.len() == 1));

        let staged = backend.get_staged_diff(&hl).unwrap();
        assert!(
            staged
                .iter()
                .any(|f| f.new_path.as_deref() == Some(Path::new("conflict.txt")))
        );
    }

    #[test]
    fn reads_working_tree_diff_on_unborn_head() {
        let temp_dir = tempfile::tempdir().unwrap();
        let workdir = temp_dir.path();
        init_repo(workdir);
        write_file(workdir, "staged.txt", "s\n");
        git(workdir, &["add", "staged.txt"]);
        write_file(workdir, "untracked.txt", "u\n");

        let files = cli(workdir)
            .get_working_tree_diff(&SyntaxHighlighter::default())
            .unwrap();
        assert_eq!(files.len(), 2);
        assert!(files.iter().all(|f| f.status == FileStatus::Added));
    }

    #[cfg(unix)]
    #[test]
    fn renders_untracked_symlink_text_without_following_it() {
        let temp_dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let workdir = temp_dir.path();
        init_repo(workdir);
        write_file(workdir, "tracked.txt", "t\n");
        git(workdir, &["add", "."]);
        git(workdir, &["commit", "-m", "initial"]);
        std::fs::write(outside.path().join("secret.txt"), "SECRET\n").unwrap();
        std::os::unix::fs::symlink(outside.path().join("secret.txt"), workdir.join("link"))
            .unwrap();
        std::os::unix::fs::symlink("nonexistent-target", workdir.join("dangling")).unwrap();

        let files = cli(workdir)
            .get_unstaged_diff(&SyntaxHighlighter::default())
            .unwrap();
        let line = |name: &str| {
            let file = files
                .iter()
                .find(|f| f.new_path.as_deref() == Some(Path::new(name)))
                .unwrap_or_else(|| panic!("{name} missing"));
            file.hunks[0].lines[0].content.clone()
        };
        assert_eq!(line("dangling"), "nonexistent-target");
        assert!(!line("link").contains("SECRET"));

        let backend = cli(workdir);
        let link = Path::new("link");
        assert!(
            backend
                .file_line_count(link, FileStatus::Added, None)
                .is_err()
        );
        assert!(
            backend
                .fetch_context_lines(link, FileStatus::Added, None, 1, 1)
                .is_err()
        );
    }

    #[test]
    fn untracked_diff_skips_special_files() {
        let dev_null = Path::new("/dev/null");
        assert!(build_untracked_diff_file(Path::new("null"), dev_null).is_none());
    }

    #[test]
    fn whitespace_filtered_patches_keep_patchless_conflict_records() {
        let temp_dir = tempfile::tempdir().unwrap();
        let workdir = temp_dir.path();
        make_conflict(workdir);
        let args: Vec<String> = ["diff", "--raw", "-z", "--patch", "--ignore-all-space"]
            .map(String::from)
            .into();
        let out = Command::new("git")
            .current_dir(workdir)
            .args(&args)
            .output()
            .unwrap()
            .stdout;
        let files = parse_whitespace_filtered_patches(workdir, &args, &out).unwrap();
        let conflict = files
            .iter()
            .find(|f| f.new_path.as_deref() == Some(Path::new("conflict.txt")))
            .unwrap();
        assert_eq!(conflict.status, FileStatus::Modified);
    }

    #[test]
    fn cone_sparse_checkout_includes_root_and_ancestor_untracked_files() {
        let temp_dir = tempfile::tempdir().unwrap();
        let workdir = temp_dir.path();
        git(workdir, &["init"]);
        git(workdir, &["config", "user.email", "test@example.com"]);
        git(workdir, &["config", "user.name", "Test"]);
        write_file(
            workdir,
            "root_tracked.txt",
            "root
",
        );
        write_file(
            workdir,
            "a/b/in_cone.txt",
            "in cone
",
        );
        write_file(
            workdir,
            "a/other/out.txt",
            "out
",
        );
        write_file(
            workdir,
            "outside/out.txt",
            "out
",
        );
        git(workdir, &["add", "."]);
        git(workdir, &["commit", "-m", "initial"]);

        git(workdir, &["sparse-checkout", "set", "a/b"]);

        write_file(
            workdir,
            "root_untracked.txt",
            "new at root
",
        );
        write_file(
            workdir,
            "a/ancestor_untracked.txt",
            "new in ancestor
",
        );
        write_file(
            workdir,
            "a/b/cone_untracked.txt",
            "new in cone
",
        );
        write_file(
            workdir,
            "a/other/out_untracked.txt",
            "outside sibling
",
        );
        write_file(
            workdir,
            "outside/out_untracked.txt",
            "outside root
",
        );

        let backend =
            GitCliBackend::discover_from(workdir, DiffWhitespaceMode::Normal, true).unwrap();

        let paths = backend.list_changed_paths(ChangeKind::Unstaged).unwrap();
        assert!(
            paths.contains(&PathBuf::from("root_untracked.txt")),
            "root untracked file missing from cone-mode changed paths: {paths:?}"
        );
        assert!(
            paths.contains(&PathBuf::from("a/ancestor_untracked.txt")),
            "ancestor-dir untracked file missing from cone-mode changed paths: {paths:?}"
        );
        assert!(paths.contains(&PathBuf::from("a/b/cone_untracked.txt")));
        assert!(!paths.contains(&PathBuf::from("a/other/out_untracked.txt")));
        assert!(!paths.contains(&PathBuf::from("outside/out_untracked.txt")));

        let diff_files = backend
            .get_working_tree_diff(&SyntaxHighlighter::default())
            .unwrap();
        let diff_paths: Vec<&Path> = diff_files
            .iter()
            .filter_map(|f| f.new_path.as_deref())
            .collect();
        assert!(diff_paths.contains(&Path::new("root_untracked.txt")));
        assert!(diff_paths.contains(&Path::new("a/ancestor_untracked.txt")));
        assert!(diff_paths.contains(&Path::new("a/b/cone_untracked.txt")));
        assert!(!diff_paths.contains(&Path::new("outside/out_untracked.txt")));
    }

    #[cfg(unix)]
    #[test]
    fn split_nul_paths_preserves_non_utf8_bytes_on_unix() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;

        let paths = split_nul_paths(b"ok.txt\0bad-\xff-name.txt\0");
        assert_eq!(paths.len(), 2);
        assert_eq!(paths[0], PathBuf::from("ok.txt"));
        assert_eq!(
            paths[1],
            PathBuf::from(OsStr::from_bytes(b"bad-\xff-name.txt"))
        );

        let mut streamed = Vec::new();
        for_each_nul_path(&b"ok.txt\0bad-\xff-name.txt"[..], |p| {
            streamed.push(p);
            Ok(())
        })
        .unwrap();
        assert_eq!(streamed, paths);
    }

    #[test]
    fn whitespace_filtered_patches_handle_copied_source_also_modified() {
        let temp_dir = tempfile::tempdir().unwrap();
        let workdir = temp_dir.path();
        git(workdir, &["init"]);
        git(workdir, &["config", "user.email", "test@example.com"]);
        git(workdir, &["config", "user.name", "Test"]);
        let base_lines = (1..=20)
            .map(|i| format!("line {i} shared content\n"))
            .collect::<String>();
        write_file(workdir, "src.txt", &base_lines);
        write_file(workdir, "ws_only.txt", "hello world\n");
        git(workdir, &["add", "."]);
        git(workdir, &["commit", "-m", "initial"]);

        // Copy src.txt -> dst.txt with a small real edit, also edit src.txt,
        // and make a whitespace-only change to ws_only.txt to trigger fallback.
        write_file(workdir, "dst.txt", &format!("{base_lines}added in copy\n"));
        write_file(
            workdir,
            "src.txt",
            &format!("{base_lines}added in source\n"),
        );
        write_file(workdir, "ws_only.txt", "hello    world\n");
        git(workdir, &["add", "."]);

        let args: Vec<String> = [
            "diff",
            "--cached",
            "--raw",
            "-z",
            "--patch",
            "-C",
            "--ignore-all-space",
        ]
        .map(String::from)
        .into();
        let out = Command::new("git")
            .current_dir(workdir)
            .args(&args)
            .output()
            .unwrap()
            .stdout;

        let files = parse_whitespace_filtered_patches(workdir, &args, &out)
            .expect("whitespace-filtered fallback should handle copied+modified source");
        assert!(
            files
                .iter()
                .any(|f| f.new_path.as_deref() == Some(Path::new("src.txt"))),
            "src.txt should be present"
        );
        let copy = files
            .iter()
            .find(|f| f.new_path.as_deref() == Some(Path::new("dst.txt")))
            .expect("dst.txt copy should be present");
        assert_eq!(copy.status, FileStatus::Copied);
        assert_eq!(copy.old_path.as_deref(), Some(Path::new("src.txt")));
        assert!(
            !files
                .iter()
                .any(|f| f.new_path.as_deref() == Some(Path::new("ws_only.txt"))),
            "whitespace-only file should be filtered out"
        );
    }
}
