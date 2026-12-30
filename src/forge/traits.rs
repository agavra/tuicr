use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

use crate::error::{Result, TuicrError};
use crate::forge::remote_comments::RemoteReviewThread;
use crate::forge::submit::SubmitEvent;
use crate::model::{DiffLine, FilePatch, FileStatus};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ForgeKind {
    GitHub,
    GitLab,
    /// Gitea and Forgejo (including Codeberg), reached through the `tea` CLI.
    Gitea,
    /// Bitbucket Cloud only. Data Center speaks an unrelated REST 1.0 API and
    /// is rejected during remote-URL parsing.
    Bitbucket,
    #[serde(rename = "azure_devops")]
    AzureDevOps,
    /// Self-hosted Gerrit Code Review. A Gerrit *change* takes the place of a
    /// pull request and its numeric change number is the PR number.
    Gerrit,
}

impl ForgeKind {
    /// Brand name as users expect to see it, for messages and export headers.
    pub fn display_name(self) -> &'static str {
        match self {
            ForgeKind::GitHub => "GitHub",
            ForgeKind::GitLab => "GitLab",
            ForgeKind::Gitea => "Gitea/Forgejo",
            ForgeKind::Bitbucket => "Bitbucket",
            ForgeKind::AzureDevOps => "Azure DevOps",
            ForgeKind::Gerrit => "Gerrit",
        }
    }

    /// Lowercase badge shown on remote threads and review summaries
    /// (`[gitlab @dave]`); diff search matches against the same text.
    pub fn badge_label(self) -> &'static str {
        match self {
            ForgeKind::GitHub => "github",
            ForgeKind::GitLab => "gitlab",
            ForgeKind::Gitea => "gitea/forgejo",
            ForgeKind::Bitbucket => "bitbucket",
            ForgeKind::AzureDevOps => "azure",
            ForgeKind::Gerrit => "gerrit",
        }
    }

    /// PR list scopes this forge can query, in the order `r` steps through
    /// them in the selector's Pull Requests tab. `Open` always comes first.
    pub fn pr_list_scopes(self) -> &'static [PullRequestListScope] {
        match self {
            // Only GitHub tells a personal review request apart from one
            // made through a team the user belongs to.
            ForgeKind::GitHub => &[
                PullRequestListScope::Open,
                PullRequestListScope::ReviewRequested,
                PullRequestListScope::PersonallyRequested,
            ],
            ForgeKind::GitLab
            | ForgeKind::Gitea
            | ForgeKind::Bitbucket
            | ForgeKind::AzureDevOps
            | ForgeKind::Gerrit => &[
                PullRequestListScope::Open,
                PullRequestListScope::ReviewRequested,
            ],
        }
    }

    /// A request-changes vote may go out with no comments. These forges cast
    /// the vote as its own call after the comments, so a retry after a
    /// partial submit (which locks the comments that landed) can still vote.
    /// GitHub rejects an empty request-changes review.
    pub fn allows_bare_request_changes(self) -> bool {
        match self {
            ForgeKind::GitLab | ForgeKind::Bitbucket | ForgeKind::AzureDevOps => true,
            ForgeKind::GitHub | ForgeKind::Gitea | ForgeKind::Gerrit => false,
        }
    }

    /// Info string of a suggestion fence spanning `lines_above` lines above
    /// the anchor: `"suggestion"`, or GitLab's `"suggestion:-N+0"`.
    /// `Err(max)` when the forge caps the span (GitLab: 100).
    pub fn suggestion_fence_info(self, lines_above: u32) -> std::result::Result<String, u32> {
        const GITLAB_MAX_LINES_ABOVE: u32 = 100;
        match self {
            ForgeKind::GitLab if lines_above > GITLAB_MAX_LINES_ABOVE => {
                Err(GITLAB_MAX_LINES_ABOVE)
            }
            ForgeKind::GitLab => Ok(format!("suggestion:-{lines_above}+0")),
            ForgeKind::GitHub
            | ForgeKind::Gitea
            | ForgeKind::Bitbucket
            | ForgeKind::AzureDevOps
            | ForgeKind::Gerrit => Ok("suggestion".to_string()),
        }
    }

    /// The forge applies `forge.pr_search` to the review-requested scope in
    /// place of its built-in review-request query (GitHub).
    pub fn supports_custom_pr_search(self) -> bool {
        match self {
            ForgeKind::GitHub => true,
            ForgeKind::GitLab
            | ForgeKind::Gitea
            | ForgeKind::Bitbucket
            | ForgeKind::AzureDevOps
            | ForgeKind::Gerrit => false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForgeRepository {
    pub kind: ForgeKind,
    pub host: String,
    pub owner: String,
    pub name: String,
}

impl ForgeRepository {
    pub fn github(
        host: impl Into<String>,
        owner: impl Into<String>,
        name: impl Into<String>,
    ) -> Self {
        Self {
            kind: ForgeKind::GitHub,
            host: host.into(),
            owner: owner.into(),
            name: name.into(),
        }
    }

    pub fn gitlab(
        host: impl Into<String>,
        owner: impl Into<String>,
        name: impl Into<String>,
    ) -> Self {
        Self {
            kind: ForgeKind::GitLab,
            host: host.into(),
            owner: owner.into(),
            name: name.into(),
        }
    }

    /// Gitea repositories are always `<owner>/<repo>` — no nested groups.
    pub fn gitea(
        host: impl Into<String>,
        owner: impl Into<String>,
        name: impl Into<String>,
    ) -> Self {
        Self {
            kind: ForgeKind::Gitea,
            // `codeberg.org.` is the same host as `codeberg.org`; keep one
            // canonical form so session identity does not split on the dot.
            host: host.into().trim_end_matches('.').to_string(),
            owner: owner.into(),
            name: name.into(),
        }
    }

    /// `owner` carries the Bitbucket Cloud workspace.
    pub fn bitbucket(
        host: impl Into<String>,
        owner: impl Into<String>,
        name: impl Into<String>,
    ) -> Self {
        Self {
            kind: ForgeKind::Bitbucket,
            host: host.into(),
            owner: owner.into(),
            name: name.into(),
        }
    }

    /// Build an Azure DevOps repository coordinate.
    ///
    /// Azure repos live under `organization/project/repository` — one level
    /// deeper than GitHub/GitLab. We pack `organization/project` into `owner`
    /// (the same trick GitLab uses for nested subgroups) and keep `name` as the
    /// bare repository. `crate::forge::azure::az::azure_coords` splits `owner`
    /// back into `(organization, project)`.
    pub fn azure(
        host: impl Into<String>,
        owner: impl Into<String>,
        name: impl Into<String>,
    ) -> Self {
        Self {
            kind: ForgeKind::AzureDevOps,
            host: host.into(),
            owner: owner.into(),
            name: name.into(),
        }
    }

    /// Build a Gerrit repository coordinate from a project path.
    ///
    /// Gerrit has no owner/repo split: a project is a single path such as
    /// `myrepo` or `platform/frameworks/base`. We keep the last segment in
    /// `name` and the parent path in `owner` — the same packing Azure DevOps
    /// uses for `org/project`, so PR slugs round-trip through
    /// [`crate::slug::PrSlug`]. A single-segment project has no parent, and an
    /// empty `owner` would produce the unparseable slug `ge:/repo/pr/1`, so it
    /// falls back to the host. [`crate::forge::gerrit::api::gerrit_project`]
    /// reverses the packing.
    pub fn gerrit(host: impl Into<String>, project: impl Into<String>) -> Self {
        let host = host.into();
        let project = project.into();
        let (owner, name) = match project.rsplit_once('/') {
            Some((parent, last)) if !parent.is_empty() && !last.is_empty() => {
                (parent.to_string(), last.to_string())
            }
            _ => (host.clone(), project),
        };
        Self {
            kind: ForgeKind::Gerrit,
            host,
            owner,
            name,
        }
    }

    pub fn slug(&self) -> String {
        format!("{}/{}", self.owner, self.name)
    }

    pub fn display_name(&self) -> String {
        if self.kind == ForgeKind::Gerrit {
            // `owner` mirrors the host for single-segment projects, so the
            // generic `host/owner/name` shape would repeat it.
            return format!(
                "{}/{}",
                self.host,
                crate::forge::gerrit::api::gerrit_project(self)
            );
        }
        if self.host == "github.com"
            || self.host == "gitlab.com"
            || self.host == "bitbucket.org"
            || self.host == "dev.azure.com"
            || self.host == "gitea.com"
        {
            self.slug()
        } else {
            format!("{}/{}", self.host, self.slug())
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PullRequestTarget {
    pub repository: Option<ForgeRepository>,
    pub number: u64,
    pub original: String,
}

impl PullRequestTarget {
    pub fn number(number: u64, original: impl Into<String>) -> Self {
        Self {
            repository: None,
            number,
            original: original.into(),
        }
    }

    pub fn with_repository(
        repository: ForgeRepository,
        number: u64,
        original: impl Into<String>,
    ) -> Self {
        Self {
            repository: Some(repository),
            number,
            original: original.into(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PullRequestListScope {
    #[default]
    Open,
    /// PRs requesting the user's review, directly or through a team.
    ReviewRequested,
    /// PRs requesting the user's review by name, excluding team requests.
    /// Only offered where `ForgeKind::pr_list_scopes` lists it.
    PersonallyRequested,
}

impl PullRequestListScope {
    /// The scope after this one in `forge`'s cycle, wrapping back to `Open`.
    /// A scope the forge does not list also falls back to `Open`.
    pub fn next_for(self, forge: ForgeKind) -> Self {
        let scopes = forge.pr_list_scopes();
        scopes
            .iter()
            .position(|scope| *scope == self)
            .and_then(|idx| scopes.get(idx + 1))
            .copied()
            .unwrap_or(Self::Open)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Open => "all",
            Self::ReviewRequested => "requested",
            Self::PersonallyRequested => "requested (me)",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequestListQuery {
    pub repository: ForgeRepository,
    pub already_loaded: usize,
    pub page_size: usize,
    pub scope: PullRequestListScope,
    /// GitHub `gh pr list --search` value for the
    /// [`PullRequestListScope::ReviewRequested`] scope. Other forges leave it
    /// unread. `None` or a blank string keeps `review-requested:@me`.
    pub search: Option<String>,
}

impl PullRequestListQuery {
    pub fn first_page(repository: ForgeRepository, page_size: usize) -> Self {
        Self::first_page_with_scope(repository, page_size, PullRequestListScope::Open)
    }

    pub fn first_page_with_scope(
        repository: ForgeRepository,
        page_size: usize,
        scope: PullRequestListScope,
    ) -> Self {
        Self {
            repository,
            already_loaded: 0,
            page_size,
            scope,
            search: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PullRequestSummary {
    pub repository: ForgeRepository,
    pub number: u64,
    pub title: String,
    pub author: Option<String>,
    pub head_ref_name: String,
    pub base_ref_name: String,
    pub updated_at: Option<DateTime<Utc>>,
    /// Committer date of the newest commit. Unlike `updated_at`, it moves
    /// only when the code does (a rebase counts). Only GitHub fills it; the
    /// row omits it when `None`.
    #[serde(default)]
    pub last_commit_at: Option<DateTime<Utc>>,
    pub url: String,
    pub state: String,
    pub is_draft: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PagedPullRequests {
    pub pull_requests: Vec<PullRequestSummary>,
    pub has_more: bool,
    pub total_loaded: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PullRequestDetails {
    pub repository: ForgeRepository,
    pub number: u64,
    pub title: String,
    pub url: String,
    pub state: String,
    pub is_draft: bool,
    pub author: Option<String>,
    pub head_ref_name: String,
    pub base_ref_name: String,
    pub head_sha: String,
    /// The commit the displayed patch's **old side** lives at — the merge
    /// base, not the base branch tip.
    ///
    /// For three-dot PR diffs, `ForgeContextProvider`, PR editor snapshots,
    /// and the `pr_range_sha_pair` fallback parent all need this revision.
    /// Backends that natively report a branch tip correct it via
    /// `ForgeBackend::resolve_diff_base_sha`, applied once in `fetch_pr_data`.
    ///
    /// One consumer wants this field for a second reason: GitLab embeds it as
    /// `base_sha` in inline-comment position payloads (`glab.rs`). Those two
    /// meanings coincide today only because GitLab's `diff_refs.base_sha` is
    /// already the merge base. A backend where the diff's old-side revision
    /// and the comment-position anchor differ must not reuse this field for
    /// both — split them rather than picking one and hoping.
    pub base_sha: String,
    pub body: String,
    pub updated_at: Option<DateTime<Utc>>,
    pub closed: bool,
    pub merged_at: Option<DateTime<Utc>>,
    /// GitLab diff start SHA for inline comment position anchoring.
    /// None for GitHub; populated from `diff_refs.start_sha` for GitLab.
    #[serde(default)]
    pub diff_start_sha: Option<String>,
}

impl PullRequestDetails {
    pub fn is_read_only(&self) -> bool {
        self.closed || self.merged_at.is_some()
    }

    pub fn read_only_reason(&self) -> Option<&'static str> {
        if self.merged_at.is_some() {
            Some("merged")
        } else if self.closed {
            Some("closed")
        } else {
            None
        }
    }
}

/// Stable identity for a PR review session.
///
/// Sessions are keyed by forge kind + host + owner/repo + PR number + head
/// SHA per the spec. Two opens of the same PR at the same head SHA must
/// produce equal keys so persistence reattaches local comments and reviewed
/// markers; a PR that advances to a new head opens a new session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrSessionKey {
    pub repository: ForgeRepository,
    pub number: u64,
    pub head_sha: String,
}

impl PrSessionKey {
    pub fn new(repository: ForgeRepository, number: u64, head_sha: impl Into<String>) -> Self {
        Self {
            repository,
            number,
            head_sha: head_sha.into(),
        }
    }

    pub fn from_details(details: &PullRequestDetails) -> Self {
        Self::new(
            details.repository.clone(),
            details.number,
            details.head_sha.clone(),
        )
    }

    /// Short, human-recognizable head SHA prefix used in filenames and UI.
    pub fn short_head(&self) -> String {
        self.head_sha
            .chars()
            .take(8.min(self.head_sha.len()))
            .collect()
    }
}

/// Which side of a pull request diff the caller wants to read from.
///
/// Maps to a concrete SHA + path: for added/modified/copied/renamed files
/// the caller wants the head side; for deleted files the base side. Renames
/// pick the old path on the base side and the new path on the head side.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ForgeFileSide {
    Base,
    Head,
}

/// A single request to read file lines from a forge for context expansion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForgeFileLinesRequest {
    pub repository: ForgeRepository,
    /// Base SHA captured when the PR was opened.
    pub base_sha: String,
    /// Head SHA captured when the PR was opened.
    pub head_sha: String,
    /// File path relative to the repository root.
    pub path: PathBuf,
    /// File status, used to choose the appropriate side without forcing the
    /// caller to also compute it. Renames use `Renamed`; `path` should already
    /// reflect the chosen side. Kept public for library callers; not read
    /// internally.
    pub status: FileStatus,
    /// Which side to read from. The caller is responsible for picking the
    /// right side per the spec mapping rules.
    pub side: ForgeFileSide,
    /// Inclusive 1-based line range. Caller is responsible for clamping.
    pub start_line: u32,
    pub end_line: u32,
}

impl ForgeFileLinesRequest {
    /// Build a request for `status`'s side of a file, or `None` when the diff
    /// carries no path for that side.
    pub fn for_file(
        repository: ForgeRepository,
        base_sha: String,
        head_sha: String,
        status: FileStatus,
        old_path: Option<&PathBuf>,
        new_path: Option<&PathBuf>,
        line_range: (u32, u32),
    ) -> Option<Self> {
        let side = Self::side_for_status(status);
        let path = Self::path_for_side(side, old_path, new_path)?;
        Some(Self {
            repository,
            base_sha,
            head_sha,
            path,
            status,
            side,
            start_line: line_range.0,
            end_line: line_range.1,
        })
    }

    /// Resolve the side and path for a given file based on its status.
    /// Helper for callers that have a `DiffFile` and want to fetch context.
    pub fn side_for_status(status: FileStatus) -> ForgeFileSide {
        match status {
            FileStatus::Deleted => ForgeFileSide::Base,
            FileStatus::Added | FileStatus::Modified | FileStatus::Renamed | FileStatus::Copied => {
                ForgeFileSide::Head
            }
        }
    }

    /// Pick the right path for a forge fetch given old/new paths and the
    /// side. Renamed files use `old_path` on the base side, `new_path` on
    /// the head side.
    pub fn path_for_side(
        side: ForgeFileSide,
        old_path: Option<&PathBuf>,
        new_path: Option<&PathBuf>,
    ) -> Option<PathBuf> {
        match side {
            ForgeFileSide::Base => old_path.or(new_path).cloned(),
            ForgeFileSide::Head => new_path.or(old_path).cloned(),
        }
    }

    /// Return the SHA matching `side`.
    pub fn sha(&self) -> &str {
        match self.side {
            ForgeFileSide::Base => &self.base_sha,
            ForgeFileSide::Head => &self.head_sha,
        }
    }
}

/// Response returned by `ForgeBackend::create_review` after a successful
/// `POST .../pulls/<n>/reviews`. Carries enough state to drive lifecycle
/// writes on the source comments and the success message in the status bar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GhCreateReviewResponse {
    /// GitHub's numeric review ID. Stored on each included `Comment` as
    /// `remote_review_id` (stringified).
    pub id: u64,
    /// Web URL of the created review — used in the draft success message so
    /// users can finish the pending review in GitHub.
    pub html_url: String,
    /// Review state as reported by GitHub (`PENDING`, `COMMENTED`,
    /// `APPROVED`, `CHANGES_REQUESTED`). Kept for debugging/logging.
    pub state: String,
}

/// What a multi-request submit had already posted when it failed. Forges
/// without a single review object (GitLab, Bitbucket, Azure) post the summary
/// and each inline comment separately, so a later failure leaves some of them
/// live on the forge.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SubmitReceipts {
    /// The review body (summary + review-level comments) was posted.
    pub body_posted: bool,
    /// `InlineComment::comment_id`s that were posted.
    pub comment_ids: Vec<String>,
}

impl SubmitReceipts {
    /// Attach these receipts to `err`; with nothing posted, `err` is unchanged.
    pub fn into_error(self, err: TuicrError) -> TuicrError {
        if !self.body_posted && self.comment_ids.is_empty() {
            return err;
        }
        TuicrError::PartialSubmit {
            message: err.to_string(),
            receipts: self,
        }
    }
}

/// Request to create a review against a PR. The payload is the forge-agnostic
/// shape of the JSON body the backend will POST; downstream the GitHub
/// backend reshapes it via `build_review_payload` and writes it on stdin.
#[derive(Debug, Clone)]
pub struct CreateReviewRequest<'a> {
    pub event: SubmitEvent,
    pub commit_id: &'a str,
    /// Revision of the displayed diff's old side when the inline commit
    /// selector shows a strict subset (the parent of its oldest commit).
    /// `None` for the cumulative PR diff, whose old side is the merge base.
    pub base_commit_id: Option<&'a str>,
    pub body: &'a str,
    pub comments: &'a [crate::forge::submit::InlineComment],
}

/// A single commit on a pull request, as returned by the forge.
///
/// Fields mirror what the inline commit selector needs to render a row.
/// Backends populate `oid`, `summary`, and `author`; `timestamp` is best-
/// effort (None when the forge does not expose a parseable value).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PullRequestCommit {
    pub oid: String,
    pub short_oid: String,
    pub summary: String,
    /// The commit message after its subject line. `None` when the commit
    /// has a subject only, or the backend could not supply the rest.
    #[serde(default)]
    pub body: Option<String>,
    pub author: String,
    pub timestamp: Option<DateTime<Utc>>,
}

/// Minimal review metadata used to infer "commits since my last review".
/// This is separate from displayed review summaries because empty-body
/// approvals still count as reviews for scoping purposes.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PullRequestReviewMetadata {
    pub viewer_login: Option<String>,
    pub reviews: Vec<PullRequestReviewRecord>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequestReviewRecord {
    pub author: Option<String>,
    pub submitted_at: Option<DateTime<Utc>>,
    pub commit_oid: Option<String>,
}

/// A reviewer's effective response on a pull request: normally the latest
/// response, but a later comment-only review does not replace an earlier
/// decisive vote (approval or change request), and dismissed votes are ignored
/// (Gitea). `submitted_at` is the time of the effective row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequestReviewStatus {
    pub author: Option<String>,
    pub state: String,
    pub submitted_at: Option<DateTime<Utc>>,
}

/// A CI check or commit status attached to a pull request head.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequestCheckStatus {
    pub name: String,
    /// GitHub CheckRun status (`COMPLETED`, `IN_PROGRESS`, …) or empty for legacy contexts.
    pub status: Option<String>,
    /// Normalized outcome: `SUCCESS`, `FAILURE`, `PENDING`, etc.
    pub conclusion: Option<String>,
    /// Link to the check run or legacy status context, when available.
    pub url: Option<String>,
}

/// A top-level PR conversation comment (issue comment), not tied to a review or diff line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequestIssueComment {
    pub author: Option<String>,
    pub body: String,
    pub url: Option<String>,
    pub created_at: Option<DateTime<Utc>>,
}

/// A user `@` completion can suggest in a PR comment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MentionUser {
    pub login: String,
    /// Display name, when the forge reports one.
    pub name: Option<String>,
}

/// Extended PR metadata rendered at the top of the diff view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequestInfo {
    pub details: PullRequestDetails,
    pub review_decision: Option<String>,
    pub mergeable: Option<String>,
    pub merge_state: Option<String>,
    pub requested_reviewers: Vec<String>,
    /// The entries of `requested_reviewers` that are teams, not users, so
    /// `@` completion never offers them as a login.
    pub requested_teams: Vec<String>,
    pub latest_reviews: Vec<PullRequestReviewStatus>,
    pub checks: Vec<PullRequestCheckStatus>,
    pub issue_comments: Vec<PullRequestIssueComment>,
}

impl PullRequestInfo {
    /// Minimal panel info when a backend only exposes base PR details.
    pub fn from_details(details: PullRequestDetails) -> Self {
        Self {
            details,
            review_decision: None,
            mergeable: None,
            merge_state: None,
            requested_reviewers: Vec::new(),
            requested_teams: Vec::new(),
            latest_reviews: Vec::new(),
            checks: Vec::new(),
            issue_comments: Vec::new(),
        }
    }
}

/// Open PRs read per request while looking for the one on the current branch.
const BRANCH_SCAN_PAGE_SIZE: usize = 50;
/// Upper bound on that scan (1,000 open PRs). Past it the lookup refuses
/// instead of guessing, like every other bounded forge loop (FORGES.md G8a).
const BRANCH_SCAN_MAX_PAGES: usize = 20;

/// Pick the PR a branch lookup found: exactly one match wins, none or several
/// are errors that tell the user to name the PR instead.
pub(crate) fn single_branch_match(
    repository: &ForgeRepository,
    branch: &str,
    mut numbers: Vec<u64>,
) -> Result<u64> {
    numbers.sort_unstable();
    numbers.dedup();
    match numbers.as_slice() {
        [number] => Ok(*number),
        [] => Err(TuicrError::Forge(format!(
            "No open pull request found for branch `{branch}` in {}. \
             Pass a target: tuicr pr <number>.",
            repository.display_name()
        ))),
        many => Err(TuicrError::Forge(format!(
            "Branch `{branch}` matches several open pull requests in {} ({}). \
             Pass a target: tuicr pr <number>.",
            repository.display_name(),
            many.iter()
                .map(|n| format!("#{n}"))
                .collect::<Vec<_>>()
                .join(", ")
        ))),
    }
}

pub trait ForgeBackend {
    fn list_pull_requests(&self, query: PullRequestListQuery) -> Result<PagedPullRequests>;
    /// Number of the open pull request for `branch` (`tuicr pr` with no
    /// target). The default scans the open list for a matching head branch and
    /// stops at the first page that has a match, so a very large repository
    /// costs one page per 50 PRs, bounded by [`BRANCH_SCAN_MAX_PAGES`].
    /// Backends whose list does not carry branch names override it.
    fn find_pull_request_for_branch(
        &self,
        repository: &ForgeRepository,
        branch: &str,
    ) -> Result<u64> {
        let mut loaded = 0;
        for _ in 0..BRANCH_SCAN_MAX_PAGES {
            let page = self.list_pull_requests(PullRequestListQuery {
                repository: repository.clone(),
                already_loaded: loaded,
                page_size: BRANCH_SCAN_PAGE_SIZE,
                scope: PullRequestListScope::Open,
                search: None,
            })?;
            let matches = page
                .pull_requests
                .iter()
                .filter(|pr| pr.head_ref_name == branch)
                .map(|pr| pr.number)
                .collect::<Vec<_>>();
            if !matches.is_empty() || !page.has_more {
                return single_branch_match(repository, branch, matches);
            }
            loaded = page.total_loaded;
        }
        Err(TuicrError::ForgeLimit(format!(
            "More than {} open pull requests in {}; cannot tell which one is on branch \
             `{branch}`. Pass a target: tuicr pr <number>.",
            BRANCH_SCAN_MAX_PAGES * BRANCH_SCAN_PAGE_SIZE,
            repository.display_name()
        )))
    }
    fn get_pull_request(&self, target: PullRequestTarget) -> Result<PullRequestDetails>;
    /// Fetch PR metadata for the description panel. The default builds a
    /// minimal [`PullRequestInfo`] from [`Self::get_pull_request`].
    fn get_pull_request_info(&self, target: PullRequestTarget) -> Result<PullRequestInfo> {
        let details = self.get_pull_request(target)?;
        Ok(PullRequestInfo::from_details(details))
    }
    fn get_pull_request_diff(&self, pr: &PullRequestDetails) -> Result<Vec<FilePatch>>;
    /// Fetch the requested file lines from the forge for context expansion.
    /// Implementations may optimize by reading from a local checkout when
    /// available; the trait does not require that path. The default slices
    /// [`Self::fetch_file_content`]; an empty or inverted range reads nothing.
    fn fetch_file_lines(&self, request: ForgeFileLinesRequest) -> Result<Vec<DiffLine>> {
        if request.start_line == 0 || request.start_line > request.end_line {
            return Ok(Vec::new());
        }
        let (start_line, end_line) = (request.start_line, request.end_line);
        let content = self.fetch_file_content(request)?;
        Ok(crate::vcs::slice_context_lines(
            &content, start_line, end_line,
        ))
    }
    /// Return the whole file at the revision described by `request`, exactly as
    /// stored: unlike [`Self::fetch_file_lines`], tabs are not expanded, so the
    /// result is safe to write back out as a file. `start_line` and `end_line`
    /// are ignored. The default errors; backends able to read a revision
    /// override it.
    fn fetch_file_content(&self, _request: ForgeFileLinesRequest) -> Result<String> {
        Err(TuicrError::Forge(
            "this backend cannot read file contents".to_string(),
        ))
    }
    /// Return the total number of lines in a file at the revision described by
    /// `request`. The `start_line` and `end_line` fields of the request are
    /// ignored. Default returns `Ok(0)`; real forge backends override this.
    fn file_line_count(&self, _request: ForgeFileLinesRequest) -> Result<u32> {
        Ok(0)
    }
    /// [`Self::file_line_count`] for many files of one repository at once, in
    /// request order, with `None` where a file could not be read. PR open needs
    /// every changed file's count, so backends that can batch the reads should
    /// override the default, which asks one file at a time.
    fn file_line_counts(&self, requests: Vec<ForgeFileLinesRequest>) -> Vec<Option<u32>> {
        requests
            .into_iter()
            .map(|request| self.file_line_count(request).ok())
            .collect()
    }
    /// Fetch existing review discussions for a PR, including their resolved
    /// and outdated state. Implementations should return all threads in
    /// posted order; filtering by visibility happens in the App.
    fn list_review_threads(&self, pr: &PullRequestDetails) -> Result<Vec<RemoteReviewThread>>;
    /// Fetch review-level summary comments — the body text on each
    /// `PullRequestReview`, distinct from line-anchored threads. Default
    /// returns an empty list; only forges with review-summary semantics
    /// (GitHub) need to override.
    fn list_review_summaries(
        &self,
        _pr: &PullRequestDetails,
    ) -> Result<Vec<crate::forge::remote_comments::RemoteReviewSummary>> {
        Ok(Vec::new())
    }
    /// List the commits that make up a pull request, in chronological order
    /// (oldest first; the App reverses to newest-first display order). The
    /// list scopes the inline commit selector so users can narrow a PR's
    /// cumulative diff down to a contiguous subrange.
    fn list_pull_request_commits(&self, pr: &PullRequestDetails) -> Result<Vec<PullRequestCommit>>;
    /// Fetch minimal review metadata for commit-scope inference. Backends
    /// that cannot expose this cheaply can keep the default empty result.
    fn list_pull_request_review_metadata(
        &self,
        _pr: &PullRequestDetails,
    ) -> Result<PullRequestReviewMetadata> {
        Ok(PullRequestReviewMetadata::default())
    }
    /// Fetch the cumulative diff between two commit SHAs that both belong to
    /// `pr`. `start_sha` is the *parent* of the first commit in the
    /// subrange; `end_sha` is the last commit. Implementations may use a
    /// local checkout when both SHAs are present locally, but the source of
    /// truth is the forge.
    fn get_pull_request_commit_range_diff(
        &self,
        pr: &PullRequestDetails,
        start_sha: &str,
        end_sha: &str,
    ) -> Result<Vec<FilePatch>>;
    /// Resolve the commit the PR's displayed diff is actually taken *from*.
    ///
    /// Forge PR diffs are three-dot: the old side is the merge base of the
    /// base branch and the head, not the tip of the base branch. Backends
    /// whose `base_sha` already *is* the merge base (GitLab's
    /// `diff_refs.base_sha`) keep this default and report "no refinement
    /// needed"; backends that report a branch tip override it so the old
    /// side of context expansion and editor snapshots lines up with the patch.
    ///
    /// Best-effort: `None` on any failure leaves `base_sha` untouched, which
    /// is the pre-existing behavior.
    fn resolve_diff_base_sha(&self, _pr: &PullRequestDetails) -> Option<String> {
        None
    }
    /// Optional path to a local checkout the backend may consult as an
    /// optimization. The default returns `None`; callers must never treat
    /// this path as the source of truth for PR contents.
    fn local_checkout_path(&self) -> Option<PathBuf> {
        None
    }

    /// Create a review on the PR. The payload-building details (event field
    /// mapping, comment serialization) are the backend's responsibility — the
    /// caller only supplies the high-level inputs. Returns a minimal response
    /// describing the created review (id, html_url, state).
    fn create_review(
        &self,
        pr: &PullRequestDetails,
        request: CreateReviewRequest<'_>,
    ) -> Result<GhCreateReviewResponse>;

    /// Whether `delete_draft_comment` works on this forge. Only a forge that
    /// stores an unpublished draft per comment, and lets its author remove one
    /// without touching anyone else's view, says yes.
    fn can_delete_draft_comments(&self) -> bool {
        false
    }

    /// Delete one of the signed-in user's unpublished draft comments, named by
    /// `RemoteReviewComment::id`. A published comment is never deleted: a
    /// backend refuses an id that is not one of the caller's drafts.
    fn delete_draft_comment(&self, _pr: &PullRequestDetails, _comment_id: &str) -> Result<()> {
        Err(TuicrError::UnsupportedOperation(
            "this forge cannot delete draft comments".to_string(),
        ))
    }

    /// Users the viewer can `@`-mention in `repository`, for comment
    /// completion. The App fetches them once per session in the background.
    /// The default has none, so completion offers only the PR's participants.
    fn list_mentionable_users(&self, _repository: &ForgeRepository) -> Result<Vec<MentionUser>> {
        Ok(Vec::new())
    }

    /// Whether `set_draft_state` works on this forge.
    fn can_set_draft_state(&self) -> bool {
        false
    }

    /// Mark the PR as a draft (`true`) or ready for review (`false`).
    /// Returns the resulting title when the forge keeps draft state in it.
    fn set_draft_state(&self, _pr: &PullRequestDetails, _draft: bool) -> Result<Option<String>> {
        Err(TuicrError::UnsupportedOperation(
            "this forge cannot change a PR's draft state".to_string(),
        ))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn badge_label_is_the_lowercase_forge_badge_for_every_kind() {
        use super::ForgeKind;
        for (kind, label) in [
            (ForgeKind::GitHub, "github"),
            (ForgeKind::GitLab, "gitlab"),
            (ForgeKind::Gitea, "gitea/forgejo"),
            (ForgeKind::Bitbucket, "bitbucket"),
            (ForgeKind::AzureDevOps, "azure"),
            (ForgeKind::Gerrit, "gerrit"),
        ] {
            assert_eq!(kind.badge_label(), label, "{kind:?}");
        }
    }

    #[test]
    fn should_leave_error_unchanged_when_nothing_was_posted() {
        let err = SubmitReceipts::default().into_error(TuicrError::Forge("x".to_string()));
        assert!(matches!(err, TuicrError::Forge(_)), "{err:?}");
    }

    #[test]
    fn should_wrap_error_when_only_the_body_was_posted() {
        let receipts = SubmitReceipts {
            body_posted: true,
            comment_ids: Vec::new(),
        };
        let err = receipts.into_error(TuicrError::Forge("x".to_string()));
        assert!(matches!(err, TuicrError::PartialSubmit { .. }), "{err:?}");
    }

    #[test]
    fn should_wrap_error_when_only_comments_were_posted() {
        let receipts = SubmitReceipts {
            body_posted: false,
            comment_ids: vec!["c".to_string()],
        };
        let err = receipts.into_error(TuicrError::Forge("x".to_string()));
        assert!(matches!(err, TuicrError::PartialSubmit { .. }), "{err:?}");
    }

    use super::*;

    #[test]
    fn should_round_trip_pr_session_key_via_serde() {
        // given
        let key = PrSessionKey::new(
            ForgeRepository::github("github.com", "agavra", "tuicr"),
            125,
            "abcdef0123456789".to_string(),
        );
        // when
        let serialized = serde_json::to_string(&key).unwrap();
        let restored: PrSessionKey = serde_json::from_str(&serialized).unwrap();
        // then
        assert_eq!(key, restored);
    }

    #[test]
    fn should_truncate_long_head_sha_for_short_head() {
        // given
        let key = PrSessionKey::new(
            ForgeRepository::github("github.com", "a", "b"),
            1,
            "1234567890abcdef1234567890abcdef".to_string(),
        );
        // when/then
        assert_eq!(key.short_head(), "12345678");
    }

    #[test]
    fn should_handle_short_head_sha_gracefully() {
        // given
        let key = PrSessionKey::new(
            ForgeRepository::github("github.com", "a", "b"),
            1,
            "abc".to_string(),
        );
        // when/then
        assert_eq!(key.short_head(), "abc");
    }

    #[test]
    fn should_pick_head_side_for_added_modified_renamed_copied() {
        for status in [
            FileStatus::Added,
            FileStatus::Modified,
            FileStatus::Renamed,
            FileStatus::Copied,
        ] {
            assert_eq!(
                ForgeFileLinesRequest::side_for_status(status),
                ForgeFileSide::Head,
                "{status:?} should pick head"
            );
        }
    }

    #[test]
    fn should_pick_base_side_for_deleted_files() {
        assert_eq!(
            ForgeFileLinesRequest::side_for_status(FileStatus::Deleted),
            ForgeFileSide::Base,
        );
    }

    #[test]
    fn should_cycle_github_scopes_through_personally_requested() {
        // given
        let forge = ForgeKind::GitHub;
        // when
        let first = PullRequestListScope::Open.next_for(forge);
        let second = first.next_for(forge);
        let third = second.next_for(forge);
        // then
        assert_eq!(first, PullRequestListScope::ReviewRequested);
        assert_eq!(second, PullRequestListScope::PersonallyRequested);
        assert_eq!(third, PullRequestListScope::Open);
    }

    #[test]
    fn should_skip_personally_requested_on_forges_without_it() {
        for forge in [
            ForgeKind::GitLab,
            ForgeKind::Gitea,
            ForgeKind::Bitbucket,
            ForgeKind::AzureDevOps,
            ForgeKind::Gerrit,
        ] {
            // when
            let first = PullRequestListScope::Open.next_for(forge);
            let second = first.next_for(forge);
            // then
            assert_eq!(first, PullRequestListScope::ReviewRequested, "{forge:?}");
            assert_eq!(second, PullRequestListScope::Open, "{forge:?}");
            assert!(
                !forge
                    .pr_list_scopes()
                    .contains(&PullRequestListScope::PersonallyRequested),
                "{forge:?}"
            );
        }
    }

    #[test]
    fn should_fall_back_to_open_for_a_scope_the_forge_does_not_list() {
        assert_eq!(
            PullRequestListScope::PersonallyRequested.next_for(ForgeKind::GitLab),
            PullRequestListScope::Open
        );
    }
}

#[cfg(test)]
mod capability_tests {
    use super::*;

    const ALL: [ForgeKind; 6] = [
        ForgeKind::GitHub,
        ForgeKind::GitLab,
        ForgeKind::Gitea,
        ForgeKind::Bitbucket,
        ForgeKind::AzureDevOps,
        ForgeKind::Gerrit,
    ];

    #[test]
    fn should_allow_bare_request_changes_only_on_gitlab_bitbucket_and_azure() {
        let allowed: Vec<ForgeKind> = ALL
            .into_iter()
            .filter(|kind| kind.allows_bare_request_changes())
            .collect();
        assert_eq!(
            allowed,
            vec![
                ForgeKind::GitLab,
                ForgeKind::Bitbucket,
                ForgeKind::AzureDevOps
            ]
        );
    }

    #[test]
    fn should_support_custom_pr_search_only_on_github() {
        let supported: Vec<ForgeKind> = ALL
            .into_iter()
            .filter(|kind| kind.supports_custom_pr_search())
            .collect();
        assert_eq!(supported, vec![ForgeKind::GitHub]);
    }

    #[test]
    fn should_use_plain_suggestion_fence_off_gitlab() {
        for kind in ALL.into_iter().filter(|kind| *kind != ForgeKind::GitLab) {
            assert_eq!(kind.suggestion_fence_info(0), Ok("suggestion".to_string()));
            assert_eq!(
                kind.suggestion_fence_info(500),
                Ok("suggestion".to_string()),
                "{kind:?} does not cap the span"
            );
        }
    }

    #[test]
    fn should_use_relative_suggestion_fence_on_gitlab_up_to_100_lines() {
        assert_eq!(
            ForgeKind::GitLab.suggestion_fence_info(0),
            Ok("suggestion:-0+0".to_string())
        );
        assert_eq!(
            ForgeKind::GitLab.suggestion_fence_info(100),
            Ok("suggestion:-100+0".to_string())
        );
        assert_eq!(ForgeKind::GitLab.suggestion_fence_info(101), Err(100));
    }
}

#[cfg(test)]
mod branch_lookup_tests {
    use super::*;
    use std::sync::Mutex;

    fn repo() -> ForgeRepository {
        ForgeRepository::github("github.com", "agavra", "tuicr")
    }

    fn summary(number: u64, head: &str) -> PullRequestSummary {
        PullRequestSummary {
            repository: repo(),
            number,
            title: String::new(),
            author: None,
            head_ref_name: head.to_string(),
            base_ref_name: "main".to_string(),
            updated_at: None,
            last_commit_at: None,
            url: String::new(),
            state: "OPEN".to_string(),
            is_draft: false,
        }
    }

    /// Serves `rows` as open PRs and records each page query's offset.
    struct ListingBackend {
        rows: Vec<PullRequestSummary>,
        offsets: Mutex<Vec<usize>>,
    }

    impl ListingBackend {
        fn new(rows: Vec<PullRequestSummary>) -> Self {
            Self {
                rows,
                offsets: Mutex::new(Vec::new()),
            }
        }
    }

    impl ForgeBackend for ListingBackend {
        fn list_pull_requests(&self, query: PullRequestListQuery) -> Result<PagedPullRequests> {
            assert_eq!(query.scope, PullRequestListScope::Open);
            self.offsets.lock().unwrap().push(query.already_loaded);
            let pull_requests = self
                .rows
                .iter()
                .skip(query.already_loaded)
                .take(query.page_size)
                .cloned()
                .collect::<Vec<_>>();
            Ok(PagedPullRequests {
                has_more: self.rows.len() > query.already_loaded + pull_requests.len(),
                total_loaded: query.already_loaded + pull_requests.len(),
                pull_requests,
            })
        }
        fn get_pull_request(&self, _: PullRequestTarget) -> Result<PullRequestDetails> {
            unimplemented!()
        }
        fn get_pull_request_diff(&self, _: &PullRequestDetails) -> Result<Vec<FilePatch>> {
            unimplemented!()
        }
        fn list_review_threads(&self, _: &PullRequestDetails) -> Result<Vec<RemoteReviewThread>> {
            unimplemented!()
        }
        fn list_pull_request_commits(
            &self,
            _: &PullRequestDetails,
        ) -> Result<Vec<PullRequestCommit>> {
            unimplemented!()
        }
        fn get_pull_request_commit_range_diff(
            &self,
            _: &PullRequestDetails,
            _: &str,
            _: &str,
        ) -> Result<Vec<FilePatch>> {
            unimplemented!()
        }
        fn create_review(
            &self,
            _: &PullRequestDetails,
            _: CreateReviewRequest<'_>,
        ) -> Result<GhCreateReviewResponse> {
            unimplemented!()
        }
    }

    #[test]
    fn should_find_the_pr_whose_head_is_the_branch() {
        let backend = ListingBackend::new(vec![summary(3, "other"), summary(7, "feature")]);
        assert_eq!(
            backend
                .find_pull_request_for_branch(&repo(), "feature")
                .unwrap(),
            7
        );
    }

    #[test]
    fn should_stop_at_the_first_page_with_a_match() {
        let mut rows = (1..=60).map(|n| summary(n, "other")).collect::<Vec<_>>();
        rows[10] = summary(11, "feature");
        let backend = ListingBackend::new(rows);
        assert_eq!(
            backend
                .find_pull_request_for_branch(&repo(), "feature")
                .unwrap(),
            11
        );
        assert_eq!(*backend.offsets.lock().unwrap(), vec![0]);
    }

    #[test]
    fn should_page_until_the_match_is_found() {
        let mut rows = (1..=120).map(|n| summary(n, "other")).collect::<Vec<_>>();
        rows[100] = summary(101, "feature");
        let backend = ListingBackend::new(rows);
        assert_eq!(
            backend
                .find_pull_request_for_branch(&repo(), "feature")
                .unwrap(),
            101
        );
        assert_eq!(*backend.offsets.lock().unwrap(), vec![0, 50, 100]);
    }

    #[test]
    fn should_error_when_no_open_pr_has_the_branch() {
        let backend = ListingBackend::new(vec![summary(3, "other")]);
        let err = backend
            .find_pull_request_for_branch(&repo(), "feature")
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("No open pull request found for branch `feature`"),
            "{err}"
        );
        assert!(err.contains("tuicr pr <number>"), "{err}");
    }

    #[test]
    fn should_error_when_several_open_prs_share_the_branch() {
        let backend = ListingBackend::new(vec![summary(3, "feature"), summary(9, "feature")]);
        let err = backend
            .find_pull_request_for_branch(&repo(), "feature")
            .unwrap_err()
            .to_string();
        assert!(err.contains("several open pull requests"), "{err}");
        assert!(err.contains("#3, #9"), "{err}");
    }

    #[test]
    fn should_refuse_rather_than_truncate_past_the_scan_bound() {
        let rows = (1..=1_100).map(|n| summary(n, "other")).collect();
        let err = ListingBackend::new(rows)
            .find_pull_request_for_branch(&repo(), "feature")
            .unwrap_err();
        assert!(matches!(err, TuicrError::ForgeLimit(_)), "{err:?}");
    }
}
