use chrono::{DateTime, Utc};
use std::borrow::Cow;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::error::Result;
use crate::model::{DiffFile, DiffLine, FileStatus};
use crate::syntax::SyntaxHighlighter;

/// Extensions whose whitespace is ignored by the built-in auto table.
pub(crate) const AUTO_IGNORE_WHITESPACE_EXTENSIONS: &[&str] =
    &["json", "js", "jsx", "mjs", "cjs", "ts", "tsx", "rs"];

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

    /// Unstage a file: reset its index entry to HEAD, leaving the working tree
    /// untouched (like `git restore --staged`).
    fn unstage_file(&self, _path: &Path) -> Result<()> {
        Err(crate::error::TuicrError::UnsupportedOperation(
            "Unstaging not supported for this VCS".into(),
        ))
    }

    /// Unstage everything: reset the whole index to HEAD (like `git reset`).
    fn unstage_all(&self) -> Result<()> {
        Err(crate::error::TuicrError::UnsupportedOperation(
            "Unstaging not supported for this VCS".into(),
        ))
    }
    /// Stage or unstage the changes of one file that overlap `spans`.
    ///
    /// For [`HunkDirection::Stage`] the spans are worktree line numbers (the
    /// new side of a review that includes the worktree); for
    /// [`HunkDirection::Unstage`] they are HEAD line numbers (the old side
    /// of a staged or working-tree review). `old_path` is the pre-rename path
    /// of a renamed file.
    fn apply_hunks(
        &self,
        _path: &Path,
        _old_path: Option<&Path>,
        _spans: &[HunkSpan],
        _direction: HunkDirection,
    ) -> Result<HunkOutcome> {
        Err(crate::error::TuicrError::UnsupportedOperation(
            "Hunk staging not supported for this VCS".into(),
        ))
    }
}

/// Whether [`VcsBackend::apply_hunks`] adds changes to the index or takes
/// them out of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HunkDirection {
    Stage,
    Unstage,
}

/// A stretch of one side of a file, in 1-based line numbers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HunkSpan {
    /// Lines `first..=last`.
    Lines { first: u32, last: u32 },
    /// The gap right after line `n` (0 is the start of the file), where a
    /// hunk with no lines on this side sits.
    After(u32),
}

impl HunkSpan {
    /// Span of one side of an `@@ -start,count` header.
    pub fn from_header(start: u32, count: u32) -> Self {
        if count == 0 {
            Self::After(start)
        } else {
            Self::Lines {
                first: start,
                last: start + count - 1,
            }
        }
    }

    /// Whether the spans share a line, or a gap touches a line range.
    pub fn overlaps(&self, other: &HunkSpan) -> bool {
        match (*self, *other) {
            (Self::Lines { first: a, last: b }, Self::Lines { first: c, last: d }) => {
                a <= d && c <= b
            }
            (Self::Lines { first, last }, Self::After(gap))
            | (Self::After(gap), Self::Lines { first, last }) => {
                first.saturating_sub(1) <= gap && gap <= last
            }
            (Self::After(a), Self::After(b)) => a == b,
        }
    }
}

/// What [`VcsBackend::apply_hunks`] changed in the index.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HunkOutcome {
    /// This many line hunks were staged or unstaged.
    Hunks(usize),
    /// The change has no line hunks (new, deleted, binary or untracked
    /// file), so the whole file was staged or unstaged.
    WholeFile,
    /// No change overlapped the spans.
    Nothing,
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
}
