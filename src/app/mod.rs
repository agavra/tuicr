use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use chrono::Utc;
use ratatui::style::Color;

use crate::comment_vim::CommentVimEditor;
use crate::config::{CommentTypeConfig, ExportConfig, GeneratedConfig};
use crate::editor::{EditorLaunch, EditorTarget};
use crate::error::{Result, TuicrError};
pub use crate::forge::ForgeBackendOptions;
use crate::forge::context::{ContextProvider, ForgeContextProvider, VcsContextProvider};
use crate::forge::selector::PullRequestsTab;
use crate::forge::traits::{ForgeBackend, ForgeRepository};
use crate::model::review::{CommentLocation, FileReview};
use crate::model::{
    ClearScope, Comment, CommentType, DiffFile, DiffHunk, DiffLine, FileStatus, LineOrigin,
    LineRange, LineSide, ReviewSession, SessionDiffSource,
};
use crate::persistence::load_latest_session_for_context;
use crate::review_store::{AddCommentRequest, CommentTarget, add_comment_to_session};
use crate::syntax::SyntaxHighlighter;
use crate::theme::Theme;
use crate::update::UpdateInfo;
use crate::vcs::{
    ChangeKind, CommitInfo, DiffWhitespaceMode, FileBackend, GitBackendPreference, PrNoopVcs,
    ResolvedRevisionRange, RevisionDiffTarget, VcsBackend, VcsChangeStatus, VcsInfo,
    WorkingCopyModel, detect_vcs, eof_gap_after_hunk, first_new_line_after, first_old_line_after,
    gap_before_hunk, last_new_line_before, last_old_line_before, offset_after_hunk,
};
use crate::word_diff::ChangedRanges;
pub(crate) use clipboard::CopyStatus;
use nucleo_matcher::pattern::{Atom, AtomKind, CaseMatching, Normalization};
use nucleo_matcher::{Config, Matcher, Utf32Str};

const VISIBLE_COMMIT_COUNT: usize = 10;
const COMMIT_PAGE_SIZE: usize = 10;
pub const DEFAULT_REVIEW_WATCH_INTERVAL_MS: u64 = 1000;
const ACTIVE_SESSION_HEARTBEAT: Duration = Duration::from_secs(30);
pub const STAGED_SELECTION_ID: &str = "__tuicr_staged__";
pub const UNSTAGED_SELECTION_ID: &str = "__tuicr_unstaged__";
pub const GAP_EXPAND_BATCH: usize = 20;

fn char_slice(s: &str, lo_char: usize, hi_char: Option<usize>) -> &str {
    let mut indices = s.char_indices();
    let lo_byte = indices
        .by_ref()
        .nth(lo_char)
        .map(|(b, _)| b)
        .unwrap_or(s.len());
    let hi_byte = match hi_char {
        None => s.len(),
        Some(hi) if hi <= lo_char => return "",
        Some(hi) => indices
            .nth(hi - lo_char - 1)
            .map(|(b, _)| b)
            .unwrap_or(s.len()),
    };
    &s[lo_byte..hi_byte]
}

fn profile_diff_result(result: &Result<Vec<DiffFile>>) -> String {
    match result {
        Ok(files) => format!("files={}", files.len()),
        Err(e) => format!("error={e}"),
    }
}

fn profile_commit_result(result: &Result<Vec<CommitInfo>>) -> String {
    match result {
        Ok(commits) => format!("commits={}", commits.len()),
        Err(e) => format!("error={e}"),
    }
}

fn profile_unit_result(result: &Result<()>) -> String {
    match result {
        Ok(()) => "result=ok".to_string(),
        Err(e) => format!("error={e}"),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileTreeItem {
    Directory {
        path: String,
        label: String,
        depth: usize,
        expanded: bool,
    },
    File {
        file_idx: usize,
        depth: usize,
    },
}

/// Identifies a gap between hunks in a file (for context expansion)
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct GapId {
    pub file_idx: usize,
    /// Index of the hunk that this gap precedes (0 = gap before first hunk)
    pub hunk_idx: usize,
}

/// Direction of gap expansion
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ExpandDirection {
    /// ↓ Expand downward from upper boundary
    Down,
    /// ↑ Expand upward from lower boundary
    Up,
    /// ↕ Expand all remaining lines in both directions (merged expander)
    Both,
}

/// Which stubs (expander and hidden-lines rows) a gap shows while some of
/// its lines are still hidden.
///
/// A gap's `↓` expander belongs to the hunk above it, its `↑` expander to
/// the hunk below it.
/// A collapsed (reviewed) hunk takes its expander with it, so the stubs
/// depend on which neighbours are open. See [`App::gap_stubs`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GapStubs {
    /// Only the hunk below is open: the top of the file, or a gap under a
    /// collapsed hunk. `N lines hidden` (when large), then `↑`.
    Up,
    /// Both hunks are open. `↓`, `N lines hidden`, `↑` when large, else one `↕`.
    Between,
    /// Only the hunk above is open: the end of the file, or a gap over a
    /// collapsed hunk. `↓`, then `N lines hidden` (when large).
    Down,
}

/// One stub of a gap: an expander or the hidden-lines row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GapStub {
    Expander(ExpandDirection),
    HiddenLines,
}

impl GapStubs {
    /// The stubs, top to bottom, for a gap with `remaining` lines hidden. The
    /// annotation builder, the height math and both renderers all draw from
    /// this list, so they always agree.
    pub(crate) fn rows(self, remaining: usize) -> &'static [GapStub] {
        const UP: GapStub = GapStub::Expander(ExpandDirection::Up);
        const DOWN: GapStub = GapStub::Expander(ExpandDirection::Down);
        const BOTH: GapStub = GapStub::Expander(ExpandDirection::Both);
        const HIDDEN: GapStub = GapStub::HiddenLines;
        match self {
            _ if remaining == 0 => &[],
            Self::Up if remaining > GAP_EXPAND_BATCH => &[HIDDEN, UP],
            Self::Up => &[UP],
            Self::Between if remaining >= GAP_EXPAND_BATCH => &[DOWN, HIDDEN, UP],
            Self::Between => &[BOTH],
            Self::Down if remaining > GAP_EXPAND_BATCH => &[DOWN, HIDDEN],
            Self::Down => &[DOWN],
        }
    }
}

/// Minimum line-number column width (covers files up to 9 999 lines).
const MIN_LINENO_WIDTH: usize = 4;

/// Number of characters needed to display `n` in decimal, minimum `MIN_LINENO_WIDTH`.
pub fn lineno_width(max_lineno: u32) -> usize {
    if max_lineno == 0 {
        return MIN_LINENO_WIDTH;
    }
    let mut digits = 0;
    let mut n = max_lineno;
    while n > 0 {
        digits += 1;
        n /= 10;
    }
    digits.max(MIN_LINENO_WIDTH)
}

/// Unified diff gutter: indicator(1) + lineno(w) + space(1) + prefix(1) + space(1).
pub fn unified_gutter(w: usize) -> u16 {
    (w + 4) as u16
}

/// Side-by-side leading width before Old content: indicator(1) + lineno(w) + space(1) + prefix(1).
pub fn sbs_left_gutter(w: usize) -> u16 {
    (w + 3) as u16
}

/// Side-by-side fixed overhead (both gutters + " │ " divider).
/// Left: indicator(1) + lineno(w) + space(1) + prefix(1)
/// Right: lineno(w) + space(1) + prefix(1)
/// Divider: 3
pub fn sbs_overhead(w: usize) -> u16 {
    (2 * w + 8) as u16
}

/// X-coords of one diff content pane. SBS has Old and New; Unified has one.
#[derive(Debug, Clone, Copy)]
pub struct PaneGeom {
    pub content_x_start: u16,
    pub content_x_end: u16,
    pub content_width: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SelPoint {
    pub annotation_idx: usize,
    pub char_offset: usize,
    pub side: LineSide,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VisualSelection {
    pub anchor: SelPoint,
    pub head: SelPoint,
}

impl VisualSelection {
    pub fn collapsed(point: SelPoint) -> Self {
        Self {
            anchor: point,
            head: point,
        }
    }

    pub fn ordered(&self) -> (SelPoint, SelPoint) {
        if (self.anchor.annotation_idx, self.anchor.char_offset)
            <= (self.head.annotation_idx, self.head.char_offset)
        {
            (self.anchor, self.head)
        } else {
            (self.head, self.anchor)
        }
    }

    /// Char range `[lo, hi)` of `total_chars` covered by this selection on the
    /// annotation `ann_idx`. Returns `(0, total_chars)` for annotations
    /// strictly between start and end.
    pub fn char_range(&self, ann_idx: usize, total_chars: usize) -> (usize, usize) {
        let (start, end) = self.ordered();
        let lo = if ann_idx == start.annotation_idx {
            start.char_offset.min(total_chars)
        } else {
            0
        };
        let hi = if ann_idx == end.annotation_idx {
            end.char_offset.min(total_chars)
        } else {
            total_chars
        };
        (lo, hi)
    }
}

/// Result of checking what the cursor is on in a gap region
pub enum GapCursorHit {
    /// Cursor is on a directional expander
    Expander(GapId, ExpandDirection),
    /// Cursor is on the "N lines hidden" info line
    HiddenLines(GapId),
    /// Cursor is on already-expanded context
    ExpandedContent(GapId),
}

/// Describes what a rendered line represents - built once and used for O(1) cursor queries
#[derive(Debug, Clone, PartialEq)]
pub enum AnnotatedLine {
    /// A rendered line of [`App::pr_info`] content
    PrInfoLine { line_idx: usize },
    /// Top-level PR conversation comments section header
    IssueCommentsHeader,
    /// A rendered line of a top-level PR issue comment box
    IssueComment { comment_idx: usize },
    /// Review comments section header line
    ReviewCommentsHeader,
    /// A review-level comment line (part of a multi-line comment box)
    ReviewComment { comment_idx: usize },
    /// A read-only line of a rendered remote review summary (PR review body).
    /// Renders at review scope, parallel to `ReviewComment` for local drafts.
    RemoteReviewSummaryLine { summary_idx: usize },
    /// File header line
    FileHeader { file_idx: usize },
    /// "Marked reviewed" banner shown in single-file view when the focused
    /// file is reviewed. Both renderers emit this row, so it needs an
    /// annotation slot to keep `line_annotations` index-parallel with them.
    ReviewedBanner { file_idx: usize },
    /// A file-level comment line (part of a multi-line comment box)
    FileComment { file_idx: usize, comment_idx: usize },
    /// Expander line showing hidden context with direction arrow
    Expander {
        gap_id: GapId,
        direction: ExpandDirection,
    },
    /// Informational line showing count of hidden lines between expanders
    HiddenLines { gap_id: GapId, count: usize },
    /// Expanded context line (muted text)
    ExpandedContext { gap_id: GapId, line_idx: usize },
    /// Hunk header (@@...@@)
    HunkHeader { file_idx: usize, hunk_idx: usize },
    /// Actual diff line with line numbers
    DiffLine {
        file_idx: usize,
        hunk_idx: usize,
        line_idx: usize,
        old_lineno: Option<u32>,
        new_lineno: Option<u32>,
    },
    /// Side-by-side paired diff line
    SideBySideLine {
        file_idx: usize,
        hunk_idx: usize,
        del_line_idx: Option<usize>,
        add_line_idx: Option<usize>,
        old_lineno: Option<u32>,
        new_lineno: Option<u32>,
    },
    /// A line comment (part of a multi-line comment box)
    LineComment {
        file_idx: usize,
        line: u32,
        side: LineSide,
        comment_idx: usize,
    },
    /// A read-only line of a rendered remote review thread. Cursor cannot
    /// edit or reply to these in v1; the annotation is informational so
    /// hit-testing and scroll math stay correct.
    RemoteThreadLine {
        thread_idx: usize,
        /// The root comment or reply whose rendered box row this is.
        comment_idx: usize,
    },
    /// Binary or empty file indicator
    BinaryOrEmpty { file_idx: usize },
    /// Spacing between files
    Spacing,
}

#[cfg(test)]
thread_local! {
    /// Makes `App::remote_threads_at` scan every thread, as the renderers did
    /// before the index, so tests can compare frames.
    pub(crate) static LINEAR_REMOTE_THREAD_SCAN: std::cell::Cell<bool> =
        const { std::cell::Cell::new(false) };
}

/// Per-file index of remote threads keyed by `(line, side)` so the
/// renderer / annotation builder can place threads inline at the right
/// anchor without scanning all threads on every diff line.
#[derive(Debug, Default, Clone)]
pub struct RemoteThreadIndex {
    /// Outer key = file path (display form). Inner key =
    /// `(line, side)` where `side` is the *local* `LineSide` mapping.
    pub by_file:
        std::collections::HashMap<String, std::collections::HashMap<(u32, LineSide), Vec<usize>>>,
}

impl RemoteThreadIndex {
    pub fn threads_at(
        &self,
        path: &std::path::Path,
        line: u32,
        side: LineSide,
    ) -> Option<&Vec<usize>> {
        // Skip the path conversion on every diff line of a review without threads.
        if self.by_file.is_empty() {
            return None;
        }
        self.by_file
            .get(path.to_string_lossy().as_ref())
            .and_then(|m| m.get(&(line, side)))
    }
}

/// Result of searching for a source line number in annotations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FindSourceLineResult {
    /// Exact match found at the given annotation index.
    Exact(usize),
    /// No exact match; nearest line found at the given annotation index.
    Nearest(usize),
    /// No matching lines found in the current file at all.
    NotFound,
}

/// Best-guess side for an annotation: New for everything except a Side-by-Side
/// line that only has an Old number (a deletion). Mouse cells outside content
/// annotations get New as a harmless default; range-comment line resolution
/// later filters non-diff annotations anyway.
pub fn annotation_side_default(annotation: &AnnotatedLine) -> LineSide {
    match annotation {
        AnnotatedLine::SideBySideLine {
            new_lineno: None,
            old_lineno: Some(_),
            ..
        } => LineSide::Old,
        AnnotatedLine::DiffLine {
            new_lineno: None,
            old_lineno: Some(_),
            ..
        } => LineSide::Old,
        _ => LineSide::New,
    }
}

/// Map a forge-side `PullRequestCommit` into the VCS-shaped `CommitInfo`
/// the inline commit selector renders against. We keep two arrays — the
/// forge truth in `App::pr_commits` and the rendered form in
/// `App::review_commits` — so the selector renderer stays agnostic of
/// whether the source is local or remote.
pub fn pr_commit_to_commit_info(commit: &crate::forge::traits::PullRequestCommit) -> CommitInfo {
    CommitInfo {
        id: commit.oid.clone(),
        short_id: commit.short_oid.clone(),
        branch_name: None,
        summary: commit.summary.clone(),
        body: commit.body.clone(),
        author: commit.author.clone(),
        time: commit.timestamp.unwrap_or_else(chrono::Utc::now),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SinceLastReviewSelection {
    range: Option<(usize, usize)>,
    reviewed_index: usize,
    message: String,
}

fn commits_since_last_review_selection(
    commits_newest_first: &[crate::forge::traits::PullRequestCommit],
    review_metadata: &crate::forge::traits::PullRequestReviewMetadata,
) -> Option<SinceLastReviewSelection> {
    let viewer = review_metadata.viewer_login.as_deref()?;
    let last_review = review_metadata
        .reviews
        .iter()
        .filter(|review| {
            review
                .author
                .as_deref()
                .is_some_and(|author| author.eq_ignore_ascii_case(viewer))
        })
        .filter(|review| review.submitted_at.is_some() && review.commit_oid.is_some())
        .max_by(|a, b| a.submitted_at.cmp(&b.submitted_at))?;

    let reviewed_commit = last_review.commit_oid.as_deref()?;
    let reviewed_index = commits_newest_first
        .iter()
        .position(|commit| commit.oid == reviewed_commit)?;

    if reviewed_index == 0 {
        return Some(SinceLastReviewSelection {
            range: None,
            reviewed_index,
            message: "No commits since your last review".to_string(),
        });
    }

    let count = reviewed_index;
    let noun = if count == 1 { "commit" } else { "commits" };
    Some(SinceLastReviewSelection {
        range: Some((0, reviewed_index - 1)),
        reviewed_index,
        message: format!("Showing {count} {noun} since your last review"),
    })
}

pub fn annotation_file_idx(annotation: &AnnotatedLine) -> Option<usize> {
    match annotation {
        AnnotatedLine::FileHeader { file_idx }
        | AnnotatedLine::ReviewedBanner { file_idx }
        | AnnotatedLine::FileComment { file_idx, .. }
        | AnnotatedLine::HunkHeader { file_idx, .. }
        | AnnotatedLine::DiffLine { file_idx, .. }
        | AnnotatedLine::SideBySideLine { file_idx, .. }
        | AnnotatedLine::LineComment { file_idx, .. }
        | AnnotatedLine::BinaryOrEmpty { file_idx } => Some(*file_idx),
        AnnotatedLine::PrInfoLine { .. }
        | AnnotatedLine::IssueCommentsHeader
        | AnnotatedLine::IssueComment { .. }
        | AnnotatedLine::ReviewCommentsHeader
        | AnnotatedLine::ReviewComment { .. }
        | AnnotatedLine::RemoteReviewSummaryLine { .. }
        | AnnotatedLine::Expander { .. }
        | AnnotatedLine::HiddenLines { .. }
        | AnnotatedLine::ExpandedContext { .. }
        | AnnotatedLine::RemoteThreadLine { .. }
        | AnnotatedLine::Spacing => None,
    }
}

/// Search `line_annotations` for the annotation whose line number on the given
/// `side` best matches `target_lineno` within the file identified by
/// `current_file`. `side` selects whether to compare against `new_lineno`
/// (post-change) or `old_lineno` (pre-change).
///
/// Test-only entry point that exercises the core matching algorithm against
/// `DiffLine` / `SideBySideLine` annotations. Production code goes through
/// `App::find_source_line_in_diff`, which also resolves `ExpandedContext`
/// lines through `get_expanded_line`.
#[cfg(test)]
pub fn find_source_line(
    annotations: &[AnnotatedLine],
    current_file: usize,
    target_lineno: u32,
    side: LineSide,
) -> FindSourceLineResult {
    let mut best: Option<(usize, u32)> = None; // (index, distance)

    for (idx, annotation) in annotations.iter().enumerate() {
        let (file_idx, old_lineno, new_lineno) = match annotation {
            AnnotatedLine::DiffLine {
                file_idx,
                old_lineno,
                new_lineno,
                ..
            } => (*file_idx, *old_lineno, *new_lineno),
            AnnotatedLine::SideBySideLine {
                file_idx,
                old_lineno,
                new_lineno,
                ..
            } => (*file_idx, *old_lineno, *new_lineno),
            _ => continue,
        };
        if file_idx != current_file {
            continue;
        }
        let candidate = match side {
            LineSide::New => new_lineno,
            LineSide::Old => old_lineno,
        };
        if let Some(ln) = candidate {
            let dist = ln.abs_diff(target_lineno);
            if dist == 0 {
                return FindSourceLineResult::Exact(idx);
            }
            if best.is_none() || dist < best.unwrap().1 {
                best = Some((idx, dist));
            }
        }
    }

    match best {
        Some((idx, _)) => FindSourceLineResult::Nearest(idx),
        None => FindSourceLineResult::NotFound,
    }
}

/// True for rendered lines the cursor should never rest on — spacing between
/// files and file header rows.
fn is_decoration(annotation: &AnnotatedLine) -> bool {
    matches!(
        annotation,
        AnnotatedLine::Spacing
            | AnnotatedLine::FileHeader { .. }
            | AnnotatedLine::ReviewedBanner { .. }
    )
}

/// Walk `start` forward (capped at `max_line`) to the nearest non-decoration
/// annotation so scroll and jump motions land on actionable content.
fn skip_decoration_forward(annotations: &[AnnotatedLine], start: usize, max_line: usize) -> usize {
    let mut line = start;
    while line < max_line && annotations.get(line).is_some_and(is_decoration) {
        line += 1;
    }
    line
}

/// Walk `start` backward to the nearest non-decoration annotation.
fn skip_decoration_backward(annotations: &[AnnotatedLine], start: usize) -> usize {
    let mut line = start;
    while line > 0 && annotations.get(line).is_some_and(is_decoration) {
        line -= 1;
    }
    line
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputMode {
    Normal,
    Comment,
    Command,
    Search,
    Help,
    /// Scrollable full-screen view for the complete current error message.
    MessageDetails,
    /// View of the active review's pending local-draft comments.
    Summary,
    Confirm,
    CommitSelect,
    VisualSelect,
    /// Modal listing comments that cannot be mapped to GitHub inline review
    /// comments. The user toggles between "move to summary" / "omit" for
    /// each row, then `s` advances to `SubmitConfirm`.
    SubmitResolver,
    /// Final confirmation modal before the network create-review call.
    SubmitConfirm,
    /// Event picker opened by bare `:submit` — the user chooses
    /// Comment/Approve/Request changes/Draft. Picking IS the confirmation;
    /// no `SubmitConfirm` follows (resolver still runs if any comment is
    /// unmappable).
    SubmitActionPicker,
    /// Runtime theme picker opened by `:theme`. Navigating the list applies
    /// a live preview immediately; `/` opens a filter draft the same way the
    /// file tree's `i`/`e`/`/` prompts work.
    ThemePicker,
    /// Modal file picker opened by `<leader>p`. Lists the files that pass
    /// the file-tree filters; `Enter` jumps to the selected one, and `/`
    /// opens a filter draft the same way the theme picker does.
    FilePicker,
}

/// CommandCompletionState keeps one Tab-completion run anchored to the text
/// the user typed before cycling began.
///
/// Without this state, repeated Tab presses would re-scan from the currently
/// displayed candidate and narrow the cycle to a different match set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CommandCompletionState {
    /// Prefix used to build `matches`.
    pub(crate) prefix: String,
    /// Matching command strings in the order they should cycle.
    pub(crate) matches: Vec<&'static str>,
    /// Index of the command currently displayed in the command buffer.
    pub(crate) selected: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiffSource {
    WorkingTree,
    Staged,
    Unstaged,
    StagedAndUnstaged,
    CommitRange(Vec<String>),
    StagedUnstagedAndCommits(Vec<String>),
    /// Remote PR review. Carries identity + base/head SHAs needed for
    /// context expansion and status bar labels.
    ///
    /// Boxed because `PullRequestDiffSource` is much larger than the other
    /// variants; keeping it inline would balloon `DiffSource` for every
    /// local-review caller.
    PullRequest(Box<PullRequestDiffSource>),
    /// Static unified diff piped in on stdin (`pager.diff = tuicr`).
    /// A snapshot: nothing to reload or watch.
    Piped,
}

impl DiffSource {
    /// Returns true when the active review target includes live worktree changes.
    ///
    /// This marks diff sources where reloading after an external editor exits
    /// can surface newly written worktree edits. Pure staged, commit-range,
    /// and pull-request reviews intentionally return false because editing the
    /// local file does not update the selected review target.
    pub fn includes_worktree_changes(&self) -> bool {
        matches!(
            self,
            Self::WorkingTree
                | Self::Unstaged
                | Self::StagedAndUnstaged
                | Self::StagedUnstagedAndCommits(_)
        )
    }
}

/// Runtime PR identity for `DiffSource::PullRequest`.
///
/// The `PrSessionKey` portion is what scopes persistence; the additional
/// fields are display state derived once at open time so the status bar and
/// context expansion don't have to call back into the forge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequestDiffSource {
    pub key: crate::forge::traits::PrSessionKey,
    pub base_sha: String,
    pub title: String,
    pub url: String,
    pub head_ref_name: String,
    pub base_ref_name: String,
    pub state: String,
    pub closed: bool,
    pub merged: bool,
}

impl PullRequestDiffSource {
    pub fn from_details(details: &crate::forge::traits::PullRequestDetails) -> Self {
        Self {
            key: crate::forge::traits::PrSessionKey::from_details(details),
            base_sha: details.base_sha.clone(),
            title: details.title.clone(),
            url: details.url.clone(),
            head_ref_name: details.head_ref_name.clone(),
            base_ref_name: details.base_ref_name.clone(),
            state: details.state.clone(),
            closed: details.closed,
            merged: details.merged_at.is_some(),
        }
    }

    /// Refresh the display and read-only state from reloaded PR details,
    /// keeping the session key. A PR merged or closed remotely keeps its head,
    /// so these fields must follow a same-head reload for the guards to see it.
    pub fn sync_from_details(&mut self, details: &crate::forge::traits::PullRequestDetails) {
        self.base_sha = details.base_sha.clone();
        self.title = details.title.clone();
        self.url = details.url.clone();
        self.head_ref_name = details.head_ref_name.clone();
        self.base_ref_name = details.base_ref_name.clone();
        self.state = details.state.clone();
        self.closed = details.closed;
        self.merged = details.merged_at.is_some();
    }

    pub fn read_only_reason(&self) -> Option<&'static str> {
        if self.merged {
            Some("merged")
        } else if self.closed {
            Some("closed")
        } else {
            None
        }
    }

    pub fn is_read_only(&self) -> bool {
        self.read_only_reason().is_some()
    }
}

/// Config `copy_on_quit`: whether `:wq` / `:x` / `ZZ` copy the review to the
/// clipboard on the way out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CopyOnQuit {
    /// `:wq` / `:x` prompt; `ZZ` copies without prompting.
    #[default]
    Ask,
    /// Copy without prompting.
    Always,
    /// Quit without copying.
    Never,
}

impl CopyOnQuit {
    /// Parse a config value; `None` for anything but `ask`, `always`, `never`.
    pub fn from_config(value: &str) -> Option<Self> {
        match value {
            "ask" => Some(Self::Ask),
            "always" => Some(Self::Always),
            "never" => Some(Self::Never),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfirmAction {
    CopyAndQuit,
    /// Delete the session under the cursor on the Sessions tab. Unlike
    /// `CopyAndQuit` this returns to the selector instead of quitting.
    DeleteSession,
    /// Delete the remote draft comment under the cursor on the forge.
    DeleteRemoteDraft,
    /// `:ready`: mark the open PR ready for review on the forge.
    MarkReady,
    /// `:draft`: convert the open PR back to a draft on the forge.
    MarkDraft,
}

impl ConfirmAction {
    /// Mode to return to once the prompt is answered either way.
    pub fn return_mode(self) -> InputMode {
        match self {
            ConfirmAction::CopyAndQuit
            | ConfirmAction::DeleteRemoteDraft
            | ConfirmAction::MarkReady
            | ConfirmAction::MarkDraft => InputMode::Normal,
            ConfirmAction::DeleteSession => InputMode::CommitSelect,
        }
    }

    /// Prompt shown in the dialog.
    pub fn prompt(self) -> &'static str {
        match self {
            ConfirmAction::CopyAndQuit => "Copy review to clipboard?",
            ConfirmAction::DeleteSession => "Delete this saved review?",
            ConfirmAction::DeleteRemoteDraft => "Delete this draft comment?",
            ConfirmAction::MarkReady => "Mark PR ready for review?",
            ConfirmAction::MarkDraft => "Convert PR back to draft?",
        }
    }
}

/// Push a `MappedComment` onto the appropriate bucket. Free function so the
/// preflight walk doesn't need to keep `self` borrowed mutably.
fn bucket_mapping(
    mapped: crate::forge::submit::MappedComment,
    mappable: &mut Vec<crate::forge::submit::InlineComment>,
    unmappable: &mut Vec<crate::forge::submit::UnmappableItem>,
) {
    use crate::forge::submit::{MappedComment, UnmappableItem};
    match mapped {
        MappedComment::Inline(inline) => mappable.push(inline),
        MappedComment::Unmappable {
            comment,
            file,
            reason,
        } => unmappable.push(UnmappableItem {
            comment,
            file,
            reason,
        }),
    }
}

/// In-flight `:submit*` state, populated by preflight and consumed by the
/// resolver + confirmation modals. Lives on `App::submit_state` so the same
/// preflight output can flow from resolver to confirmation without recomputing.
#[derive(Debug, Clone)]
pub struct SubmitState {
    pub event: crate::forge::submit::SubmitEvent,
    /// Comments that mapped cleanly to inline GitHub review comments.
    pub mappable: Vec<crate::forge::submit::InlineComment>,
    /// Comments that did not map, paired with the resolver action the user
    /// has chosen for each (defaults to `MoveToSummary` per spec).
    pub unmappable: Vec<crate::forge::submit::UnmappableItem>,
    pub resolver_choices: Vec<crate::forge::submit::ResolverAction>,
    /// Cursor row inside the resolver modal.
    pub resolver_cursor: usize,
    /// Originally-reviewed head SHA — used as `commit_id` in the payload.
    pub commit_id: String,
    /// Old-side revision of a strict commit subset; `None` for the full PR.
    pub base_commit_id: Option<String>,
    /// When `true`, the resolver advances directly to the network call
    /// instead of routing through `SubmitConfirm`. Set by the action-picker
    /// path; left `false` for explicit `:submit <event>` invocations.
    pub skip_confirm: bool,
}

/// Event options shown in the bare-`:submit` action picker, in display
/// order. Each row pairs the user-facing label with the `SubmitEvent` it
/// dispatches.
pub const SUBMIT_PICKER_EVENTS: &[(&str, crate::forge::submit::SubmitEvent)] = &[
    ("Comment", crate::forge::submit::SubmitEvent::Comment),
    ("Approve", crate::forge::submit::SubmitEvent::Approve),
    (
        "Request changes",
        crate::forge::submit::SubmitEvent::RequestChanges,
    ),
    ("Draft", crate::forge::submit::SubmitEvent::Draft),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FocusedPanel {
    FileList,
    Comments,
    Diff,
    CommitSelector,
}

/// Active tab in the review target selector.
///
/// The selector internally still goes through `InputMode::CommitSelect`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetTab {
    Local,
    PullRequests,
    Sessions,
}

/// Background-thread events that the PR tab consumes through `pr_load_rx`.
#[derive(Debug)]
pub enum PrLoadEvent {
    /// Result of the initial PR list fetch. `canonical` carries the
    /// repository the fetch was actually executed against — i.e. the result
    /// of the canonical (fork-parent) resolver — so the main thread can
    /// promote `App.forge_repository` to it before applying the rows.
    Initial {
        canonical: crate::forge::traits::ForgeRepository,
        result: std::result::Result<(Vec<crate::forge::traits::PullRequestSummary>, bool), String>,
    },
    /// Result of a "load more" fetch.
    LoadMore(std::result::Result<(Vec<crate::forge::traits::PullRequestSummary>, bool), String>),
}

/// In-flight PR open. Stored on `App::pr_open_state` so the selector
/// renderer can paint a spinner glyph on the matching row and the
/// handler can gate further input until the load resolves.
#[derive(Debug, Clone)]
pub struct PrOpenRequest {
    pub repository: crate::forge::traits::ForgeRepository,
    pub pr_number: u64,
    /// Wall-clock origin for the spinner animation. Derived in the App
    /// (not the renderer) so the spinner phase is stable across redraws.
    pub started_at: Instant,
}

impl PrOpenRequest {
    /// True when this in-flight open is for the given PR row.
    pub fn matches(&self, repo: &crate::forge::traits::ForgeRepository, number: u64) -> bool {
        self.pr_number == number && &self.repository == repo
    }
}

/// Result delivered from the PR-open background thread.
#[derive(Debug)]
pub enum PrOpenEvent {
    Done {
        request: PrOpenRequest,
        /// Network-only outcome. Parsing + session build runs on the main
        /// thread after this lands so `SyntaxHighlighter` does not need to
        /// cross thread boundaries.
        result: std::result::Result<crate::forge::pr_open::PrFetchData, String>,
    },
}

/// A semantic anchor for the cursor — what we captured before kicking
/// off `:e`, and what we try to re-locate after the new diff lands.
/// Identifies the cursor's last-known position in terms of file path
/// and line numbers rather than the volatile annotation index.
#[derive(Debug, Clone)]
pub struct PrCursorAnchor {
    pub path: std::path::PathBuf,
    pub new_lineno: Option<u32>,
    pub old_lineno: Option<u32>,
}

/// In-flight `:e` reload of the current PR. Drives the status-bar
/// spinner and carries the cursor anchor we want to restore after the
/// reload lands.
#[derive(Debug, Clone)]
pub struct PrReloadRequest {
    pub repository: crate::forge::traits::ForgeRepository,
    pub pr_number: u64,
    pub head_sha: String,
    pub started_at: Instant,
    pub anchor: Option<PrCursorAnchor>,
    pub restore_overview_cursor: Option<usize>,
}

/// Result delivered from the PR-reload background thread.
#[derive(Debug)]
pub enum PrReloadEvent {
    Done {
        request: PrReloadRequest,
        result: std::result::Result<crate::forge::pr_open::PrFetchData, String>,
    },
}

/// In-flight commit-range re-fetch (PR mode). Drives a status-bar spinner
/// and carries the cursor anchor we want to restore once the range diff
/// lands.
#[derive(Debug, Clone)]
pub struct PrRangeReloadRequest {
    pub repository: crate::forge::traits::ForgeRepository,
    pub pr_number: u64,
    pub head_sha: String,
    pub start_sha: String,
    pub end_sha: String,
    pub range: (usize, usize),
    pub started_at: Instant,
    pub anchor: Option<PrCursorAnchor>,
    /// Folders to leave collapsed when the range diff replaces the tree.
    pub collapsed_dirs: Vec<String>,
}

/// Result delivered from the PR range re-fetch background thread.
#[derive(Debug)]
pub enum PrRangeReloadEvent {
    Done {
        request: PrRangeReloadRequest,
        result: std::result::Result<Vec<crate::model::FilePatch>, String>,
    },
}

/// Identity snapshot for an in-flight diff-watch reload, captured when the
/// fetch is spawned. Compared against the live `App` state when the result
/// lands so a fetch that outlives a diff-source switch, a commit-selection
/// change, or a mode change (see `apply_diff_files`'s invariant comment) is
/// discarded instead of applied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffWatchReloadRequest {
    pub diff_source: DiffSource,
    pub commit_selection_range: Option<(usize, usize)>,
}

/// Result delivered from the diff-watch background thread. `Ok(None)` means
/// the fetch ran but found nothing new to show (unchanged, or the VCS
/// reported no changes); `Ok(Some(_))` carries a fully fetched, highlighted
/// diff ready for `apply_diff_files`.
#[derive(Debug)]
pub enum DiffWatchReloadEvent {
    Done {
        request: DiffWatchReloadRequest,
        result: std::result::Result<Option<Vec<DiffFile>>, String>,
        /// Commits re-read during the same tick, so a commit written while
        /// tuicr is open reaches the inline pane. `None` means the worker did
        /// not ask: either a narrowing was active when it spawned, or the
        /// backend does not list commits.
        commits: Option<Vec<CommitInfo>>,
        /// Whether each of staged and unstaged holds anything, read during the
        /// same tick. Decides which of the two synthetic rows the pane should
        /// carry. `None` means the backend could not say, and the rows are
        /// left exactly as they are.
        change_status: Option<VcsChangeStatus>,
        /// The staged and unstaged rows' own diffs, read during the same tick
        /// for a view of several rows that shows them once some commit holds
        /// a mark, so `◩` and marks read off them keep working without a
        /// working-tree diff on the UI thread. Rows that failed are left out.
        working_tree_rows: Vec<(usize, Vec<DiffFile>)>,
    },
}

/// An in-flight diff-watch reload: the channel the worker will answer on,
/// paired with the snapshot of what the user was looking at when it was
/// spawned. Held together so neither can exist without the other.
#[derive(Debug)]
pub struct DiffWatchReload {
    pub request: DiffWatchReloadRequest,
    pub rx: std::sync::mpsc::Receiver<DiffWatchReloadEvent>,
}

/// Snapshot of the submit state needed to lock the matching local comments
/// after the background `gh api .../reviews` call returns. Captured at
/// time and stashed on `App::pr_submit_state` so the in-flight spinner has
/// something to render and the result handler can flip lifecycle state on
/// every comment that was sent.
///
/// Locked comments stay visible after submit so the user keeps seeing their
/// just-submitted work; they're pruned out of the session the next time
/// `forge_review_threads` is refreshed (via `:e` or reopen) so the freshly
/// fetched remote copies don't render alongside stale locals.
#[derive(Debug, Clone)]
pub struct SubmitInFlightState {
    pub event: crate::forge::submit::SubmitEvent,
    /// The mappable inline comments that were sent in the payload. Each
    /// carries the source `Comment.id` so we can locate it post-success.
    pub mappable: Vec<crate::forge::submit::InlineComment>,
    /// Source `Comment.id`s of unmappable items the user chose to move into
    /// the review body's "Unplaced comments" section.
    pub summary_comment_ids: Vec<String>,
    /// Source `Comment.id`s of review-level comments that were rendered into
    /// the review body.
    pub review_comment_ids: Vec<String>,
    /// Display count of moved-to-summary items, used only by the success
    /// message (kept separate from `summary_comment_ids` so message wording
    /// doesn't accidentally drift if the id list is empty).
    pub moved_to_summary_count: usize,
    /// Head SHA at preflight — used as `commit_id` in the GitHub payload and
    /// to discard stale results if the user reloaded the PR mid-submit.
    pub head_sha_snapshot: String,
    /// Head of the PR session the submit started from. Differs from
    /// `head_sha_snapshot` when a commit subset is selected.
    pub pr_head_sha: String,
    /// Repository + PR identity. Lets the stale-result guard verify the
    /// result still applies to the same PR session.
    pub repository: crate::forge::traits::ForgeRepository,
    pub pr_number: u64,
    pub started_at: Instant,
}

/// Result delivered from the create-review background thread.
#[derive(Debug)]
pub enum PrSubmitEvent {
    Done {
        repository: crate::forge::traits::ForgeRepository,
        pr_number: u64,
        head_sha: String,
        result: std::result::Result<crate::forge::traits::GhCreateReviewResponse, String>,
        /// What a failed submit had already posted (empty on success).
        partial: crate::forge::traits::SubmitReceipts,
    },
}

/// Result delivered from the remote-thread fetch background thread. The PR
/// diff is rendered as soon as it parses; threads land asynchronously and
/// trigger a repaint via `poll_pr_threads_events`.
#[derive(Debug)]
pub enum PrThreadsEvent {
    Done {
        /// Forge identity for the request; used to discard stale results if
        /// the user has since opened a different PR.
        repository: crate::forge::traits::ForgeRepository,
        pr_number: u64,
        head_sha: String,
        threads:
            std::result::Result<Vec<crate::forge::remote_comments::RemoteReviewThread>, String>,
        summaries:
            std::result::Result<Vec<crate::forge::remote_comments::RemoteReviewSummary>, String>,
    },
}

/// Result delivered from the remote draft deletion background thread.
#[derive(Debug)]
pub enum PrDraftDeleteEvent {
    Done {
        /// Forge identity for the request; a result for a PR the user has
        /// since left is dropped.
        repository: crate::forge::traits::ForgeRepository,
        pr_number: u64,
        head_sha: String,
        result: std::result::Result<(), String>,
    },
}

/// Result delivered from the `:ready` / `:draft` background thread.
#[derive(Debug)]
pub enum PrDraftStateEvent {
    Done {
        /// Forge identity for the request; a result for a PR the user has
        /// since left is dropped.
        repository: crate::forge::traits::ForgeRepository,
        pr_number: u64,
        /// Requested state: `true` for draft, `false` for ready.
        draft: bool,
        /// The resulting title when the forge keeps draft state in it (Gitea).
        result: std::result::Result<Option<String>, String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffViewMode {
    Unified,
    SideBySide,
}

/// Where the file list (and comment navigator) sits relative to the diff.
/// Set from the `file_list_position` config key; `<leader>h` / `<leader>l`
/// and `<leader>k` / `<leader>j` follow the visual layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FileListPosition {
    #[default]
    Left,
    Right,
    Top,
}

/// Where wrapped unified diff rows continue: `Flow` wraps the whole row from
/// the left edge, `Gutter` keeps wrapped content after the line-number gutter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WrapStyle {
    #[default]
    Flow,
    Gutter,
}

/// Where `]`/`[` hunk jumps and `}`/`{` file jumps put their target in the
/// viewport (config `hunk_jump_align`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HunkJumpAlign {
    /// Scroll only as far as needed to bring the target into view.
    #[default]
    Visible,
    /// Put the target at the top, leaving `scroll_offset` rows above it when
    /// the diff has them.
    Top,
    /// Center the target in the viewport.
    Center,
}

/// Display order for the inline commit selector. The stored `review_commits`
/// list is always newest-first; this only flips presentation (render + input
/// mapping), never the underlying data model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CommitOrder {
    /// Newest commit at the top (the historical default).
    #[default]
    Descending,
    /// Oldest commit at the top.
    Ascending,
}

/// Which commits are selected when a multi-commit review first opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CommitSelectionStart {
    /// Select the whole range (the historical default).
    #[default]
    All,
    /// Select only the oldest commit, for a walk-forward per-commit review.
    Oldest,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MessageType {
    Info,
    Warning,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub content: String,
    pub message_type: MessageType,
    /// When this message should be auto-cleared. `None` means sticky.
    pub expires_at: Option<Instant>,
}

const MESSAGE_TTL_INFO: Duration = Duration::from_secs(3);
const MESSAGE_TTL_WARNING: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SessionFileState {
    modified: Option<SystemTime>,
    len: u64,
}

impl SessionFileState {
    fn from_path(path: &Path) -> Result<Self> {
        let metadata = std::fs::metadata(path)?;
        Ok(Self {
            modified: metadata.modified().ok(),
            len: metadata.len(),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct StoredComment {
    location: StoredCommentLocation,
    comment: Comment,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum StoredCommentLocation {
    Review,
    File { path: PathBuf },
    Line { path: PathBuf, line: u32 },
}

/// Pending "press again to confirm" state for the vim comment box. A first
/// plain `Enter`/`Esc` in Normal mode arms `Save`/`Cancel` and shows a header
/// hint; a second consecutive press performs it. Any other key resets to `None`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CommentVimPending {
    #[default]
    None,
    Save,
    Cancel,
}

/// One entry per line of a hunk; see `word_diff::hunk_changed_ranges`.
pub(crate) type HunkChangedRanges = Arc<[Option<ChangedRanges>]>;

/// A file's `Space` collapse state, pinned to the content it was set on.
///
/// The hash is what retires the override: once a reload or a different
/// commit selection changes the file's diff, the override stops applying, so
/// new changes are never left hidden behind an old manual collapse.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CollapseOverride {
    pub collapsed: bool,
    pub content_hash: u64,
}

pub struct App {
    pub theme: Theme,
    pub vcs: Box<dyn VcsBackend>,
    pub vcs_info: VcsInfo,
    /// The backend that is *not* active while a PR is open: the checkout's own
    /// while in PR mode (the active one is `PrNoopVcs`), so local targets stay
    /// reachable. `None` until needed when tuicr started on `tuicr pr`; see
    /// `activate_local_vcs`.
    parked_vcs: Option<(Box<dyn VcsBackend>, VcsInfo)>,
    /// The on-disk repo root tuicr was launched in, when there is one.
    ///
    /// Entering PR mode replaces `vcs_info.root_path` with the synthetic
    /// `forge:host/owner/repo` session identity, so it can't be used to find
    /// the local clone once a PR is open. This field is set once at startup
    /// and never swapped, which is what lets a *second* PR opened from the PR
    /// tab still resolve the checkout (`.tuicrignore` filtering, local file
    /// context, and Azure DevOps diffs, which have no unified-diff API).
    pub(crate) local_repo_root: Option<PathBuf>,
    pub session: ReviewSession,
    pub(crate) persisted_session_snapshot: ReviewSession,
    pub(crate) session_path: Option<PathBuf>,
    pub(crate) session_file_state: Option<SessionFileState>,
    pub review_watch_interval: Option<Duration>,
    pub next_review_watch_at: Instant,
    next_active_heartbeat_at: SystemTime,
    /// `None` by default: the diff watch is opt-in. A `0` interval in config
    /// also means disabled.
    pub diff_watch_interval: Option<Duration>,
    pub next_diff_watch_at: Instant,
    /// Last diff-watch error text, so a sustained failure warns once instead of
    /// once per tick. Cleared on the next successful fetch.
    last_diff_watch_error: Option<String>,
    /// In-flight diff-watch reload spawned by a tick. Guards against a second
    /// tick spawning while one is already running, and carries the identity
    /// snapshot checked on receipt. The channel and the snapshot live in one
    /// value on purpose: as two independent `Option`s they could disagree,
    /// and a snapshot left behind without its channel blocks every future
    /// tick from ever spawning again.
    pub diff_watch_reload: Option<DiffWatchReload>,
    /// A reload installed a newer diff while `diff_watch_reload` was in
    /// flight: its answer, compared with the screen before that, is discarded
    /// when it lands. The tick stays tracked meanwhile, so no second worker
    /// starts beside it.
    pub(in crate::app) diff_watch_superseded: bool,
    /// The theme changed while the diff-watch worker was using its captured highlighter.
    diff_watch_highlights_stale: bool,
    /// Options for opening the local backend and loading working-tree diffs.
    /// The diff-watch worker opens its own backend because
    /// `git2::Repository` is `Send` but not `Sync` and so cannot share
    /// `App::vcs`, and `AppStartupOptions` is dropped by the end of
    /// `App::new`. Kept as one value so a future setting is added in one
    /// place rather than at every construction path.
    vcs_open_options: VcsOpenOptions,
    pub(crate) ephemeral_session_paths: HashSet<PathBuf>,
    pub diff_files: Vec<DiffFile>,
    hunk_keys: hunk_keys::HunkKeyCache,
    pub diff_source: DiffSource,
    pub pending_editor_target: Option<EditorTarget>,
    pub editor_override: Option<String>,
    /// Windowed editors that have not exited yet; polled by
    /// `poll_editor_launches`.
    pub(crate) editor_launches: Vec<EditorLaunch>,

    pub input_mode: InputMode,
    pub focused_panel: FocusedPanel,
    pub diff_view_mode: DiffViewMode,
    pub relative_line_numbers: bool,
    /// Emphasize the changed words of paired deletion/addition lines.
    /// Config `word_diff`, toggled with `:set worddiff!`.
    pub word_diff: bool,
    pub wrap_style: WrapStyle,
    /// Which side the cursor targets in side-by-side view (old/left vs
    /// new/right). Drives the `▶` caret placement and the side a new line
    /// comment attaches to. Ignored in unified view. Defaults to `New`.
    pub cursor_side: LineSide,
    /// Ordered clipboard-mechanism override from the `clipboard` config key
    /// (`None` = automatic detection). Set by [`App::apply_clipboard_config`].
    pub(crate) clipboard_override: Option<Vec<crate::output::markdown::CopyMethod>>,
    /// `clipboard_command` config key, tried before any other method.
    pub clipboard_command: Option<String>,

    pub file_list_state: FileListState,
    pub comment_navigator_state: CommentNavigatorState,
    pub diff_state: DiffState,
    pub help_state: HelpState,
    pub summary_state: SummaryState,
    /// File-tree include/exclude filters and `/` search.
    pub file_filter: FileTreeFilter,
    /// `transparent_background`: reapplied to every theme resolved at runtime.
    pub transparent_background: bool,
    /// Runtime `:theme` picker state.
    pub theme_picker: ThemePickerState,
    /// `<leader>p` file picker state.
    pub file_picker: FilePickerState,
    pub command_buffer: String,
    pub(crate) command_completion: Option<CommandCompletionState>,
    pub(crate) command_return_mode: InputMode,
    pub search_buffer: String,
    pub last_search_pattern: Option<String>,
    pub(crate) diff_search_pattern: Option<crate::ui::text_utils::SearchPattern>,
    pub(crate) search_matches: Vec<usize>,
    pub(crate) search_matches_stale: bool,
    pub(crate) search_highlight_visible: bool,
    pub search_highlight_enabled: bool,
    pub(crate) search_return_mode: InputMode,
    pub(crate) overlay_return_mode: InputMode,
    pub comment_buffer: String,
    pub comment_cursor: usize,
    /// Screen column retained across consecutive vertical moves in the default editor.
    pub(crate) comment_preferred_column: Option<usize>,
    /// Config `comment_vim`: vim modal editing in the comment box.
    pub comment_vim_enabled: bool,
    /// Config `q_quits`: restore bare `q` as a quit key in review modes.
    pub q_quits: bool,
    /// Config `advance_on_reviewed`: after `r`/`R` marks a file or hunk
    /// reviewed, move to the next one still unreviewed.
    pub advance_on_reviewed: bool,
    /// Config `complete_file_on_hunks`: automatically mark a file reviewed
    /// once all of its hunks are marked reviewed via `R`.
    pub complete_file_on_hunks: bool,
    /// Config `copy_on_quit`: clipboard behavior of `:wq` / `:x` / `ZZ`.
    pub copy_on_quit: CopyOnQuit,
    /// Spaces inserted by Tab while typing in the vim comment box (config
    /// `comment_tab_width`, default 4).
    pub comment_tab_width: usize,
    /// Active vim overlay (only while in comment mode with vim on); synced into
    /// `comment_buffer`/`comment_cursor`, which stay canonical for rendering.
    pub comment_vim_editor: Option<CommentVimEditor>,
    /// In-progress `:` command-line in vim Normal mode (without the leading
    /// `:`); `Some("")` right after `:` is pressed. `:w` saves, `:q` cancels.
    pub comment_vim_command: Option<String>,
    /// Pending double-press confirm in vim Normal mode: a first plain
    /// `Enter`/`Esc` arms Save/Cancel (with a header hint), the second performs
    /// it (`:w`/`:q`). Any other key resets it.
    pub comment_vim_pending: CommentVimPending,
    pub comment_type: CommentType,
    pub comment_types: Vec<CommentTypeDefinition>,
    pub comment_is_review_level: bool,
    pub comment_is_file_level: bool,
    pub comment_line: Option<(u32, LineSide)>,
    pub editing_comment_id: Option<String>,

    pub visual_selection: Option<VisualSelection>,
    /// True once the active mouse drag has actually moved off the press cell.
    /// Lets Up distinguish click from drag-back-to-anchor.
    pub mouse_drag_active: bool,
    /// Line range for range comments (used when creating comments from visual selection)
    pub comment_line_range: Option<(LineRange, LineSide)>,

    // Commit selection state
    pub commit_list: Vec<CommitInfo>,
    pub commit_list_cursor: usize,
    pub commit_list_scroll_offset: usize,
    pub commit_list_viewport_height: usize,
    /// Selected commit range as (start_idx, end_idx) inclusive, where start <= end.
    /// Indices refer to positions in commit_list.
    pub commit_selection_range: Option<(usize, usize)>,
    /// State describing how many commits are currently shown and how pagination behaves.
    pub visible_commit_count: usize,
    pub commit_page_size: usize,
    pub has_more_commit: bool,

    // Review target selector tab state. The selector reuses InputMode::CommitSelect
    // but is conceptually a "target" picker with Local and Pull Requests tabs.
    pub target_tab: TargetTab,
    /// GitHub forge repository used for all PR operations. Initially set
    /// from the local `origin` remote; replaced with the canonical (parent)
    /// repository on first PR-tab entry, or pre-empted by an explicit override.
    pub forge_repository: Option<ForgeRepository>,
    /// Explicit `--repo-url` or `--remote` override. When `Some`, the canonical resolver
    /// skips the `gh api` parent lookup and uses this value directly.
    pub repo_url_override: Option<ForgeRepository>,
    /// True once the canonical resolver has run for this session — avoids
    /// repeating the `gh api` parent lookup on every PR-tab visit.
    pub canonical_resolved: bool,
    /// State machine for the Pull Requests tab.
    pub pr_tab: PullRequestsTab,
    /// Viewport height of the PR list (set during render).
    pub pr_list_viewport_height: usize,
    /// Inner content rect of the PR list panel (set during render).
    pub pr_list_inner_area: Option<ratatui::layout::Rect>,
    /// When `Some`, the user is editing the local PR filter. Captured keys
    /// update this draft; pressing Enter commits it to the tab state.
    pub pr_filter_draft: Option<String>,
    /// State for the Sessions tab: persisted reviews for this checkout.
    pub sessions_tab: crate::app::sessions_tab::SessionsTab,
    /// Viewport height of the session list (set during render).
    pub sessions_list_viewport_height: usize,
    /// Background-thread channel that delivers PR list fetch results.
    /// `Receiver` is only present while a fetch is in flight.
    pub pr_load_rx: Option<std::sync::mpsc::Receiver<PrLoadEvent>>,
    /// In-flight PR open. Drives the inline row spinner and gates further
    /// Enter presses while the network calls run on a background thread.
    pub pr_open_state: Option<PrOpenRequest>,
    /// Background-thread channel that delivers the result of a PR open.
    /// `Receiver` is only present while an open is in flight.
    pub pr_open_rx: Option<std::sync::mpsc::Receiver<PrOpenEvent>>,
    /// In-flight `:e` reload. Drives the status-bar spinner and stores
    /// the cursor anchor we want to restore after the new diff lands.
    pub pr_reload_state: Option<PrReloadRequest>,
    /// Background-thread channel that delivers the result of a PR reload.
    pub pr_reload_rx: Option<std::sync::mpsc::Receiver<PrReloadEvent>>,
    /// Forge backend instance live while in PR diff mode. Used by the
    /// context provider for gap expansion against base/head SHAs and (in a
    /// future PR) for remote comment fetch/submit.
    pub forge_backend: Option<Box<dyn ForgeBackend>>,
    /// Remote review threads fetched from the forge for the active PR.
    /// Populated asynchronously after the diff renders (see
    /// `poll_pr_threads_events`). Empty in non-PR modes and during the
    /// loading window.
    pub forge_review_threads: Vec<crate::forge::remote_comments::RemoteReviewThread>,
    /// Review-level summary comments (body text on each `PullRequestReview`).
    /// Populated alongside `forge_review_threads`. These render at the top
    /// of the diff, parallel to local `session.review_comments` drafts.
    pub forge_review_summaries: Vec<crate::forge::remote_comments::RemoteReviewSummary>,
    /// True while a background remote-thread fetch is in flight for the
    /// currently open PR. Drives the footer "Loading remote comments…"
    /// hint and skips re-fetch if `:e` is hit again before the first
    /// fetch lands.
    pub forge_review_threads_loading: bool,
    /// Background-thread channel that delivers remote-thread fetch results.
    /// `Receiver` is only present while a fetch is in flight.
    pub pr_threads_rx: Option<std::sync::mpsc::Receiver<PrThreadsEvent>>,
    /// Id of the remote draft comment `dd` asked to delete, while the
    /// confirmation prompt is open.
    pub pending_draft_delete: Option<String>,
    /// Background-thread channel that delivers the result of a remote draft
    /// deletion. `Receiver` is only present while one is in flight.
    pub pr_draft_delete_rx: Option<std::sync::mpsc::Receiver<PrDraftDeleteEvent>>,
    /// Draft state `:ready` (`false`) or `:draft` (`true`) asked for, while
    /// the confirmation prompt is open.
    pub pending_draft_state: Option<bool>,
    /// Background-thread channel that delivers the result of a draft-state
    /// change. `Receiver` is only present while one is in flight.
    pub pr_draft_state_rx: Option<std::sync::mpsc::Receiver<PrDraftStateEvent>>,

    /// `[forge]` section settings resolved at startup. Drives the body/footer
    /// formatting on submit. Defaults to `ForgeConfig::default()` when the
    /// section is missing.
    pub forge_config: crate::config::ForgeConfig,
    /// Local viewer identity. Stamped on new comments authored in the TUI,
    /// and compared against existing comment authors so the comment pane can
    /// distinguish "your" comments from others. Resolved from the config
    /// `username` field; defaults to `Comment::DEFAULT_AUTHOR`.
    pub username: String,
    /// In-flight `:submit*` state. `None` outside the resolver + confirmation
    /// modal flow; preflight populates it.
    pub submit_state: Option<SubmitState>,
    /// Cursor row inside the bare-`:submit` action picker modal. Only
    /// meaningful while `input_mode == SubmitActionPicker`.
    pub submit_picker_cursor: usize,
    /// In-flight `gh api .../reviews` call. `Some` while a background submit
    /// is running; cleared by `poll_pr_submit_events` once the result lands.
    /// Drives the status-bar spinner.
    pub pr_submit_state: Option<SubmitInFlightState>,
    /// Background-thread channel that delivers the create-review result.
    /// `Receiver` is only present while a submit is in flight.
    pub pr_submit_rx: Option<std::sync::mpsc::Receiver<PrSubmitEvent>>,
    /// Latest known PR head SHA from the remote. PR 5 leaves this as the
    /// open-time head so the stale-head warning never fires; PR 6 may refresh
    /// it via a pre-submit `gh pr view` to power the warning.
    pub current_pr_head: Option<String>,
    /// Extended PR metadata rendered at the top of the diff view. Populated in PR mode.
    pub pr_info: Option<crate::forge::traits::PullRequestInfo>,
    /// Built PR-info panel rows, reused until the width, PR metadata or theme
    /// changes (see `ui::pr_info_panel::pr_info_display_lines`).
    pub(crate) pr_info_rows_cache:
        std::cell::RefCell<Option<crate::ui::pr_info_panel::PrInfoRowsCache>>,
    /// Settings handed to every forge backend this app creates. Configured
    /// before the first direct PR load.
    pub forge_backend_options: ForgeBackendOptions,

    pub should_quit: bool,
    /// Set by `Ctrl-l` or a terminal resize. The main loop takes it before the
    /// next draw and clears the screen, so ratatui repaints every cell instead
    /// of only the ones that changed since the last frame.
    full_redraw_pending: bool,
    pub dirty: bool,
    pub message: Option<Message>,
    pub pending_confirm: Option<ConfirmAction>,
    pub supports_keyboard_enhancement: bool,
    pub show_file_list: bool,
    /// Opt-in diff-focused presentation. Hides the brand header, the idle
    /// status/key-hint footer contents, and the diff panel frame, and opens
    /// on the first file. File-list visibility stays on `show_file_list`.
    pub minimal_ui: bool,
    /// Minimal mode's first-file landing, waiting for a render to measure
    /// the diff viewport. Row heights (a wrapped PR description, review
    /// comments) depend on its width, so the landing offset is only right
    /// once it is known.
    pub pending_minimal_ui_start: bool,
    pub file_list_position: FileListPosition,
    pub compact_folders: bool,
    /// `true` when the session was opened via `--all-files`. Drives the
    /// `PRISTINE · N files` chip in the status bar and prevents that chip
    /// from showing in the regular `--file <dir>` directory mode.
    pub is_pristine_mode: bool,
    /// Repository root for `.tuicrignore`/`.gitignore` matching in
    /// `--all-files` mode, whose backend root is the launch directory.
    pub pristine_repo_root: Option<PathBuf>,
    /// `true` when single-file view is active. Renders only the currently
    /// focused file in the diff panel instead of the continuous-scroll
    /// concatenation. Toggled via `:focus` or `<leader>f`.
    pub is_single_file_view: bool,
    /// Deferred startup snap to the current file after single-file view is
    /// enabled before the first render measures the viewport width.
    pub pending_single_file_view_start: bool,
    /// A collapsed file (reviewed, generated, or collapsed with `Space`) whose
    /// body is temporarily expanded after opening a comment from the summary
    /// view. The persisted reviewed marker is left untouched; this is only a
    /// presentation override for continuous view.
    pub revealed_reviewed_file: Option<PathBuf>,
    /// A reviewed hunk whose body is temporarily expanded after opening a
    /// comment from the summary view. The persisted reviewed marker is left
    /// untouched; this is only a presentation override.
    pub revealed_reviewed_hunk: Option<(PathBuf, String)>,
    /// Set when `j` (or down arrow) tries to overflow past the last line
    /// of the current file in single-file view. The first overflow press
    /// arms the flag and parks the cursor on max; a deliberate second
    /// press then walks to the next file. Reset by any cursor move that
    /// isn't a continuing overflow attempt.
    pub primed_walk_next: bool,
    /// Symmetric inverse of [`primed_walk_next`]: armed by an underflow
    /// `k` press at the first line of the current file in single-file
    /// view; consumed by a second underflow press to walk to the
    /// previous file.
    pub primed_walk_prev: bool,
    /// Set when the Down arrow / `j` key is released after
    /// `primed_walk_next` was armed. The walk consumes only when both
    /// flags are true so held-key auto-repeat (Press, Repeat, Repeat...)
    /// never satisfies the gate. Only meaningful on terminals that
    /// support kitty `REPORT_EVENT_TYPES`; on others Release events are
    /// never emitted, so the walk is off and j/k stop at the file's edges
    /// (see `supports_keyboard_enhancement` in `cursor_down`).
    pub down_released_since_arm: bool,
    /// Symmetric inverse of [`down_released_since_arm`] for the prev-file
    /// walk gate.
    pub up_released_since_arm: bool,
    pub cursor_line_highlight: bool,
    pub leader_key: char,
    /// The key bindings in effect.
    pub keymap: crate::input::Keymap,
    /// Keys typed so far of an unfinished sequence such as `z` or `<leader>`.
    /// Cleared in place between sequences, so it allocates once.
    pub pending_keys: Vec<crate::input::KeyChord>,
    pub scroll_offset: usize,
    /// Where `]`/`[` and `}`/`{` leave their target in the viewport (config
    /// `hunk_jump_align`, default `Visible`).
    pub hunk_jump_align: HunkJumpAlign,
    /// Lines scrolled per vertical mouse wheel tick (config
    /// `mouse_scroll_lines`, default 3).
    pub mouse_scroll_lines: usize,
    pub file_list_area: Option<ratatui::layout::Rect>,
    pub comment_navigator_area: Option<ratatui::layout::Rect>,
    pub diff_area: Option<ratatui::layout::Rect>,
    /// Inner content rect of the file list panel; populated during render.
    pub file_list_inner_area: Option<ratatui::layout::Rect>,
    /// Inner content rect of the comment navigator panel; populated during render.
    pub comment_navigator_inner_area: Option<ratatui::layout::Rect>,
    /// Inner content rect of the diff panel; populated during render.
    pub diff_inner_area: Option<ratatui::layout::Rect>,
    /// Inner content rect of the commit list panel (full-screen picker or inline selector);
    /// populated during render.
    pub commit_list_inner_area: Option<ratatui::layout::Rect>,
    /// Visual-row -> annotation-index map for the diff viewport. Wrapped
    /// logical lines repeat their annotation index across multiple rows.
    pub diff_row_to_annotation: Vec<usize>,
    pub expanded_dirs: HashSet<String>,
    /// Stores lines expanded downward from the upper boundary of each gap
    pub expanded_top: HashMap<GapId, Vec<DiffLine>>,
    /// Stores lines expanded upward from the lower boundary of each gap (in ascending line order)
    pub expanded_bottom: HashMap<GapId, Vec<DiffLine>>,
    /// Index lookup for known line counts in the current diff.
    pub file_line_count_cache: HashMap<usize, u32>,
    line_counts: annotations::LineCounts,
    /// Base/head of the range diff that has landed, if narrower than the PR.
    applied_pr_context: Option<(String, String)>,
    /// Cached annotations describing what each rendered line represents
    pub line_annotations: Vec<AnnotatedLine>,
    navigation_index: NavigationIndex,
    /// Last tree row selected by diff navigation, paired with its file index.
    cursor_tree_selection: Option<(usize, usize)>,
    /// Hunks `color_visible_hunks` already visited, as `(file_idx, hunk_idx)`
    /// so that they aren't re-colored.
    /// Cleared by `rebuild_annotations`, which runs whenever the diff is replaced.
    pub colored_hunks: HashSet<(usize, usize)>,
    /// Changed-word ranges per line of each visible hunk, keyed like
    /// `colored_hunks` and filled by the same pass. `Arc` so a renderer can
    /// hold a hunk's entry while it borrows the rest of `App`.
    /// Each entry carries the `content_hash` of the file it was computed
    /// from and is ignored once that no longer matches. It is not cleared by
    /// `rebuild_annotations`: renderers call that mid-frame on a width change
    /// (`sync_viewport_width`), which would drop the ranges for that frame.
    pub(crate) word_diff_ranges: HashMap<(usize, usize), (u64, HunkChangedRanges)>,
    /// Output to stdout instead of clipboard when exporting
    pub output_to_stdout: bool,
    /// Pending output to print to stdout after TUI exits
    pub pending_stdout_output: Option<String>,
    /// Warning raised as the TUI quits, printed to stderr after teardown.
    pub pending_exit_warning: Option<String>,
    /// Interactive copies still running or waiting.
    pub(crate) clipboard_jobs: clipboard::ClipboardJobs,
    /// Calculated screen position for comment input cursor (col, row) for IME positioning.
    /// Set during render when in Comment mode, None otherwise.
    pub comment_cursor_screen_pos: Option<(u16, u16)>,
    /// During render, the comment input box may introduce lines that have no corresponding
    /// entry in `line_annotations`. This field stores `(box_start, box_len, annotations_replaced)`
    /// where `box_start` is the absolute rendered line index where the input box begins,
    /// `box_len` is the number of rendered lines the input box occupies, and
    /// `annotations_replaced` is how many annotation entries exist for the comment being
    /// edited (0 for a new comment). Used by `is_line_highlighted` to adjust annotation lookups.
    pub comment_input_annotation_offset: Option<(usize, usize, usize)>,
    /// Information about available updates (set by background check)
    pub update_info: Option<UpdateInfo>,
    /// Accumulated digit count for {N}G jump-to-line
    pub pending_count: Option<usize>,
    /// When the first Ctrl+C of "press twice to exit" arrived.
    pub(crate) pending_ctrl_c: Option<Instant>,
    /// Source line from `--line`, applied once after the first render
    /// (when the viewport height is known) so the target can be centered.
    pub pending_start_line: Option<u32>,

    // Inline commit selector state (shown at top of diff view for multi-commit reviews)
    /// CommitInfo for commits in the current review (display order: newest first)
    pub review_commits: Vec<CommitInfo>,
    revision_review: Option<RevisionReview>,
    /// Forge-side commit list for the active PR (display order: newest first).
    /// Empty outside PR mode. Used as the source of truth for resolving a
    /// `commit_selection_range` back to (start_sha, end_sha) when toggling.
    pub pr_commits: Vec<crate::forge::traits::PullRequestCommit>,
    /// Index in `pr_commits`/`review_commits` of the newest commit covered
    /// by the viewer's latest submitted review. Commits at this index and
    /// older get a reviewed marker in the inline selector.
    pub pr_last_reviewed_commit_index: Option<usize>,
    /// In-flight range re-fetch driven by toggling commits in the inline
    /// selector while in PR mode. Drives a spinner in the status bar.
    pub pr_range_reload_state: Option<PrRangeReloadRequest>,
    /// Background-thread channel for the active range re-fetch.
    pub pr_range_reload_rx: Option<std::sync::mpsc::Receiver<PrRangeReloadEvent>>,
    /// Whether the inline commit selector panel is visible
    pub show_commit_selector: bool,
    /// Config `show_commits`: whether a newly opened multi-commit review
    /// shows the commit pane. `show_commit_selector` is the current review's
    /// visibility, which `<leader>s` / `:set commits!` toggle.
    pub show_commits_on_open: bool,
    /// Display order for the inline commit selector (presentation only).
    pub commit_order: CommitOrder,
    /// Which commits are selected when a multi-commit review first opens.
    pub commit_selection_start: CommitSelectionStart,
    /// Configured `pr_comments_visibility` default for fresh PR sessions;
    /// a persisted session restores its own value.
    pub initial_comments_visibility: Option<crate::forge::remote_comments::PrCommentsVisibility>,
    /// The tree's real staged/unstaged status as of the last time the
    /// working-tree rows were built or refreshed. Git shows both rows even
    /// when a side is empty, and this is how the row renderer knows to dim an
    /// empty one. `None` when no status was read.
    pub worktree_status: Option<VcsChangeStatus>,
    /// Cached individual/subrange diffs keyed by (start_idx, end_idx) into review_commits
    pub commit_diff_cache: HashMap<(usize, usize), Vec<DiffFile>>,
    /// Files on screen whose diff of several commits shows reviewed because
    /// each commit's own diff is (`refresh_selection_reviewed`): display path
    /// to the content hash it holds for.
    pub(in crate::app) selection_reviewed: HashMap<PathBuf, u64>,
    /// Full-range (every commit) diff cache, used to restore the widened view
    pub range_diff_files: Option<Vec<DiffFile>>,
    /// Saved inline selection range when entering full commit select mode via :commits
    pub saved_inline_selection: Option<(usize, usize)>,
    /// True when the full-screen target selector was opened from an active review
    /// (`:commits`, `:prs`, `:sessions`), so `Esc` can return to it.
    pub(crate) selector_opened_from_review: bool,
    /// Path filter for scoping diff to a specific file or directory
    pub path_filter: Option<String>,
    /// Resolved `[export]` settings shaping the generated review markdown.
    pub export: ExportConfig,
    /// Whether files `.gitattributes` marks as code-generated have their diff
    /// body hidden. Seeded from `[generated] collapse`, flipped at runtime by
    /// `:set generated!`. On by default.
    pub collapse_generated: bool,
    /// Whether generated files count toward review progress. Seeded from
    /// `[generated] count`, which defaults to true. Independent of
    /// `collapse_generated`: expanding a generated file to peek at it must
    /// not add it to the denominator.
    pub count_generated: bool,
    /// Diff files that `.gitattributes` marks as code-generated, keyed by
    /// display path.
    ///
    /// Path-keyed rather than index-keyed because reloads, watch ticks, and
    /// commit-selection changes all replace `diff_files` wholesale and shift
    /// every index. Empty whenever detection is disabled, which is what lets
    /// the render path short-circuit for free.
    pub generated_files: HashSet<PathBuf>,
    /// Per-file collapse override set with `Space`, taking precedence over
    /// the reviewed/generated defaults `should_collapse_file` would otherwise
    /// derive. Keyed by path rather than index so it survives the reloads
    /// and commit-selection changes that replace `diff_files` wholesale.
    pub collapse_override: HashMap<PathBuf, CollapseOverride>,
    /// Display paths already looked up in `.gitattributes`.
    ///
    /// Doubles as the staleness test for detection: a diff file set with no
    /// unprobed path needs no work, which is how `rebuild_annotations` can
    /// keep detection current without every `diff_files` assignment having to
    /// remember to trigger it. Cleared on explicit reload so an edited
    /// `.gitattributes` takes effect.
    pub generated_probed: HashSet<PathBuf>,
    /// Attributes source for the cached paths, including no matching checkout.
    pub generated_root: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommentTypeDefinition {
    pub id: String,
    pub label: String,
    pub definition: Option<String>,
    pub color: Option<Color>,
}

/// Resolved `[TYPE]` text for a comment type: the configured label uppercased,
/// else the uppercased id. Empty for [`CommentType::None`] so callers omit the
/// tag. The single resolver behind the TUI, export and forge submit labels.
pub fn resolve_comment_type_label(
    comment_type: &crate::model::CommentType,
    comment_types: &[CommentTypeDefinition],
) -> String {
    if comment_type.is_none() {
        return String::new();
    }
    match comment_types
        .iter()
        .find(|definition| definition.id == comment_type.id())
    {
        Some(definition) => definition.label.to_ascii_uppercase(),
        None => comment_type.as_str(),
    }
}

/// The configured label as written, else the id. Empty for
/// [`CommentType::None`]. Feeds `{label}` in `forge.comment_type_format`.
pub fn resolve_comment_type_raw_label(
    comment_type: &crate::model::CommentType,
    comment_types: &[CommentTypeDefinition],
) -> String {
    if comment_type.is_none() {
        return String::new();
    }
    match comment_types
        .iter()
        .find(|definition| definition.id == comment_type.id())
    {
        Some(definition) => definition.label.clone(),
        None => comment_type.id().to_string(),
    }
}

#[derive(Default)]
pub struct FileListState {
    pub list_state: ratatui::widgets::ListState,
    pub scroll_x: usize,
    pub viewport_width: usize,    // Set during render
    pub viewport_height: usize,   // Set during render
    pub max_content_width: usize, // Set during render
}

impl FileListState {
    pub fn selected(&self) -> usize {
        self.list_state.selected().unwrap_or(0)
    }

    pub fn select(&mut self, index: usize) {
        self.list_state.select(Some(index));
    }

    pub fn scroll_left(&mut self, cols: usize) {
        self.scroll_x = self.scroll_x.saturating_sub(cols);
    }

    pub fn scroll_right(&mut self, cols: usize) {
        let max_scroll_x = self.max_content_width.saturating_sub(self.viewport_width);
        self.scroll_x = (self.scroll_x.saturating_add(cols)).min(max_scroll_x);
    }
}

#[derive(Default)]
pub struct CommentNavigatorState {
    pub list_state: ratatui::widgets::ListState,
    pub scroll_x: usize,
    pub viewport_width: usize,    // Set during render
    pub viewport_height: usize,   // Set during render
    pub max_content_width: usize, // Set during render
}

impl CommentNavigatorState {
    pub fn selected(&self) -> usize {
        self.list_state.selected().unwrap_or(0)
    }

    pub fn select(&mut self, index: usize) {
        self.list_state.select(Some(index));
    }

    pub fn scroll_left(&mut self, cols: usize) {
        self.scroll_x = self.scroll_x.saturating_sub(cols);
    }

    pub fn scroll_right(&mut self, cols: usize) {
        let max_scroll_x = self.max_content_width.saturating_sub(self.viewport_width);
        self.scroll_x = (self.scroll_x.saturating_add(cols)).min(max_scroll_x);
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommentNavigatorKey {
    Review {
        comment_idx: usize,
    },
    File {
        file_idx: usize,
        comment_idx: usize,
    },
    Line {
        file_idx: usize,
        line: u32,
        side: LineSide,
        comment_idx: usize,
    },
    Remote {
        thread_idx: usize,
    },
    RemoteReview {
        summary_idx: usize,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommentNavigatorKind {
    Local(CommentType),
    Remote { muted: bool },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommentNavigatorItem {
    pub key: CommentNavigatorKey,
    pub kind: CommentNavigatorKind,
    pub target_annotation: usize,
    pub path: Option<String>,
    pub line: Option<u32>,
    pub side: Option<LineSide>,
    /// Author of the underlying comment — the local commenter for local items,
    /// or the root comment's author for remote threads. `None` only when the
    /// forge did not attach an author (e.g. deleted user).
    pub author: Option<String>,
}

#[derive(Debug, Default)]
pub struct DiffState {
    pub scroll_offset: usize,
    pub scroll_x: usize,
    pub cursor_line: usize,
    pub current_file_idx: usize,
    pub viewport_height: usize,
    pub viewport_width: usize,
    pub max_content_width: usize,
    pub wrap_lines: bool,
    /// Number of logical lines that fit in the viewport (set during render).
    /// When wrapping is enabled, this accounts for lines expanding to multiple visual rows.
    pub visible_line_count: usize,
}

impl DiffState {
    /// Number of logical lines that fit in the viewport. Uses the render-computed
    /// `visible_line_count` (which accounts for line wrapping), falling back to
    /// `viewport_height` before the first render.
    pub fn effective_visible_lines(&self) -> usize {
        if self.visible_line_count > 0 {
            self.visible_line_count
        } else {
            self.viewport_height.max(1)
        }
    }

    /// Minimum number of lines kept between the cursor and the viewport edge
    /// (equivalent to vim's `scrolloff`). Must be strictly less than half the
    /// viewport to guarantee a stable free zone after centering (zz).
    pub fn effective_scroll_margin(&self, scroll_offset: usize) -> usize {
        scroll_offset.min((self.effective_visible_lines() / 2).saturating_sub(1))
    }
}

/// Which file-tree prompt is currently collecting input. All three share
/// one draft buffer because only one can be open at a time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileTreePrompt {
    /// `i` — keep only files whose path matches (regex).
    Include,
    /// `e` — drop files whose path matches (regex).
    Exclude,
    /// `/` — jump the tree selection to a matching file (substring).
    Search,
}

impl FileTreePrompt {
    /// Prefix shown before the buffer in the prompt line, mirroring the
    /// key that opened it.
    pub fn sigil(self) -> char {
        match self {
            FileTreePrompt::Include => 'i',
            FileTreePrompt::Exclude => 'e',
            FileTreePrompt::Search => '/',
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            FileTreePrompt::Include => "include",
            FileTreePrompt::Exclude => "exclude",
            FileTreePrompt::Search => "search",
        }
    }
}

/// An in-progress prompt. `Some` in `FileTreeFilter::draft` makes the file
/// tree a text-input sub-state of `InputMode::Normal`, the same way
/// `pr_filter_draft` does for the target selector.
#[derive(Debug, Clone)]
pub struct FileTreeDraft {
    pub prompt: FileTreePrompt,
    pub buffer: String,
}

/// An applied regex filter plus the pattern the user typed, kept so the
/// prompt can be reopened pre-seeded and the UI can echo the source.
pub struct FilePattern {
    pub source: String,
    pub regex: regex::Regex,
}

/// Include/exclude/search state for the file tree. Filters narrow both the
/// tree and the diff pane (see `App::file_passes_filter`); search only moves
/// the tree selection.
pub struct FileTreeFilter {
    pub include: Option<FilePattern>,
    pub exclude: Option<FilePattern>,
    /// Applied `/` query. Persists after the prompt closes so `n`/`N` can
    /// keep stepping matches.
    pub search: Option<String>,
    pub draft: Option<FileTreeDraft>,
    /// False hides files marked reviewed from the tree and the diff (`H`,
    /// `:set noreviewed`, config `show_reviewed`).
    pub show_reviewed: bool,
}

impl Default for FileTreeFilter {
    /// Hand-written because `show_reviewed` defaults to *true*: a derived
    /// `bool` default would silently boot with reviewed files hidden.
    fn default() -> Self {
        Self {
            include: None,
            exclude: None,
            search: None,
            draft: None,
            show_reviewed: true,
        }
    }
}

/// Runtime `:theme` picker state (`InputMode::ThemePicker`).
///
/// `candidates` is the full catalog (built-ins + local `*.toml` themes),
/// built once when the picker opens. `filter` narrows the visible rows by
/// substring; `draft` is the in-progress `/` prompt buffer, the same
/// shape as `FileTreeDraft` -- `Some` steals keyboard input from
/// navigation until it is committed (`Enter`) or discarded (`Esc`).
#[derive(Default)]
pub struct ThemePickerState {
    pub candidates: Vec<String>,
    pub filter: Option<String>,
    pub draft: Option<String>,
    /// Selection + scroll offset into the filtered view. A `ratatui::List`
    /// rendered with this state auto-scrolls to keep the selection visible,
    /// the same pattern as `FileListState`/`CommentNavigatorState`.
    pub list_state: ratatui::widgets::ListState,
    /// Snapshot of the theme active before the picker opened, restored on
    /// `Esc`. `Theme` isn't cheap to identify by name (appearance/dark/light
    /// resolution isn't invertible), so the picker keeps the actual value
    /// rather than a name to re-resolve.
    pub original: Option<Theme>,
    /// Message active before the picker opened, restored with the theme on
    /// `Esc` so preview warnings do not leak past a cancelled selection.
    pub original_message: Option<Message>,
}

impl ThemePickerState {
    /// Indices into `candidates` that survive the applied `filter`
    /// (case-insensitive substring match; empty/absent filter shows all).
    pub fn filtered_indices(&self) -> Vec<usize> {
        match &self.filter {
            None => (0..self.candidates.len()).collect(),
            Some(needle) if needle.is_empty() => (0..self.candidates.len()).collect(),
            Some(needle) => {
                let needle_lower = needle.to_ascii_lowercase();
                self.candidates
                    .iter()
                    .enumerate()
                    .filter(|(_, name)| name.to_ascii_lowercase().contains(&needle_lower))
                    .map(|(idx, _)| idx)
                    .collect()
            }
        }
    }

    /// Index into the filtered view currently highlighted.
    pub fn selected(&self) -> usize {
        self.list_state.selected().unwrap_or(0)
    }

    pub fn select(&mut self, index: usize) {
        self.list_state.select(Some(index));
    }

    /// The candidate name currently highlighted, if any rows are visible.
    pub fn selected_name(&self) -> Option<&str> {
        let filtered = self.filtered_indices();
        filtered
            .get(self.selected())
            .and_then(|idx| self.candidates.get(*idx))
            .map(|s| s.as_str())
    }
}

/// Result of `FilePickerState::filtered_indices`: each surviving
/// candidate's index plus its match positions, ranked best-first.
type FilteredResults = Vec<(usize, Vec<usize>)>;

/// `<leader>p` file picker state (`InputMode::FilePicker`).
///
/// `candidates` pairs each listed file's absolute `diff_files` index with its
/// display path, captured once when the picker opens from the files that pass
/// `App::file_passes_filter`. `draft` is the open `/` prompt, the same shape
/// as `ThemePickerState`'s, but it narrows the list as it is typed and its
/// `Enter` jumps straight to the selected match, so there is no committed
/// filter to keep.
#[derive(Default)]
pub struct FilePickerState {
    pub candidates: Vec<(usize, String)>,
    pub draft: Option<String>,
    /// File highlighted when the draft opened, restored if it is discarded.
    pub file_before_draft: Option<usize>,
    /// Selection + scroll offset into the filtered view.
    pub list_state: ratatui::widgets::ListState,
    /// Cached `(draft, filtered_indices)` results, recomputed only when
    /// `draft` changes. `RefCell` allows caching from the `&self`
    /// `filtered_indices` accessor; invalidated by every draft mutation.
    filter_cache: RefCell<Option<(String, FilteredResults)>>,
}

impl FilePickerState {
    /// Indices into `candidates` that survive the open draft, with match
    /// positions.
    ///
    /// Returns `(candidate_index, match_positions)` pairs. `match_positions`
    /// are character offsets into the candidate's display path that match the
    /// draft, for highlighting.
    ///
    /// With an empty draft every candidate is listed in its original order
    /// with empty match positions.
    /// With a non-empty draft, each candidate is scored with nucleo-matcher
    /// (smart case: uppercase in the draft matches case-sensitively, a
    /// lowercase draft matches case-insensitively); only matches survive,
    /// ranked best-first (ties broken by original index for a stable order).
    pub fn filtered_indices(&self) -> Vec<(usize, Vec<usize>)> {
        let needle = self.draft.as_deref().unwrap_or_default().trim().to_string();
        // Return cached results when the draft hasn't changed.
        if let Some((cached_needle, cached_results)) = self.filter_cache.borrow().as_ref()
            && cached_needle == &needle
        {
            return cached_results.clone();
        }
        let results: Vec<(usize, Vec<usize>)> = if needle.is_empty() {
            (0..self.candidates.len())
                .map(|i| (i, Vec::new()))
                .collect()
        } else {
            // Smart case via `CaseMatching::Smart`: case-sensitive once the
            // draft contains an uppercase letter, case-insensitive otherwise.
            // `Normalization::Smart` only normalizes when every character is
            // already normalized, which is the common (ASCII) case for paths.
            let atom = Atom::new(
                &needle,
                CaseMatching::Smart,
                Normalization::Smart,
                AtomKind::Fuzzy,
                false,
            );
            let mut matcher = Matcher::new(Config::DEFAULT.match_paths());
            let mut buf = Vec::new();
            let mut scored: Vec<(u16, usize, Vec<usize>)> = self
                .candidates
                .iter()
                .enumerate()
                .filter_map(|(idx, (_, path))| {
                    let mut indices = Vec::new();
                    atom.indices(Utf32Str::new(path, &mut buf), &mut matcher, &mut indices)
                        .map(|score| {
                            let positions = indices.into_iter().map(|p| p as usize).collect();
                            (score, idx, positions)
                        })
                })
                .collect();
            scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
            scored
                .into_iter()
                .map(|(_, idx, positions)| (idx, positions))
                .collect()
        };
        *self.filter_cache.borrow_mut() = Some((needle, results.clone()));
        results
    }

    /// Index into the filtered view currently highlighted.
    pub fn selected(&self) -> usize {
        self.list_state.selected().unwrap_or(0)
    }

    pub fn select(&mut self, index: usize) {
        self.list_state.select(Some(index));
    }

    /// The absolute `diff_files` index of the highlighted row, if any rows
    /// are visible.
    pub fn selected_file_idx(&self) -> Option<usize> {
        self.selected_candidate().map(|(file_idx, _)| *file_idx)
    }

    /// The display path of the highlighted row, if any rows are visible.
    pub fn selected_path(&self) -> Option<&str> {
        self.selected_candidate().map(|(_, path)| path.as_str())
    }

    fn selected_candidate(&self) -> Option<&(usize, String)> {
        self.filtered_indices()
            .get(self.selected())
            .and_then(|&(idx, _)| self.candidates.get(idx))
    }
}

#[derive(Debug, Default)]
pub struct HelpState {
    pub scroll_offset: usize,
    pub horizontal_offset: usize,
    pub viewport_height: usize,
    pub viewport_width: usize,
    pub total_lines: usize,    // Set during render
    pub max_line_width: usize, // Set during render
    pub(crate) searchable_lines: Vec<String>,
    pub(crate) last_search_pattern: Option<String>,
    pub(crate) current_match_line: Option<usize>,
}

impl HelpState {
    /// Furthest left column the popup can be panned to, so the widest help
    /// line's tail can still reach the viewport.
    pub(crate) fn max_horizontal_offset(&self) -> usize {
        self.max_line_width.saturating_sub(self.viewport_width)
    }

    pub(crate) fn scroll_right(&mut self, columns: usize) {
        self.horizontal_offset =
            (self.horizontal_offset + columns).min(self.max_horizontal_offset());
    }

    pub(crate) fn scroll_left(&mut self, columns: usize) {
        self.horizontal_offset = self.horizontal_offset.saturating_sub(columns);
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SummaryCommentTarget {
    Review {
        comment_id: String,
    },
    File {
        path: PathBuf,
        comment_id: String,
    },
    Line {
        path: PathBuf,
        line: u32,
        side: LineSide,
        comment_id: String,
    },
}

#[derive(Debug, Default)]
pub struct SummaryState {
    pub selected_comment: usize,
    pub scroll_offset: usize,
    pub viewport_height: usize,
    pub total_lines: usize, // Set during render
    /// Exclusive rendered-line ranges for each pending comment.
    pub comment_ranges: Vec<(usize, usize)>,
    /// Stable deletion identities, including comments without a jump target.
    pub comment_ids: Vec<String>,
    /// Stable jump targets in the same order as `comment_ranges`.
    /// A target is absent when the comment is hidden by the current diff,
    /// commit selection, or file-tree filters.
    pub targets: Vec<Option<SummaryCommentTarget>>,
    pub(crate) selection_needs_scroll: bool,
}

#[derive(Clone, Copy, Default)]
struct DiffLoadOptions<'a> {
    path_filter: Option<&'a str>,
    staged_markers: bool,
}

/// Settings captured at startup and replayed by the diff-watch worker when
/// it opens its own backend and reloads the diff.
#[derive(Debug, Clone, PartialEq, Eq)]
struct VcsOpenOptions {
    git_backend_preference: GitBackendPreference,
    diff_whitespace_mode: DiffWhitespaceMode,
    include_untracked: bool,
    staged_markers: bool,
}

impl VcsOpenOptions {
    fn diff_options(&self) -> crate::vcs::VcsDiffOptions {
        crate::vcs::VcsDiffOptions {
            whitespace_mode: self.diff_whitespace_mode.clone(),
            include_untracked: self.include_untracked,
        }
    }

    fn load_options<'a>(&self, path_filter: Option<&'a str>) -> DiffLoadOptions<'a> {
        DiffLoadOptions {
            path_filter,
            staged_markers: self.staged_markers,
        }
    }
}

impl Default for VcsOpenOptions {
    /// What every non-Git start uses: `--file`, `--all-files`, and PR reviews
    /// never reopen a backend, so their options are never read.
    fn default() -> Self {
        Self {
            git_backend_preference: GitBackendPreference::Libgit2,
            diff_whitespace_mode: DiffWhitespaceMode::default(),
            include_untracked: true,
            staged_markers: false,
        }
    }
}

#[derive(Clone)]
struct RevisionReview {
    // Reloads use the original base when fetching the same commits.
    range: ResolvedRevisionRange<'static>,
    draft_paths: Vec<PathBuf>,
    /// The expression the user passed to `-r`, kept so `:reload` can resolve
    /// it again after HEAD advances. `None` for sessions reconstructed from
    /// disk, where only the resolved commits are known.
    spec: Option<String>,
}

/// Result of re-resolving the `-r` expression on `:reload`.
pub(crate) enum RevisionRefresh {
    /// The active review was not opened from a revision expression.
    NotApplicable,
    /// The expression still names the same commits and diff boundary.
    Unchanged,
    /// The range moved and the review was reloaded in place.
    Reloaded {
        file_count: usize,
        invalidated: usize,
        added_commits: usize,
    },
}

pub struct AppStartupOptions<'a> {
    pub revisions: Option<&'a str>,
    pub working_tree: bool,
    pub path_filter: Option<&'a str>,
    pub file_path: Option<&'a str>,
    /// Whole-repo annotation mode (`--all-files`). Mutually exclusive with
    /// the other selectors; the binary validates that before reaching here.
    pub all_files: bool,
    /// Settings handed to every forge backend, including the one that loads
    /// a pull request named on the command line.
    pub forge_backend_options: ForgeBackendOptions,
    /// Configured `pr_comments_visibility` default for fresh PR sessions.
    pub pr_comments_visibility: Option<crate::forge::remote_comments::PrCommentsVisibility>,
    pub git_backend_preference: GitBackendPreference,
    pub diff_whitespace_mode: DiffWhitespaceMode,
    /// Whether untracked files are included in working-tree / unstaged diffs.
    pub include_untracked: bool,
    /// Whether combined Git working-tree diffs mark staged and unstaged lines.
    pub staged_markers: bool,
    /// Which commits are selected when a multi-commit review first opens.
    pub commit_selection: CommitSelectionStart,
    /// Direct PR target (`tuicr pr <target>`). Mutually exclusive with the
    /// other selectors above; the binary validates that before reaching here.
    pub pr_target: Option<&'a str>,
    /// `tuicr pr` without a target: open the PR for the checkout's current
    /// branch. Mutually exclusive with `pr_target`.
    pub pr_current_branch: bool,
    /// `--repo-url` or `--remote` override for PR operations, resolved into a
    /// `ForgeRepository`. When `Some`, the canonical resolver short-circuits
    /// the `gh api` parent lookup and uses this value directly.
    pub repo_url_override: Option<ForgeRepository>,
    /// Unified diff piped in on stdin (`pager.diff = tuicr`).
    pub stdin_diff: Option<&'a str>,
}

impl AppStartupOptions<'_> {
    /// Keep the local diff settings after startup for subsequent loads.
    fn vcs_open_options(&self) -> VcsOpenOptions {
        VcsOpenOptions {
            git_backend_preference: self.git_backend_preference,
            diff_whitespace_mode: self.diff_whitespace_mode.clone(),
            include_untracked: self.include_untracked,
            staged_markers: self.staged_markers,
        }
    }
}

mod annotations;
mod clipboard;
mod coloring;
mod comment_vim;
mod comments;
mod commits;
mod diff_load;
mod editor_target;
mod file_filter;
mod file_picker;
mod gaps;
mod generated;
mod hunk_keys;
mod init;
mod modes;
mod navigation;
use navigation::NavigationIndex;
mod pr;
mod reviewed;
mod search;
mod session;
pub mod sessions_tab;
mod submit;
mod theme_picker;
mod tree;
mod visual;

#[cfg(test)]
mod tests;
