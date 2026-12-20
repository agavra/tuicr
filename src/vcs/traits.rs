use chrono::{DateTime, Utc};
use std::borrow::Cow;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::error::{Result, TuicrError};
use crate::model::{DiffFile, DiffLine, FileStatus};
use crate::syntax::SyntaxHighlighter;

/// Extensions whose whitespace is ignored by the built-in auto table.
pub(crate) const AUTO_IGNORE_WHITESPACE_EXTENSIONS: &[&str] =
    &["json", "js", "jsx", "mjs", "cjs", "ts", "tsx", "rs"];

/// The error for `-r … --file` on a backend without revision drafts
/// ([`VcsBackend::supports_revision_drafts`] is `false`).
pub(crate) fn revision_drafts_unsupported() -> TuicrError {
    TuicrError::InvalidInput("--file with --revisions requires a Git checkout".into())
}

/// [`VcsBackend::short_head_id`] when there is no checked-out revision. Keeps
/// the `pristine:{head}:{path_hash}` session key well-formed in an empty repo.
pub(crate) const NO_HEAD_ID: &str = "none";

/// Information about the VCS type
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VcsType {
    Git,
    Mercurial,
    Jujutsu,
    File,
}

impl std::fmt::Display for VcsType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            VcsType::Git => write!(f, "git"),
            VcsType::Mercurial => write!(f, "hg"),
            VcsType::Jujutsu => write!(f, "jj"),
            VcsType::File => write!(f, "file"),
        }
    }
}

/// Repository information
#[derive(Debug, Clone)]
pub struct VcsInfo {
    pub root_path: PathBuf,
    pub head_commit: String,
    pub branch_name: Option<String>,
    /// VCS type - displayed in status bar header
    pub vcs_type: VcsType,
}

/// Per-extension ignore decisions used by [`DiffWhitespaceMode::Auto`].
///
/// Built-in ignored extensions are JSON/JavaScript/TypeScript/Rust. User
/// overrides replace the decision for an extension; they never invert a
/// separate boolean. Unknown extensions, extensionless files, Python, and
/// YAML compare whitespace normally unless overridden.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WhitespaceAutoPolicy {
    ignore_extensions: HashMap<String, bool>,
}

impl Default for WhitespaceAutoPolicy {
    fn default() -> Self {
        Self::builtin()
    }
}

impl WhitespaceAutoPolicy {
    pub fn builtin() -> Self {
        Self {
            ignore_extensions: AUTO_IGNORE_WHITESPACE_EXTENSIONS
                .iter()
                .map(|ext| ((*ext).to_string(), true))
                .collect(),
        }
    }

    pub fn with_overrides(overrides: impl IntoIterator<Item = (String, bool)>) -> Self {
        let mut policy = Self::builtin();
        for (ext, ignore) in overrides {
            policy.ignore_extensions.insert(ext, ignore);
        }
        policy
    }

    pub fn ignores_extension(&self, ext: &str) -> bool {
        self.ignore_extensions.get(ext).copied().unwrap_or(false)
    }

    pub fn ignores_diff_file(&self, file: &DiffFile) -> bool {
        comparison_extension(file.old_path.as_deref(), file.new_path.as_deref())
            .is_some_and(|ext| self.ignores_extension(&ext))
    }
}

/// Extension used to choose a whitespace comparison, matching `DiffFile`
/// display/syntax path precedence: destination for additions/renames/copies
/// and modified files, source for deletions. Non-UTF-8 and missing
/// extensions yield `None` (Normal comparison).
pub(crate) fn comparison_extension(
    old_path: Option<&Path>,
    new_path: Option<&Path>,
) -> Option<String> {
    let path = new_path.or(old_path)?;
    let ext = path.extension()?.to_str()?;
    if ext.is_empty() {
        return None;
    }
    Some(ext.to_ascii_lowercase())
}

/// Whitespace comparison policy used when a backend materializes diff hunks.
///
/// This is a local-diff setting,
/// not a review-session identity or forge option.
/// Cheap change probes intentionally ignore it so selectors can still show
/// staged/unstaged choices before the full diff is loaded.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum DiffWhitespaceMode {
    /// Compare whitespace normally.
    #[default]
    Normal,
    /// Ignore all whitespace while comparing lines.
    IgnoreAll,
    /// Choose Normal vs IgnoreAll per file from an owned extension table.
    Auto(WhitespaceAutoPolicy),
}

impl DiffWhitespaceMode {
    pub fn ignores_all(&self) -> bool {
        matches!(self, Self::IgnoreAll)
    }
}

/// Diff options a backend is opened with by `detect_vcs` and
/// `GitBackend::discover`.
///
/// The default compares whitespace normally and includes untracked files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VcsDiffOptions {
    pub whitespace_mode: DiffWhitespaceMode,
    /// Whether untracked files appear in Git unstaged and working-tree diffs.
    pub include_untracked: bool,
}

impl Default for VcsDiffOptions {
    fn default() -> Self {
        Self {
            whitespace_mode: DiffWhitespaceMode::Normal,
            include_untracked: true,
        }
    }
}

/// Commit information for commit selection UI
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitInfo {
    pub id: String,
    pub short_id: String,
    /// Optional branch label for this commit in commit selection UI.
    /// For Git this is populated for commits that are branch tips.
    pub branch_name: Option<String>,
    pub summary: String,
    pub body: Option<String>,
    pub author: String,
    pub time: DateTime<Utc>,
}

/// ResolvedRevisionRange is the VCS boundary's parsed form of a user-provided
/// revision expression.
///
/// It preserves the knowledge gained while resolving the expression so callers
/// do not need to keep passing the raw revision string through lower layers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedRevisionRange<'a> {
    /// Commit IDs selected by the expression, oldest first.
    pub commit_ids: Cow<'a, [String]>,

    /// Boundary to use when materializing the file diff for this range.
    pub diff_target: RevisionDiffTarget,
}

impl<'a> ResolvedRevisionRange<'a> {
    /// Build a range from borrowed commit IDs and a diff boundary.
    ///
    /// Selection and reload paths use this when application state already
    /// stores the selected commits and no clone is needed.
    pub fn from_commit_ids(commit_ids: &'a [String], diff_target: RevisionDiffTarget) -> Self {
        Self {
            commit_ids: Cow::Borrowed(commit_ids),
            diff_target,
        }
    }

    /// Build a range from owned commit IDs and a diff boundary.
    ///
    /// VCS adapters use this after resolving both the commit list and the
    /// old/new diff target that should be used to materialize the range.
    pub fn from_owned_commit_ids(commit_ids: Vec<String>, diff_target: RevisionDiffTarget) -> Self {
        Self {
            commit_ids: Cow::Owned(commit_ids),
            diff_target,
        }
    }
}

/// RevisionDiffTarget describes the old and new sides of a revision diff.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RevisionDiffTarget {
    /// Infer diff endpoints from the selected commit list.
    ///
    /// This is used when the user selected commits as commits,
    /// for example through the inline commit selector,
    /// reloading an active commit-range session,
    /// or a backend that only reports a resolved commit list.
    /// In this mode,
    /// backends infer the old side from the oldest selected commit.
    CommitList,

    /// Compare the resolved base revision to the resolved head revision.
    ///
    /// This is used when the user supplied a revision expression,
    /// for example `tuicr -r A..B`,
    /// `tuicr -r A...B`,
    /// or `tuicr -r REV`.
    /// In this mode,
    /// the parsed expression supplies the diff boundary directly.
    Explicit {
        /// Old side of the diff, or None for the empty tree.
        base: Option<String>,

        /// New side of the diff.
        head: String,
    },
}

/// Cheap repository change summary used by selection UIs before loading full diffs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VcsChangeStatus {
    pub staged: bool,
    pub unstaged: bool,
}

/// How a backend's uncommitted work is shaped, which decides the
/// working-tree rows the review target selector offers and how they behave.
///
/// Core reads this through [`VcsBackend::working_copy_model`] instead of
/// branching on [`VcsType`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkingCopyModel {
    /// Separate staged and unstaged sides (Git's index). Both rows are always
    /// shown, so the rows below them never shift, and picking an empty side
    /// opens an empty review that says so.
    StagingIndex,
    /// The working copy is itself a commit (Jujutsu's `@`), already listed
    /// among the commits. No staged/unstaged probe runs, so it never shows up
    /// a second time as "Unstaged changes".
    WorkingCopyCommit,
    /// One unstaged side with no index (Mercurial). Its row is shown only
    /// while it has changes.
    WorkingCopy,
    /// No live working copy behind the review: a fixed file set (`--file`,
    /// `--all-files`), a piped patch, or the PR-mode placeholder. There is no
    /// HEAD commit to name, and the diff-watch worker cannot reopen it with
    /// `detect_vcs`. Rows behave as in [`WorkingCopyModel::WorkingCopy`].
    Snapshot,
}

impl WorkingCopyModel {
    /// Which of the "Staged changes" and "Unstaged changes" rows a commit list
    /// carries, given the tree's real `status`. A staging index always carries
    /// both; every other model keeps a row only while its side has changes.
    pub fn worktree_rows(self, status: VcsChangeStatus) -> VcsChangeStatus {
        match self {
            Self::StagingIndex => VcsChangeStatus {
                staged: true,
                unstaged: true,
            },
            Self::WorkingCopyCommit | Self::WorkingCopy | Self::Snapshot => status,
        }
    }

    /// Whether picking a working-tree side with no changes opens an empty
    /// review rather than reporting "no changes". True exactly when the rows
    /// are always shown ([`WorkingCopyModel::StagingIndex`]).
    pub fn opens_empty_side(self) -> bool {
        matches!(self, Self::StagingIndex)
    }

    /// Whether the staged/unstaged probe applies. A working-copy commit is
    /// already a commit row; probing would duplicate it as "Unstaged changes".
    pub fn probes_change_status(self) -> bool {
        !matches!(self, Self::WorkingCopyCommit)
    }

    /// Whether `VcsInfo::head_commit` names a real commit. Snapshots store a
    /// synthetic session key there instead.
    pub fn has_head_commit(self) -> bool {
        !matches!(self, Self::Snapshot)
    }

    /// Whether the diff-watch worker can reopen this backend from the
    /// repository root to poll for changes.
    pub fn supports_diff_watch(self) -> bool {
        !matches!(self, Self::Snapshot)
    }
}

/// Which side of the working tree to enumerate for the cheap path probes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeKind {
    /// HEAD vs index — paths that would land in `get_staged_diff`.
    Staged,
    /// Index vs workdir, including untracked when enabled — paths that would land in
    /// `get_unstaged_diff`.
    Unstaged,
}

/// Trait for VCS backend implementations
pub trait VcsBackend: Send {
    /// Get repository information
    fn info(&self) -> &VcsInfo;

    /// Resolve a named remote's fetch/pull URL using this VCS's configuration.
    /// Missing remotes and unavailable URLs are errors, not fallback requests.
    fn remote_url(&self, _name: &str) -> Result<String> {
        Err(crate::error::TuicrError::UnsupportedOperation(
            "Named remotes not supported for this VCS".into(),
        ))
    }

    /// Non-fatal notices that should be shown after startup.
    fn startup_warnings(&self) -> Vec<String> {
        Vec::new()
    }

    /// Whether this concrete backend can operate on Git sparse-checkout repos.
    ///
    /// Non-Git VCS implementations keep the default `false`; Git backends
    /// override this based on the selected implementation.
    fn supports_sparse_checkout(&self) -> bool {
        false
    }

    /// How this backend's uncommitted work is shaped ([`WorkingCopyModel`]).
    ///
    /// Defaults to [`WorkingCopyModel::WorkingCopy`]: one unstaged side, row
    /// shown only with changes. Git, Jujutsu and the synthetic backends
    /// override it.
    fn working_copy_model(&self) -> WorkingCopyModel {
        WorkingCopyModel::WorkingCopy
    }

    /// Whether `-r … --file` drafts (uncommitted files layered on a revision
    /// range) are supported. Only Git implements them today.
    ///
    /// Startup checks this before resolving the revision range, so an
    /// unsupported backend reports [`revision_drafts_unsupported`] ahead of
    /// any revision or draft path error. Backends returning `true` must
    /// implement [`Self::resolve_revision_draft_paths`] and
    /// [`Self::load_revision_draft_diff`].
    fn supports_revision_drafts(&self) -> bool {
        false
    }

    /// Every tracked file under `cwd` for `--all-files` review, as sorted
    /// absolute paths. The list holds only files that exist on disk and are
    /// not symlinks. It is scoped to `cwd`, the launch directory, not the
    /// repository root. Only Git implements this today.
    ///
    /// Errors: [`TuicrError::NotARepository`] when the backend cannot list the
    /// tracked set, [`TuicrError::NoChanges`] when no tracked file remains, and
    /// [`TuicrError::UnsupportedOperation`] by default.
    fn list_tracked_paths(&self, _cwd: &Path) -> Result<Vec<PathBuf>> {
        Err(TuicrError::UnsupportedOperation(
            "--all-files not supported for this VCS".into(),
        ))
    }

    /// Short id of the checked-out revision, part of the `--all-files`
    /// session key. Returns `"none"` when there is no checked-out revision
    /// (for example an unborn branch) or the backend cannot tell.
    fn short_head_id(&self) -> String {
        NO_HEAD_ID.to_string()
    }

    /// Resolve `-r … --file` draft paths, given as typed on the command line
    /// (relative to the invocation directory), to deduplicated
    /// checkout-relative paths for diff rendering, session anchors and
    /// reloads. Rejects paths outside the checkout and non-regular files.
    fn resolve_revision_draft_paths(&self, _paths: &[String]) -> Result<Vec<PathBuf>> {
        Err(revision_drafts_unsupported())
    }

    /// Load the `-r … --file` drafts previously returned by
    /// [`Self::resolve_revision_draft_paths`] as added-file diffs, re-checking
    /// that each is still an untracked regular file inside the checkout.
    fn load_revision_draft_diff(
        &self,
        _paths: &[PathBuf],
        _highlighter: &SyntaxHighlighter,
    ) -> Result<Vec<DiffFile>> {
        Err(revision_drafts_unsupported())
    }

    /// Get the working tree diff (staged + unstaged changes)
    fn get_working_tree_diff(&self, highlighter: &SyntaxHighlighter) -> Result<Vec<DiffFile>>;

    /// Get the staged diff (index vs HEAD)
    fn get_staged_diff(&self, _highlighter: &SyntaxHighlighter) -> Result<Vec<DiffFile>> {
        Err(crate::error::TuicrError::UnsupportedOperation(
            "Staged diff not supported for this VCS".into(),
        ))
    }

    /// Get the unstaged diff (working tree vs index)
    fn get_unstaged_diff(&self, _highlighter: &SyntaxHighlighter) -> Result<Vec<DiffFile>> {
        Err(crate::error::TuicrError::UnsupportedOperation(
            "Unstaged diff not supported for this VCS".into(),
        ))
    }

    /// Get a cheap staged/unstaged summary without parsing or highlighting diffs.
    fn get_change_status(&self) -> Result<VcsChangeStatus> {
        Err(crate::error::TuicrError::UnsupportedOperation(
            "Change status not supported for this VCS".into(),
        ))
    }

    /// List the paths that would appear in the corresponding diff, without
    /// parsing hunks or highlighting. Used to verify `get_change_status`
    /// against `.gitignore`/`.tuicrignore` rules without paying the diff cost.
    fn list_changed_paths(&self, _kind: ChangeKind) -> Result<Vec<PathBuf>> {
        Err(crate::error::TuicrError::UnsupportedOperation(
            "Listing changed paths not supported for this VCS".into(),
        ))
    }

    /// Fetch context lines for gap expansion.
    /// When `ref_commit` is `Some`, reads from that commit; otherwise reads
    /// from the working tree (or VCS HEAD for deleted files).
    fn fetch_context_lines(
        &self,
        file_path: &Path,
        file_status: FileStatus,
        ref_commit: Option<&str>,
        start_line: u32,
        end_line: u32,
    ) -> Result<Vec<DiffLine>>;

    /// Get the total number of lines in a file.
    /// When `ref_commit` is `Some`, reads from that commit; otherwise reads
    /// from the working tree (or VCS HEAD for deleted files).
    fn file_line_count(
        &self,
        file_path: &Path,
        file_status: FileStatus,
        ref_commit: Option<&str>,
    ) -> Result<u32>;

    /// Get recent commits for commit selection UI.
    /// Returns empty vec if not supported (default).
    fn get_recent_commits(&self, _offset: usize, _limit: usize) -> Result<Vec<CommitInfo>> {
        Ok(Vec::new())
    }

    /// Resolve a revisions expression into the VCS boundary's parsed range.
    /// Returns error if not supported (default).
    fn resolve_revision_range(&self, _revisions: &str) -> Result<ResolvedRevisionRange<'static>> {
        Err(crate::error::TuicrError::UnsupportedOperation(
            "Revision range resolution not supported for this VCS".into(),
        ))
    }

    /// Get diff for a commit range.
    /// Returns error if not supported (default).
    fn get_commit_range_diff(
        &self,
        _revision_range: &ResolvedRevisionRange<'_>,
        _highlighter: &SyntaxHighlighter,
    ) -> Result<Vec<DiffFile>> {
        Err(crate::error::TuicrError::UnsupportedOperation(
            "Commit range diff not supported for this VCS".into(),
        ))
    }

    /// Get commit info for specific commit IDs (for inline commit selector).
    /// Returns CommitInfo for each ID, in the same order as the input.
    fn get_commits_info(&self, _ids: &[String]) -> Result<Vec<CommitInfo>> {
        Ok(Vec::new())
    }

    /// Get a combined diff from the parent of the oldest commit through to the working tree.
    /// This shows both committed and working tree changes in a single diff.
    /// Returns error if not supported (default).
    fn get_working_tree_with_commits_diff(
        &self,
        _commit_ids: &[String],
        _highlighter: &SyntaxHighlighter,
    ) -> Result<Vec<DiffFile>> {
        Err(crate::error::TuicrError::UnsupportedOperation(
            "Working tree + commits diff not supported for this VCS".into(),
        ))
    }

    /// Combined diff from the range's base through to the working tree. A range from a revision
    /// expression uses its own base, so `A...B` keeps its merge base across a merge. By default the
    /// base is the parent of the oldest commit.
    fn get_working_tree_with_range_diff(
        &self,
        revision_range: &ResolvedRevisionRange<'_>,
        highlighter: &SyntaxHighlighter,
    ) -> Result<Vec<DiffFile>> {
        self.get_working_tree_with_commits_diff(&revision_range.commit_ids, highlighter)
    }

    /// Stage a file (add to index).
    fn stage_file(&self, _path: &Path) -> Result<()> {
        Err(crate::error::TuicrError::UnsupportedOperation(
            "Staging not supported for this VCS".into(),
        ))
    }
}

/// Asserts that `backend` keeps the default `-r … --file` draft behaviour:
/// no support, and both draft entry points fail with
/// [`revision_drafts_unsupported`].
#[cfg(test)]
pub(crate) fn assert_revision_drafts_unsupported(backend: &dyn VcsBackend) {
    let expected = revision_drafts_unsupported().to_string();
    assert!(!backend.supports_revision_drafts());
    let err = backend
        .resolve_revision_draft_paths(&["notes.md".to_owned()])
        .unwrap_err();
    assert!(matches!(err, TuicrError::InvalidInput(_)), "{err:?}");
    assert_eq!(err.to_string(), expected);
    let err = backend
        .load_revision_draft_diff(&[PathBuf::from("notes.md")], &SyntaxHighlighter::default())
        .unwrap_err();
    assert!(matches!(err, TuicrError::InvalidInput(_)), "{err:?}");
    assert_eq!(err.to_string(), expected);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vcs_type_display_git() {
        assert_eq!(format!("{}", VcsType::Git), "git");
    }

    #[test]
    fn vcs_type_display_mercurial() {
        assert_eq!(format!("{}", VcsType::Mercurial), "hg");
    }

    #[test]
    fn vcs_type_display_jujutsu() {
        assert_eq!(format!("{}", VcsType::Jujutsu), "jj");
    }

    #[test]
    fn vcs_type_display_file() {
        assert_eq!(format!("{}", VcsType::File), "file");
    }

    #[test]
    fn should_widen_worktree_rows_only_for_a_staging_index() {
        let clean = VcsChangeStatus::default();
        let unstaged = VcsChangeStatus {
            staged: false,
            unstaged: true,
        };
        let both = VcsChangeStatus {
            staged: true,
            unstaged: true,
        };
        assert_eq!(WorkingCopyModel::StagingIndex.worktree_rows(clean), both);
        assert_eq!(WorkingCopyModel::StagingIndex.worktree_rows(unstaged), both);
        for model in [
            WorkingCopyModel::WorkingCopyCommit,
            WorkingCopyModel::WorkingCopy,
            WorkingCopyModel::Snapshot,
        ] {
            assert_eq!(model.worktree_rows(clean), clean, "{model:?}");
            assert_eq!(model.worktree_rows(unstaged), unstaged, "{model:?}");
        }
    }

    #[test]
    fn should_answer_each_capability_per_working_copy_model() {
        // (model, opens_empty_side, probes_change_status, has_head_commit, supports_diff_watch)
        let table = [
            (WorkingCopyModel::StagingIndex, true, true, true, true),
            (
                WorkingCopyModel::WorkingCopyCommit,
                false,
                false,
                true,
                true,
            ),
            (WorkingCopyModel::WorkingCopy, false, true, true, true),
            (WorkingCopyModel::Snapshot, false, true, false, false),
        ];
        for (model, empty_side, probes, head, watch) in table {
            assert_eq!(model.opens_empty_side(), empty_side, "{model:?}");
            assert_eq!(model.probes_change_status(), probes, "{model:?}");
            assert_eq!(model.has_head_commit(), head, "{model:?}");
            assert_eq!(model.supports_diff_watch(), watch, "{model:?}");
        }
    }
}
