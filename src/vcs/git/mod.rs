pub mod attributes;
mod cli;
pub mod context;
pub mod diff;
pub(crate) mod drafts;
mod libgit2;
pub(crate) mod raw;
#[cfg(test)]
mod rename_tests;
pub mod repository;
pub mod staging;
pub(crate) mod tracked;

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::error::{Result, TuicrError};
use crate::model::{DiffFile, DiffLine, FileStatus};
use crate::process::{CommandOutputError, CommandOutputErrorKind, run_command_output};
use crate::syntax::SyntaxHighlighter;

use super::traits::{
    ChangeKind, CommitInfo, ResolvedRevisionRange, VcsBackend, VcsChangeStatus, VcsDiffOptions,
    VcsInfo, WorkingCopyModel,
};
use cli::GitCliBackend;
pub use libgit2::Libgit2Backend;

// Re-exported for forge reads that must not lazy-fetch missing objects.
pub use super::calculate_gap;
pub(crate) use cli::read_git_objects_without_lazy_fetch;

/// RevisionExpression is Git's parsed view of a user-supplied revision string.
///
/// Accepted forms are:
/// `REV` for a single commit, such as `HEAD`;
/// `A..B`, `A..`, or `..B` for a two-dot range; and
/// `A...B` for a merge-base range.
pub(super) enum RevisionExpression<'a> {
    /// A single commit expression, for example `HEAD`.
    Single(&'a str),

    /// A two-dot range.
    ///
    /// `A..B` is represented as `base = "A"` and `head = "B"`.
    /// `A..` is represented as `base = "A"` and `head = "HEAD"`.
    /// `..B` is represented as `base = "HEAD"` and `head = "B"`.
    Range { base: &'a str, head: &'a str },

    /// A three-dot range, for example `A...B`.
    MergeBaseRange { left: &'a str, right: &'a str },
}

impl<'a> RevisionExpression<'a> {
    /// Parse Git revision syntax accepted by tuicr's `-r` option.
    ///
    /// This accepts `REV`, `A..B`, `A..`, `..B`, and `A...B`.
    /// Open-ended two-dot ranges are normalized to use `HEAD` for the
    /// missing endpoint.
    pub(super) fn parse(revisions: &'a str) -> Result<Self> {
        if let Some((left, right)) = revisions.split_once("...") {
            if left.is_empty() || right.is_empty() {
                return Err(TuicrError::VcsCommand(
                    "Invalid revision range: missing endpoint".into(),
                ));
            }
            return Ok(Self::MergeBaseRange { left, right });
        }

        if let Some((base, head)) = revisions.split_once("..") {
            let base = if base.is_empty() { "HEAD" } else { base };
            let head = if head.is_empty() { "HEAD" } else { head };
            return Ok(Self::Range { base, head });
        }

        Ok(Self::Single(revisions))
    }
}

/// Top-level Git backend.
///
/// This wrapper keeps Git backend selection in one place. Today it delegates to
/// the git2/libgit2 implementation; sparse-checkout support can add another
/// variant without pushing backend-specific branches into every operation.
pub enum GitBackend {
    Libgit2(Libgit2Backend),
    Cli(GitCliBackend),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitBackendPreference {
    Libgit2,
    Cli,
}

impl GitBackendPreference {
    pub fn from_config(value: Option<&str>) -> Self {
        match value {
            Some("cli") => Self::Cli,
            _ => Self::Libgit2,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitRepoMode {
    Standard,
    SparseCheckout,
    SparseIndex,
}

impl GitRepoMode {
    fn detect(root_path: &Path) -> Result<Self> {
        let output = run_git_command(
            root_path,
            &[
                "config",
                "--get-regexp",
                r"^(core\.sparsecheckout|index\.sparse)$",
            ],
        )
        .unwrap_or_default();

        Ok(Self::from_config(&output))
    }

    fn from_config(output: &str) -> Self {
        let mut sparse_checkout = false;
        let mut sparse_index = false;

        for line in output.lines() {
            let (key, value) = git_config_entry(line);
            match key {
                "core.sparsecheckout" => sparse_checkout = git_bool_config_enabled(value),
                "index.sparse" => sparse_index = git_bool_config_enabled(value),
                _ => {}
            }
        }

        if sparse_index {
            Self::SparseIndex
        } else if sparse_checkout {
            Self::SparseCheckout
        } else {
            Self::Standard
        }
    }

    fn is_sparse_checkout(self) -> bool {
        matches!(self, Self::SparseCheckout | Self::SparseIndex)
    }
}

impl GitBackend {
    /// Discover a git repository from the current directory.
    pub fn discover(preference: GitBackendPreference, options: VcsDiffOptions) -> Result<Self> {
        let cwd = std::env::current_dir().map_err(|_| TuicrError::NotARepository)?;
        Self::discover_from(&cwd, preference, options)
    }

    pub(crate) fn discover_from(
        cwd: &Path,
        preference: GitBackendPreference,
        options: VcsDiffOptions,
    ) -> Result<Self> {
        let env_changes_config = env_changes_git_config(std::env::vars_os().map(|(name, _)| name));
        Self::discover_with(cwd, preference, options, env_changes_config)
    }

    /// `discover_from` with the environment check passed in, so tests can force
    /// either answer without changing process-wide variables.
    fn discover_with(
        cwd: &Path,
        preference: GitBackendPreference,
        options: VcsDiffOptions,
        env_changes_config: bool,
    ) -> Result<Self> {
        let VcsDiffOptions {
            whitespace_mode,
            include_untracked,
        } = options;
        // Read settings from libgit2's config, because launching `git` four times
        // costs about 69 ms on every start.
        if preference == GitBackendPreference::Libgit2
            && !env_changes_config
            && let Ok(backend) =
                Libgit2Backend::discover_from(cwd, whitespace_mode.clone(), include_untracked)
            && let Ok(config) = backend.config()
        {
            if !config_requires_cli(&config) {
                return Ok(Self::Libgit2(backend));
            }
            return Ok(Self::Cli(GitCliBackend::discover_from(
                cwd,
                whitespace_mode,
                include_untracked,
            )?));
        }

        // Ask `git` here, because libgit2 could not open the repository or read
        // its config, or the environment changes config that libgit2 ignores.
        // SHA-256 and reftable repositories fail to open in libgit2.
        // TODO: remove reftable fallback logic when libgit2 supports it as part of https://github.com/libgit2/libgit2/issues/5352
        // TODO: remove split index fallback logic when libgit2 supports it as part of https://github.com/libgit2/libgit2/issues/6132
        let use_cli = preference == GitBackendPreference::Cli
            || uses_reftable(cwd)
            || uses_split_index(cwd)
            || uses_sha256(cwd);

        if use_cli {
            return Ok(Self::Cli(GitCliBackend::discover_from(
                cwd,
                whitespace_mode,
                include_untracked,
            )?));
        }

        let backend = Self::Libgit2(Libgit2Backend::discover_from(
            cwd,
            whitespace_mode.clone(),
            include_untracked,
        )?);
        let repo_mode = GitRepoMode::detect(&backend.info().root_path)?;
        if repo_mode.is_sparse_checkout() && !backend.supports_sparse_checkout() {
            return Ok(Self::Cli(GitCliBackend::discover_from(
                cwd,
                whitespace_mode,
                include_untracked,
            )?));
        }

        Ok(backend)
    }
}

#[cfg(test)]
thread_local! {
    static GIT_LAUNCHES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Read a named remote's fetch URL, including Git's `insteadOf` rewrites.
pub(super) fn remote_url(repo_root: &Path, name: &str) -> Result<String> {
    run_git_command(repo_root, &["remote", "get-url", "--", name])
}

fn run_git_command(workdir: &Path, args: &[&str]) -> Result<String> {
    #[cfg(test)]
    GIT_LAUNCHES.with(|count| count.set(count.get() + 1));
    // `-c commit.gpgsign=false` is a no-op for the read-only `config`/`init`
    // calls this makes in production, but it keeps the test-only `commit`
    // calls below from prompting contributors with commit signing enabled
    // globally to sign throwaway commits in temp repos.
    let full_args: Vec<&str> = [
        "-c",
        "commit.gpgsign=false",
        "-c",
        "init.defaultRefFormat=files",
    ]
    .into_iter()
    .chain(args.iter().copied())
    .collect();
    run_command_output(
        "git",
        Some(workdir),
        full_args.iter().map(|arg| OsStr::new(*arg)),
    )
    .map_err(git_command_error)
}

/// Make `command`, a `git` without arguments yet, take path arguments as exact
/// names. Git refuses to combine that with another mode from the environment.
fn use_literal_pathspecs(command: &mut Command) -> &mut Command {
    command
        .env_remove("GIT_GLOB_PATHSPECS")
        .env_remove("GIT_NOGLOB_PATHSPECS")
        .env_remove("GIT_ICASE_PATHSPECS")
        .arg("--literal-pathspecs")
}

pub(super) fn git_command_error(error: CommandOutputError) -> TuicrError {
    match error.kind {
        CommandOutputErrorKind::Unsuccessful => TuicrError::VcsCommand(error.stderr),
        CommandOutputErrorKind::NotFound | CommandOutputErrorKind::SpawnFailed => {
            TuicrError::VcsCommand(format!("Failed to run git: {}", error.stderr))
        }
    }
}

/// Return whether the config selects a layout that needs the Git CLI backend:
/// reftable, SHA-256, split index or sparse checkout. This function repeats
/// `uses_reftable`, `uses_sha256`, `uses_split_index` and `GitRepoMode::detect`
/// without launching `git`, so change them together.
fn config_requires_cli(config: &git2::Config) -> bool {
    let value = |key: &str| config.get_string(key).unwrap_or_default();
    let enabled = |key: &str| config.get_bool(key).unwrap_or(false);
    value("extensions.refStorage").eq_ignore_ascii_case("reftable")
        || value("extensions.objectFormat").eq_ignore_ascii_case("sha256")
        || enabled("core.splitIndex")
        || enabled("core.sparseCheckout")
        || enabled("index.sparse")
}

/// Return whether the environment changes where `git` reads config (`GIT_CONFIG*`)
/// or finds the repository (`GIT_DIR`, `GIT_COMMON_DIR`). libgit2 ignores these
/// variables, so only `git` can answer correctly when one is set.
fn env_changes_git_config(mut names: impl Iterator<Item = std::ffi::OsString>) -> bool {
    names.any(|name| {
        let name = name.to_string_lossy();
        name.starts_with("GIT_CONFIG") || name == "GIT_DIR" || name == "GIT_COMMON_DIR"
    })
}

/// Split a `git config --get-regexp` line into its key and value. A key
/// written without `=` prints alone and has no value.
fn git_config_entry(line: &str) -> (&str, Option<&str>) {
    line.split_once(' ')
        .map_or((line, None), |(key, value)| (key, Some(value)))
}

/// Read a boolean the way Git does: words are case-insensitive, an empty value
/// is false, and any integer but zero is true. `None` for anything else.
fn parse_git_bool(value: &str) -> Option<bool> {
    let is_any = |words: [&str; 3]| words.iter().any(|word| value.eq_ignore_ascii_case(word));
    if is_any(["true", "yes", "on"]) {
        Some(true)
    } else if value.is_empty() || is_any(["false", "no", "off"]) {
        Some(false)
    } else {
        parse_git_int(value).map(|number| number != 0)
    }
}

/// Parse an integer in Git's config syntax: an optional sign, a decimal, `0x`
/// hexadecimal or `0` octal number, and an optional unit `k`, `m` or `g`.
fn parse_git_int(value: &str) -> Option<i32> {
    let value = value.to_ascii_lowercase();
    let (number, unit) = match value.as_bytes().last()? {
        b'k' => (&value[..value.len() - 1], 1 << 10),
        b'm' => (&value[..value.len() - 1], 1 << 20),
        b'g' => (&value[..value.len() - 1], 1 << 30),
        _ => (value.as_str(), 1),
    };
    let (sign, digits) = match number.as_bytes().first()? {
        b'-' => (-1, &number[1..]),
        b'+' => (1, &number[1..]),
        _ => (1, number),
    };
    let (digits, radix) = if let Some(hex) = digits.strip_prefix("0x") {
        (hex, 16)
    } else if digits.len() > 1 && digits.starts_with('0') {
        (digits, 8)
    } else {
        (digits, 10)
    };
    // `from_str_radix` would accept a second sign.
    if !digits.starts_with(|first: char| first.is_ascii_hexdigit()) {
        return None;
    }
    let magnitude = i64::from_str_radix(digits, radix).ok()?;
    i32::try_from(magnitude.checked_mul(sign * unit)?).ok()
}

/// Whether a config entry turns a boolean on. A key without a value does.
fn git_bool_config_enabled(value: Option<&str>) -> bool {
    value.is_none_or(|value| parse_git_bool(value.trim()) == Some(true))
}

/// `core.fsmonitor` is a boolean or the path of a hook.
fn git_fsmonitor_config_enabled(value: Option<&str>) -> bool {
    value.is_none_or(|value| parse_git_bool(value.trim()) != Some(false))
}

fn uses_sha256(cwd: &Path) -> bool {
    run_git_command(cwd, &["rev-parse", "--show-object-format"])
        .is_ok_and(|format| format.trim() == "sha256")
}

fn uses_reftable(cwd: &Path) -> bool {
    run_git_command(cwd, &["config", "--get", "extensions.refStorage"])
        .ok()
        .map(|v| v.trim().eq_ignore_ascii_case("reftable"))
        .unwrap_or(false)
}

fn uses_split_index(cwd: &Path) -> bool {
    cli::is_git_config_true(cwd, "core.splitIndex")
}

impl VcsBackend for GitBackend {
    fn info(&self) -> &VcsInfo {
        match self {
            Self::Libgit2(backend) => backend.info(),
            Self::Cli(backend) => backend.info(),
        }
    }

    fn remote_url(&self, name: &str) -> Result<String> {
        remote_url(&self.info().root_path, name)
    }

    fn startup_warnings(&self) -> Vec<String> {
        match self {
            Self::Libgit2(backend) => backend.startup_warnings(),
            Self::Cli(backend) => backend.startup_warnings(),
        }
    }

    fn working_copy_model(&self) -> WorkingCopyModel {
        match self {
            Self::Libgit2(backend) => backend.working_copy_model(),
            Self::Cli(backend) => backend.working_copy_model(),
        }
    }

    fn supports_revision_drafts(&self) -> bool {
        match self {
            Self::Libgit2(backend) => backend.supports_revision_drafts(),
            Self::Cli(backend) => backend.supports_revision_drafts(),
        }
    }

    fn list_tracked_paths(&self, cwd: &Path) -> Result<Vec<PathBuf>> {
        match self {
            Self::Libgit2(backend) => backend.list_tracked_paths(cwd),
            Self::Cli(backend) => backend.list_tracked_paths(cwd),
        }
    }

    fn short_head_id(&self) -> String {
        match self {
            Self::Libgit2(backend) => backend.short_head_id(),
            Self::Cli(backend) => backend.short_head_id(),
        }
    }

    fn resolve_revision_draft_paths(&self, paths: &[String]) -> Result<Vec<PathBuf>> {
        match self {
            Self::Libgit2(backend) => backend.resolve_revision_draft_paths(paths),
            Self::Cli(backend) => backend.resolve_revision_draft_paths(paths),
        }
    }

    fn load_revision_draft_diff(
        &self,
        paths: &[PathBuf],
        highlighter: &SyntaxHighlighter,
    ) -> Result<Vec<DiffFile>> {
        match self {
            Self::Libgit2(backend) => backend.load_revision_draft_diff(paths, highlighter),
            Self::Cli(backend) => backend.load_revision_draft_diff(paths, highlighter),
        }
    }

    fn supports_sparse_checkout(&self) -> bool {
        match self {
            Self::Libgit2(backend) => backend.supports_sparse_checkout(),
            Self::Cli(backend) => backend.supports_sparse_checkout(),
        }
    }

    fn get_working_tree_diff(&self, highlighter: &SyntaxHighlighter) -> Result<Vec<DiffFile>> {
        match self {
            Self::Libgit2(backend) => backend.get_working_tree_diff(highlighter),
            Self::Cli(backend) => backend.get_working_tree_diff(highlighter),
        }
    }

    fn get_staged_diff(&self, highlighter: &SyntaxHighlighter) -> Result<Vec<DiffFile>> {
        match self {
            Self::Libgit2(backend) => backend.get_staged_diff(highlighter),
            Self::Cli(backend) => backend.get_staged_diff(highlighter),
        }
    }

    fn get_unstaged_diff(&self, highlighter: &SyntaxHighlighter) -> Result<Vec<DiffFile>> {
        match self {
            Self::Libgit2(backend) => backend.get_unstaged_diff(highlighter),
            Self::Cli(backend) => backend.get_unstaged_diff(highlighter),
        }
    }

    fn get_change_status(&self) -> Result<VcsChangeStatus> {
        match self {
            Self::Libgit2(backend) => backend.get_change_status(),
            Self::Cli(backend) => backend.get_change_status(),
        }
    }

    fn list_changed_paths(&self, kind: ChangeKind) -> Result<Vec<PathBuf>> {
        match self {
            Self::Libgit2(backend) => backend.list_changed_paths(kind),
            Self::Cli(backend) => backend.list_changed_paths(kind),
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
        match self {
            Self::Libgit2(backend) => backend.fetch_context_lines(
                file_path,
                file_status,
                ref_commit,
                start_line,
                end_line,
            ),
            Self::Cli(backend) => backend.fetch_context_lines(
                file_path,
                file_status,
                ref_commit,
                start_line,
                end_line,
            ),
        }
    }

    fn file_line_count(
        &self,
        file_path: &Path,
        file_status: FileStatus,
        ref_commit: Option<&str>,
    ) -> Result<u32> {
        match self {
            Self::Libgit2(backend) => backend.file_line_count(file_path, file_status, ref_commit),
            Self::Cli(backend) => backend.file_line_count(file_path, file_status, ref_commit),
        }
    }

    fn get_recent_commits(&self, offset: usize, limit: usize) -> Result<Vec<CommitInfo>> {
        match self {
            Self::Libgit2(backend) => backend.get_recent_commits(offset, limit),
            Self::Cli(backend) => backend.get_recent_commits(offset, limit),
        }
    }

    fn resolve_revision_range(&self, revisions: &str) -> Result<ResolvedRevisionRange<'static>> {
        match self {
            Self::Libgit2(backend) => backend.resolve_revision_range(revisions),
            Self::Cli(backend) => backend.resolve_revision_range(revisions),
        }
    }

    fn get_commit_range_diff(
        &self,
        revision_range: &ResolvedRevisionRange<'_>,
        highlighter: &SyntaxHighlighter,
    ) -> Result<Vec<DiffFile>> {
        match self {
            Self::Libgit2(backend) => backend.get_commit_range_diff(revision_range, highlighter),
            Self::Cli(backend) => backend.get_commit_range_diff(revision_range, highlighter),
        }
    }

    fn get_commits_info(&self, ids: &[String]) -> Result<Vec<CommitInfo>> {
        match self {
            Self::Libgit2(backend) => backend.get_commits_info(ids),
            Self::Cli(backend) => backend.get_commits_info(ids),
        }
    }

    fn get_working_tree_with_commits_diff(
        &self,
        commit_ids: &[String],
        highlighter: &SyntaxHighlighter,
    ) -> Result<Vec<DiffFile>> {
        match self {
            Self::Libgit2(backend) => {
                backend.get_working_tree_with_commits_diff(commit_ids, highlighter)
            }
            Self::Cli(backend) => {
                backend.get_working_tree_with_commits_diff(commit_ids, highlighter)
            }
        }
    }

    fn get_working_tree_with_range_diff(
        &self,
        revision_range: &ResolvedRevisionRange<'_>,
        highlighter: &SyntaxHighlighter,
    ) -> Result<Vec<DiffFile>> {
        match self {
            Self::Libgit2(backend) => {
                backend.get_working_tree_with_range_diff(revision_range, highlighter)
            }
            Self::Cli(backend) => {
                backend.get_working_tree_with_range_diff(revision_range, highlighter)
            }
        }
    }

    fn stage_file(&self, path: &Path) -> Result<()> {
        match self {
            Self::Libgit2(backend) => backend.stage_file(path),
            Self::Cli(backend) => backend.stage_file(path),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::forge::{resolve_remote_repository, traits::ForgeRepository};
    use crate::vcs::DiffWhitespaceMode;
    use git2::Repository;
    use std::fs;
    use tempfile::tempdir;

    fn init_repo_with_origin(url: &str) -> tempfile::TempDir {
        let dir = tempdir().unwrap();
        let repo = Repository::init(dir.path()).unwrap();
        repo.remote("origin", url).unwrap();
        dir
    }

    #[test]
    fn resolves_named_remote_fetch_url_from_subdirectory() {
        let dir = init_repo_with_origin("https://github.com/owner/repo");
        let repo = Repository::open(dir.path()).unwrap();
        repo.remote("staging-upstream", "git@github.com:org/repo-staging.git")
            .unwrap();
        repo.remote_set_pushurl(
            "staging-upstream",
            Some("https://github.com/contributor/repo-staging.git"),
        )
        .unwrap();
        let nested = dir.path().join("nested");
        std::fs::create_dir(&nested).unwrap();

        for preference in [GitBackendPreference::Libgit2, GitBackendPreference::Cli] {
            let backend =
                GitBackend::discover_from(&nested, preference, VcsDiffOptions::default()).unwrap();
            assert_eq!(
                resolve_remote_repository(&backend, "staging-upstream").unwrap(),
                ForgeRepository::github("github.com", "org", "repo-staging")
            );
        }
    }

    #[test]
    fn resolves_remote_url_rewrites_without_using_push_rewrites() {
        let dir = init_repo_with_origin("https://github.com/owner/repo");
        let repo = Repository::open(dir.path()).unwrap();
        repo.remote("staging", "tuicr-test:group/repo.git").unwrap();
        let mut config = repo.config().unwrap();
        config
            .set_str("url.https://gitlab.com/.insteadOf", "tuicr-test:")
            .unwrap();
        config
            .set_str("url.https://github.com/.pushInsteadOf", "tuicr-test:")
            .unwrap();
        let backend = GitBackend::discover_from(
            dir.path(),
            GitBackendPreference::Libgit2,
            VcsDiffOptions::default(),
        )
        .unwrap();

        assert_eq!(
            resolve_remote_repository(&backend, "staging").unwrap(),
            ForgeRepository::gitlab("gitlab.com", "group", "repo")
        );
    }

    #[test]
    fn rejects_unusable_named_remotes_instead_of_falling_back_to_origin() {
        let dir = init_repo_with_origin("https://github.com/owner/repo");
        let repo = Repository::open(dir.path()).unwrap();
        repo.remote("invalid", "not-a-url").unwrap();
        let backend = GitBackend::discover_from(
            dir.path(),
            GitBackendPreference::Libgit2,
            VcsDiffOptions::default(),
        )
        .unwrap();
        for name in ["missing", "invalid", "--all"] {
            assert!(matches!(
                resolve_remote_repository(&backend, name),
                Err(TuicrError::Forge(_))
            ));
        }
    }

    #[test]
    fn derives_git_repo_mode_from_config() {
        assert_eq!(GitRepoMode::from_config(""), GitRepoMode::Standard);
        assert_eq!(
            GitRepoMode::from_config("core.sparsecheckout true\n"),
            GitRepoMode::SparseCheckout
        );
        assert_eq!(
            GitRepoMode::from_config("core.sparsecheckout true\nindex.sparse true\n"),
            GitRepoMode::SparseIndex
        );
    }

    #[test]
    fn reads_config_booleans_like_git() {
        for enabled in [
            None,
            Some("true"),
            Some("True"),
            Some("YES"),
            Some("on"),
            Some("2"),
            Some("-1"),
            Some("+1"),
            Some("0x2"),
            Some("0X1F"),
            Some("010"),
            Some("1k"),
            Some("1M"),
            Some("1g"),
        ] {
            assert!(git_bool_config_enabled(enabled), "{enabled:?}");
        }
        // the last row is what Git rejects: words, bad digits, out of range
        for disabled in [
            "", "false", "No", "OFF", "0", "0x0", "0k", "-0", "00", //
            "keep", "k", "0x", "08", "1 k", "--1", "1kk", "2g", "é",
        ] {
            assert!(!git_bool_config_enabled(Some(disabled)), "{disabled:?}");
        }
        assert_eq!(
            GitRepoMode::from_config("core.sparsecheckout True\n"),
            GitRepoMode::SparseCheckout
        );
        assert_eq!(
            GitRepoMode::from_config("core.sparsecheckout\nindex.sparse\n"),
            GitRepoMode::SparseIndex
        );
    }

    #[test]
    fn routes_split_index_repo_to_cli_for_any_spelling_of_true() {
        for line in ["splitIndex", "splitIndex = TRUE"] {
            let temp_dir = tempdir().expect("failed to create temp dir");
            let root = temp_dir.path();
            setup_standard_repo(root);
            let config = root.join(".git/config");
            let text = fs::read_to_string(&config).unwrap();
            fs::write(&config, format!("{text}[core]\n\t{line}\n")).unwrap();

            for env_changes_config in [false, true] {
                let backend = GitBackend::discover_with(
                    root,
                    GitBackendPreference::Libgit2,
                    VcsDiffOptions::default(),
                    env_changes_config,
                )
                .expect("failed to discover backend");
                assert!(
                    matches!(backend, GitBackend::Cli(_)),
                    "`{line}`, env_changes_config: {env_changes_config}"
                );
            }
        }
    }

    #[test]
    fn derives_backend_preference_from_config() {
        assert_eq!(
            GitBackendPreference::from_config(None),
            GitBackendPreference::Libgit2
        );
        assert_eq!(
            GitBackendPreference::from_config(Some("libgit2")),
            GitBackendPreference::Libgit2
        );
        assert_eq!(
            GitBackendPreference::from_config(Some("cli")),
            GitBackendPreference::Cli
        );
    }

    #[test]
    fn default_preference_routes_sparse_index_repo_to_cli_with_warning() {
        let temp_dir = tempdir().expect("failed to create temp dir");
        let root = temp_dir.path();
        setup_standard_repo(root);
        run_git_command(
            root,
            &["sparse-checkout", "init", "--cone", "--sparse-index"],
        )
        .expect("failed to enable sparse checkout");
        run_git_command(root, &["sparse-checkout", "set", "src"])
            .expect("failed to set sparse checkout paths");

        let backend = GitBackend::discover_from(
            root,
            GitBackendPreference::Libgit2,
            VcsDiffOptions::default(),
        )
        .expect("failed to discover backend");

        match backend {
            GitBackend::Cli(backend) => {
                assert!(backend.supports_sparse_checkout());
                assert_eq!(
                    backend.startup_warnings().first().map(String::as_str),
                    Some("Sparse checkout detected; using Git CLI backend.")
                );
            }
            GitBackend::Libgit2(_) => panic!("sparse-index repo should use Git CLI backend"),
        }
    }

    #[test]
    fn should_report_a_staging_index_and_drafts_for_both_git_backends() {
        let temp_dir = tempdir().expect("failed to create temp dir");
        let root = temp_dir.path();
        setup_standard_repo(root);

        for preference in [GitBackendPreference::Libgit2, GitBackendPreference::Cli] {
            let backend = GitBackend::discover_from(root, preference, VcsDiffOptions::default())
                .expect("failed to discover backend");
            assert_eq!(
                backend.working_copy_model(),
                WorkingCopyModel::StagingIndex,
                "{preference:?}"
            );
            assert!(backend.supports_revision_drafts(), "{preference:?}");
            let (model, drafts) = match (preference, &backend) {
                (GitBackendPreference::Libgit2, GitBackend::Libgit2(inner)) => {
                    (inner.working_copy_model(), inner.supports_revision_drafts())
                }
                (GitBackendPreference::Cli, GitBackend::Cli(inner)) => {
                    (inner.working_copy_model(), inner.supports_revision_drafts())
                }
                _ => panic!("unexpected backend variant for {preference:?}"),
            };
            assert_eq!(model, WorkingCopyModel::StagingIndex, "{preference:?}");
            assert!(drafts, "{preference:?}");
        }
    }

    #[test]
    fn should_resolve_and_load_revision_drafts_for_both_git_backends() {
        let temp_dir = tempdir().expect("failed to create temp dir");
        let root = temp_dir.path();
        setup_standard_repo(root);
        fs::write(root.join("notes.md"), "draft text\n").expect("failed to write draft");
        let draft = root.join("notes.md").to_str().unwrap().to_owned();
        let tracked = root.join("src/file.txt");
        let highlighter = SyntaxHighlighter::default();

        for preference in [GitBackendPreference::Libgit2, GitBackendPreference::Cli] {
            let backend = GitBackend::discover_from(root, preference, VcsDiffOptions::default())
                .expect("failed to discover backend");
            assert!(
                matches!(
                    (preference, &backend),
                    (GitBackendPreference::Libgit2, GitBackend::Libgit2(_))
                        | (GitBackendPreference::Cli, GitBackend::Cli(_))
                ),
                "unexpected backend variant for {preference:?}"
            );

            let paths = backend
                .resolve_revision_draft_paths(&[draft.clone(), draft.clone()])
                .expect("failed to resolve drafts");
            assert_eq!(paths, [PathBuf::from("notes.md")], "{preference:?}");

            let files = backend
                .load_revision_draft_diff(&paths, &highlighter)
                .expect("failed to load drafts");
            assert_eq!(files.len(), 1, "{preference:?}");
            assert_eq!(files[0].display_path(), &paths[0], "{preference:?}");
            assert_eq!(files[0].status, FileStatus::Added, "{preference:?}");
            assert_eq!(files[0].hunks[0].lines[0].content, "draft text");

            let err = backend
                .load_revision_draft_diff(&[PathBuf::from("src/file.txt")], &highlighter)
                .expect_err("a tracked file is not a draft");
            assert!(
                err.to_string().contains("expected an untracked file"),
                "{preference:?}: {err}"
            );
            assert!(
                backend
                    .resolve_revision_draft_paths(&[tracked.to_str().unwrap().to_owned()])
                    .is_ok(),
                "{preference:?}: resolve validates location only"
            );
        }
    }

    #[test]
    fn default_preference_keeps_standard_repo_on_libgit2() {
        let temp_dir = tempdir().expect("failed to create temp dir");
        let root = temp_dir.path();
        setup_standard_repo(root);

        let backend = GitBackend::discover_from(
            root,
            GitBackendPreference::Libgit2,
            VcsDiffOptions::default(),
        )
        .expect("failed to discover backend");

        match backend {
            GitBackend::Libgit2(backend) => assert!(!backend.supports_sparse_checkout()),
            GitBackend::Cli(_) => panic!("standard repo should use libgit2 by default"),
        }
    }

    fn reset_git_launches() {
        GIT_LAUNCHES.with(|count| count.set(0));
    }

    fn git_launches() -> usize {
        GIT_LAUNCHES.with(|count| count.get())
    }

    /// Startup must not launch `git` for an ordinary repository, because each
    /// launch costs about 17 ms.
    #[test]
    fn should_not_launch_git_when_detecting_an_ordinary_repository() {
        let temp_dir = tempdir().expect("failed to create temp dir");
        setup_standard_repo(temp_dir.path());
        reset_git_launches();

        let backend = GitBackend::discover_with(
            temp_dir.path(),
            GitBackendPreference::Libgit2,
            VcsDiffOptions::default(),
            false,
        )
        .expect("failed to discover backend");

        assert!(matches!(backend, GitBackend::Libgit2(_)));
        assert_eq!(git_launches(), 0);
    }

    /// libgit2 ignores config from environment variables, so `git` must answer.
    #[test]
    fn should_ask_git_when_the_environment_changes_config() {
        let temp_dir = tempdir().expect("failed to create temp dir");
        setup_standard_repo(temp_dir.path());
        reset_git_launches();

        GitBackend::discover_with(
            temp_dir.path(),
            GitBackendPreference::Libgit2,
            VcsDiffOptions::default(),
            true,
        )
        .expect("failed to discover backend");

        assert!(git_launches() > 0);
    }

    #[test]
    fn should_detect_environment_variables_that_change_git_config() {
        for name in [
            "GIT_CONFIG_COUNT",
            "GIT_CONFIG_PARAMETERS",
            "GIT_CONFIG_GLOBAL",
            "GIT_DIR",
        ] {
            assert!(
                env_changes_git_config(std::iter::once(name.into())),
                "{name}"
            );
        }
        assert!(!env_changes_git_config(std::iter::once(
            "GIT_AUTHOR_NAME".into()
        )));
    }

    /// A linked worktree keeps these settings in `config.worktree`, which the main
    /// repository config does not contain.
    #[test]
    fn should_choose_cli_backend_for_sparse_checkout_in_worktree_config() {
        let temp_dir = tempdir().expect("failed to create temp dir");
        let main = temp_dir.path().join("main");
        std::fs::create_dir(&main).expect("failed to create main");
        setup_standard_repo(&main);
        run_git_command(&main, &["commit", "--allow-empty", "-m", "root"])
            .expect("failed to commit");
        let linked = temp_dir.path().join("linked");
        run_git_command(
            &main,
            &[
                "worktree",
                "add",
                linked.to_str().expect("utf-8 path"),
                "-b",
                "linked",
            ],
        )
        .expect("failed to add worktree");
        run_git_command(&main, &["config", "extensions.worktreeConfig", "true"])
            .expect("failed to enable worktree config");
        run_git_command(
            &linked,
            &["config", "--worktree", "core.sparseCheckout", "true"],
        )
        .expect("failed to set sparse checkout");

        let backend = GitBackend::discover_with(
            &linked,
            GitBackendPreference::Libgit2,
            VcsDiffOptions::default(),
            false,
        )
        .expect("failed to discover backend");

        assert!(matches!(backend, GitBackend::Cli(_)));
    }

    #[test]
    fn default_preference_routes_reftable_repo_to_cli() {
        let temp_dir = tempdir().expect("failed to create temp dir");
        let root = temp_dir.path();
        setup_standard_repo(root);
        run_git_command(root, &["config", "core.repositoryFormatVersion", "1"])
            .expect("failed to set repositoryFormatVersion");
        run_git_command(root, &["config", "extensions.refStorage", "reftable"])
            .expect("failed to set reftable extension");

        let backend = GitBackend::discover_from(
            root,
            GitBackendPreference::Libgit2,
            VcsDiffOptions::default(),
        )
        .expect("reftable repo should open via CLI fallback");

        assert!(
            matches!(backend, GitBackend::Cli(_)),
            "reftable repo should use Git CLI backend, not libgit2"
        );
    }

    #[test]
    fn default_preference_routes_split_index_repo_to_cli() {
        let temp_dir = tempdir().expect("failed to create temp dir");
        let root = temp_dir.path();
        setup_standard_repo(root);
        run_git_command(root, &["config", "core.splitIndex", "true"])
            .expect("failed to set splitIndex");

        let backend: GitBackend = GitBackend::discover_from(
            root,
            GitBackendPreference::Libgit2,
            VcsDiffOptions::default(),
        )
        .expect("split-index repo should open via CLI fallback");

        assert!(
            matches!(backend, GitBackend::Cli(_)),
            "split-index repo should use Git CLI backend, not libgit2"
        );
    }

    fn setup_object_format_repo(format: &str) -> tempfile::TempDir {
        let dir = tempdir().unwrap();
        run_git_command(dir.path(), &["init", &format!("--object-format={format}")]).unwrap();
        setup_standard_repo(dir.path());
        dir
    }

    #[test]
    fn sha256_default_discovery_from_root_and_subdirectory_uses_cli() {
        let dir = setup_object_format_repo("sha256");
        for path in [dir.path().to_path_buf(), dir.path().join("src")] {
            let backend = GitBackend::discover_from(
                &path,
                GitBackendPreference::Libgit2,
                VcsDiffOptions::default(),
            )
            .expect("SHA-256 repositories should open via the Git CLI");
            assert!(matches!(backend, GitBackend::Cli(_)));
            assert_eq!(backend.get_recent_commits(0, 10).unwrap()[0].id.len(), 64);
        }
    }

    fn assert_root_diff_for_object_formats(target: &str) {
        for format in ["sha1", "sha256"] {
            let dir = setup_object_format_repo(format);
            let backend = GitBackend::discover_from(
                dir.path(),
                GitBackendPreference::Cli,
                VcsDiffOptions::default(),
            )
            .unwrap();
            let highlighter = SyntaxHighlighter::default();
            let explicit = backend.resolve_revision_range("HEAD").unwrap();
            let files = match target {
                "explicit" => backend.get_commit_range_diff(&explicit, &highlighter),
                "list" => backend.get_commit_range_diff(
                    &ResolvedRevisionRange::from_owned_commit_ids(
                        explicit.commit_ids.to_vec(),
                        super::super::traits::RevisionDiffTarget::CommitList,
                    ),
                    &highlighter,
                ),
                "worktree" => {
                    backend.get_working_tree_with_commits_diff(&explicit.commit_ids, &highlighter)
                }
                _ => unreachable!(),
            }
            .unwrap_or_else(|error| panic!("{format} {target} root diff failed: {error}"));
            assert_eq!(files.len(), 1);
            assert_eq!(files[0].new_path, Some(PathBuf::from("src/file.txt")));
            assert_eq!(files[0].status, FileStatus::Added);
            assert!(
                files[0]
                    .hunks
                    .iter()
                    .flat_map(|h| &h.lines)
                    .any(|l| l.content.contains("one"))
            );
        }
    }

    #[test]
    fn sha256_ranges_worktree_changes_and_context_keep_full_commit_ids() {
        let dir = setup_object_format_repo("sha256");
        let root = dir.path();
        let first = run_git_command(root, &["rev-parse", "HEAD"])
            .unwrap()
            .trim()
            .to_string();
        fs::write(root.join("src/file.txt"), "one\ntwo\n").unwrap();
        run_git_command(root, &["add", "."]).unwrap();
        run_git_command(root, &["commit", "-m", "second"]).unwrap();
        let second = run_git_command(root, &["rev-parse", "HEAD"])
            .unwrap()
            .trim()
            .to_string();
        let backend = GitBackend::discover_from(
            root,
            GitBackendPreference::Libgit2,
            VcsDiffOptions::default(),
        )
        .unwrap();
        let highlighter = SyntaxHighlighter::default();
        let range = backend
            .resolve_revision_range(&format!("{first}..{second}"))
            .unwrap();
        assert_eq!(range.commit_ids.as_ref(), std::slice::from_ref(&second));
        assert_eq!(
            backend
                .get_commits_info(&[first.clone(), second.clone()])
                .unwrap()
                .len(),
            2
        );
        let files = backend.get_commit_range_diff(&range, &highlighter).unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].status, FileStatus::Modified);
        let context = backend
            .fetch_context_lines(
                Path::new("src/file.txt"),
                FileStatus::Modified,
                Some(&second),
                1,
                2,
            )
            .unwrap();
        assert_eq!(context.len(), 2);
        assert!(context[1].content.contains("two"));
        fs::write(root.join("src/file.txt"), "one\ntwo\nstaged\n").unwrap();
        run_git_command(root, &["add", "."]).unwrap();
        fs::write(root.join("src/file.txt"), "one\ntwo\nstaged\nunstaged\n").unwrap();
        assert_eq!(backend.get_staged_diff(&highlighter).unwrap().len(), 1);
        assert_eq!(backend.get_unstaged_diff(&highlighter).unwrap().len(), 1);
        assert_eq!(
            backend.get_working_tree_diff(&highlighter).unwrap().len(),
            1
        );
        assert_eq!(
            run_git_command(root, &["rev-parse", "HEAD"])
                .unwrap()
                .trim(),
            second
        );
    }

    #[test]
    fn sha256_root_commit_explicit_diff() {
        assert_root_diff_for_object_formats("explicit");
    }

    #[test]
    fn sha256_root_commit_list_diff() {
        assert_root_diff_for_object_formats("list");
    }

    #[test]
    fn sha256_root_commit_with_worktree_diff() {
        assert_root_diff_for_object_formats("worktree");
    }

    #[test]
    fn default_diff_options_keep_normal_whitespace_and_untracked_files() {
        assert_eq!(
            VcsDiffOptions::default(),
            VcsDiffOptions {
                whitespace_mode: DiffWhitespaceMode::Normal,
                include_untracked: true,
            }
        );
        let dir = tempdir().unwrap();
        let root = dir.path();
        setup_standard_repo(root);
        fs::write(root.join("untracked.txt"), "untracked\n").unwrap();
        let highlighter = SyntaxHighlighter::plain();
        for preference in [GitBackendPreference::Libgit2, GitBackendPreference::Cli] {
            let backend =
                GitBackend::discover_from(root, preference, VcsDiffOptions::default()).unwrap();
            let files = backend.get_unstaged_diff(&highlighter).unwrap();
            assert!(
                files
                    .iter()
                    .any(|file| file.display_path() == Path::new("untracked.txt")),
                "{preference:?}"
            );
        }
    }

    #[test]
    fn untracked_option_matches_across_backends_and_worktree_views() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        setup_standard_repo(root);
        let head = run_git_command(root, &["rev-parse", "HEAD"])
            .unwrap()
            .trim()
            .to_string();
        fs::write(root.join("src/file.txt"), "tracked edit\n").unwrap();
        fs::write(root.join("untracked.txt"), "untracked\n").unwrap();
        fs::write(root.join("staged.txt"), "staged\n").unwrap();
        run_git_command(root, &["add", "staged.txt"]).unwrap();
        let highlighter = SyntaxHighlighter::plain();
        for preference in [GitBackendPreference::Libgit2, GitBackendPreference::Cli] {
            for include_untracked in [false, true] {
                let backend = GitBackend::discover_from(
                    root,
                    preference,
                    VcsDiffOptions {
                        include_untracked,
                        ..VcsDiffOptions::default()
                    },
                )
                .unwrap();
                for files in [
                    backend.get_unstaged_diff(&highlighter).unwrap(),
                    backend.get_working_tree_diff(&highlighter).unwrap(),
                    backend
                        .get_working_tree_with_commits_diff(
                            std::slice::from_ref(&head),
                            &highlighter,
                        )
                        .unwrap(),
                    backend
                        .get_working_tree_with_commits_diff(&[], &highlighter)
                        .unwrap(),
                ] {
                    assert!(
                        files
                            .iter()
                            .any(|file| file.display_path() == Path::new("src/file.txt"))
                    );
                    assert_eq!(
                        files
                            .iter()
                            .any(|file| file.display_path() == Path::new("untracked.txt")),
                        include_untracked,
                        "{preference:?}"
                    );
                }
                let paths = backend.list_changed_paths(ChangeKind::Unstaged).unwrap();
                assert_eq!(
                    paths.contains(&PathBuf::from("untracked.txt")),
                    include_untracked
                );
                assert_eq!(backend.get_staged_diff(&highlighter).unwrap().len(), 1);
                run_git_command(root, &["checkout", "--", "src/file.txt"]).unwrap();
                assert_eq!(
                    !backend
                        .list_changed_paths(ChangeKind::Unstaged)
                        .unwrap()
                        .is_empty(),
                    include_untracked
                );
                if preference == GitBackendPreference::Cli {
                    assert_eq!(
                        backend.get_change_status().unwrap().unstaged,
                        include_untracked
                    );
                }
                fs::write(root.join("src/file.txt"), "tracked edit\n").unwrap();
            }
        }
    }

    /// Discover `cwd` as the requested Git variant, asserting the variant so
    /// the `--all-files` tests below cover libgit2 and the CLI explicitly.
    fn discover_variant(cwd: &Path, preference: GitBackendPreference) -> GitBackend {
        let backend = GitBackend::discover_with(cwd, preference, VcsDiffOptions::default(), false)
            .expect("failed to discover backend");
        match preference {
            GitBackendPreference::Libgit2 => assert!(matches!(backend, GitBackend::Libgit2(_))),
            GitBackendPreference::Cli => assert!(matches!(backend, GitBackend::Cli(_))),
        }
        backend
    }

    /// `--all-files` lists tracked files only, scoped to the launch
    /// directory, as sorted absolute paths: the exact `git ls-files` set.
    #[test]
    fn should_list_tracked_paths_under_cwd_with_libgit2_and_cli_backends() {
        let temp_dir = tempdir().expect("failed to create temp dir");
        let root = temp_dir.path().canonicalize().expect("canonical root");
        setup_standard_repo(&root);
        fs::write(root.join("README.md"), "readme\n").expect("failed to write readme");
        fs::write(root.join("src/a.txt"), "a\n").expect("failed to write a.txt");
        run_git_command(&root, &["add", "README.md", "src/a.txt"]).expect("failed to add");
        run_git_command(&root, &["commit", "-m", "more"]).expect("failed to commit");
        fs::write(root.join("untracked.txt"), "u\n").expect("failed to write untracked");
        fs::write(root.join("src/untracked.txt"), "u\n").expect("failed to write untracked");
        let src = root.join("src");

        for preference in [GitBackendPreference::Libgit2, GitBackendPreference::Cli] {
            let backend = discover_variant(&root, preference);
            assert_eq!(
                backend.list_tracked_paths(&root).expect("root listing"),
                vec![
                    root.join("README.md"),
                    root.join("src/a.txt"),
                    root.join("src/file.txt"),
                ],
                "{preference:?} from the root"
            );

            let backend = discover_variant(&src, preference);
            assert_eq!(
                backend
                    .list_tracked_paths(&src)
                    .expect("subdirectory listing"),
                vec![src.join("a.txt"), src.join("file.txt")],
                "{preference:?} from a subdirectory"
            );
            assert_eq!(
                backend
                    .list_tracked_paths(&src)
                    .expect("subdirectory listing"),
                tracked::collect_tracked_paths(&src).expect("git ls-files listing"),
                "{preference:?} matches the legacy helper"
            );
        }
    }

    /// The short id is `git rev-parse --short HEAD`, the same from any
    /// directory in the checkout.
    #[test]
    fn should_report_short_head_id_with_libgit2_and_cli_backends() {
        let temp_dir = tempdir().expect("failed to create temp dir");
        let root = temp_dir.path().canonicalize().expect("canonical root");
        setup_standard_repo(&root);
        let expected = run_git_command(&root, &["rev-parse", "--short", "HEAD"])
            .expect("failed to read short HEAD")
            .trim()
            .to_string();
        assert!(!expected.is_empty());

        for preference in [GitBackendPreference::Libgit2, GitBackendPreference::Cli] {
            for cwd in [root.clone(), root.join("src")] {
                let backend = discover_variant(&cwd, preference);
                assert_eq!(
                    backend.short_head_id(),
                    expected,
                    "{preference:?} in {cwd:?}"
                );
                assert_eq!(
                    backend.short_head_id(),
                    tracked::head_short_sha(&cwd),
                    "{preference:?} matches the legacy helper"
                );
            }
        }
    }

    /// Before the first commit, staged files are tracked and the head id is
    /// the `"none"` sentinel, so the session key stays well-formed.
    #[test]
    fn should_list_staged_paths_and_none_head_id_on_an_unborn_branch_with_both_backends() {
        let temp_dir = tempdir().expect("failed to create temp dir");
        let root = temp_dir.path().canonicalize().expect("canonical root");
        run_git_command(&root, &["init"]).expect("failed to init repo");
        fs::write(root.join("staged.txt"), "s\n").expect("failed to write file");
        run_git_command(&root, &["add", "staged.txt"]).expect("failed to add file");

        for preference in [GitBackendPreference::Libgit2, GitBackendPreference::Cli] {
            let backend = discover_variant(&root, preference);
            assert_eq!(
                backend.list_tracked_paths(&root).expect("listing"),
                vec![root.join("staged.txt")],
                "{preference:?}"
            );
            assert_eq!(backend.short_head_id(), "none", "{preference:?}");
        }
    }

    /// A tracked subdirectory with no tracked files keeps the `NoChanges`
    /// error, so startup reports "no changes" rather than "not a repository".
    #[test]
    fn should_report_no_changes_for_a_cwd_without_tracked_files_with_both_backends() {
        let temp_dir = tempdir().expect("failed to create temp dir");
        let root = temp_dir.path().canonicalize().expect("canonical root");
        setup_standard_repo(&root);
        let empty = root.join("empty");
        fs::create_dir(&empty).expect("failed to create dir");
        fs::write(empty.join("untracked.txt"), "u\n").expect("failed to write file");

        for preference in [GitBackendPreference::Libgit2, GitBackendPreference::Cli] {
            let backend = discover_variant(&empty, preference);
            assert!(
                matches!(
                    backend.list_tracked_paths(&empty),
                    Err(TuicrError::NoChanges)
                ),
                "{preference:?}"
            );
        }
    }

    fn setup_standard_repo(root: &Path) {
        fs::create_dir(root.join("src")).expect("failed to create src dir");
        fs::write(root.join("src/file.txt"), "one\n").expect("failed to write file");

        run_git_command(root, &["init"]).expect("failed to init repo");
        run_git_command(root, &["config", "user.name", "Tuicr Test"])
            .expect("failed to set user name");
        run_git_command(root, &["config", "user.email", "tuicr@example.com"])
            .expect("failed to set user email");
        run_git_command(root, &["add", "src/file.txt"]).expect("failed to add file");
        run_git_command(root, &["commit", "-m", "initial"]).expect("failed to commit");
    }
}
