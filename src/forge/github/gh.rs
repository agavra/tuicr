use std::collections::HashMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};

use crate::error::{Result, TuicrError};
use crate::forge::local_git::read_blob;
use crate::forge::remote_comments::{RemoteReviewSummary, RemoteReviewThread};
use crate::forge::remote_url::{
    parse_scp_like_remote, read_ssh_hostname, strip_port, strip_scheme, trim_url_suffix,
};
use crate::forge::traits::{
    ForgeBackend, ForgeFileLinesRequest, ForgeRepository, GhCreateReviewResponse,
    PagedPullRequests, PullRequestCommit, PullRequestDetails, PullRequestInfo,
    PullRequestListQuery, PullRequestListScope, PullRequestTarget,
};
use crate::forge::{forge_path, percent_encode_component, percent_encode_path};
use crate::forge::{local_merge_base, local_pr_diff, local_range_diff};
use crate::model::FilePatch;
use crate::process::{
    CommandOutputError, CommandOutputErrorKind, run_command_output, run_command_output_with_stdin,
};
use crate::vcs::git::raw::{FileMetadata, pair_metadata_with_patch};
use crate::vcs::git::read_git_objects_without_lazy_fetch;

use super::models::{GhCompare, GhPrCommit, GhPullRequestFile, GhPullRequestSummary};
use super::review_summaries::{
    build_query as build_reviews_query, parse_graphql_page as parse_reviews_page,
};
use super::review_threads::{GhPageInfo, build_query, parse_graphql_page};
use super::submit::build_review_payload;
use crate::forge::submit::{SubmitEvent, ThreadReply};
use crate::forge::traits::CreateReviewRequest;

const DEFAULT_GITHUB_HOST: &str = "github.com";
/// Files per GraphQL query in `file_line_counts`. Each is one aliased
/// `object(expression:)` field, so this bounds the query and response size.
const BLOB_TEXTS_PER_QUERY: usize = 50;
const PR_LIST_JSON_FIELDS: &str =
    "number,title,author,headRefName,baseRefName,updatedAt,url,state,isDraft";
const PR_INFO_JSON_FIELDS: &str = concat!(
    "number,title,url,state,isDraft,author,headRefName,baseRefName,",
    "headRefOid,baseRefOid,body,updatedAt,closed,mergedAt,",
    "reviewDecision,mergeable,mergeStateStatus,reviewRequests,latestReviews,",
    "statusCheckRollup,comments"
);
const PR_INFO_JSON_FIELDS_WITHOUT_CHECKS: &str = concat!(
    "number,title,url,state,isDraft,author,headRefName,baseRefName,",
    "headRefOid,baseRefOid,body,updatedAt,closed,mergedAt,",
    "reviewDecision,mergeable,mergeStateStatus,reviewRequests,latestReviews,comments"
);
const PR_INFO_JSON_FIELDS_WITHOUT_COMMENTS: &str = concat!(
    "number,title,url,state,isDraft,author,headRefName,baseRefName,",
    "headRefOid,baseRefOid,body,updatedAt,closed,mergedAt,",
    "reviewDecision,mergeable,mergeStateStatus,reviewRequests,latestReviews,",
    "statusCheckRollup"
);
const PR_INFO_JSON_FIELDS_WITHOUT_CHECKS_OR_COMMENTS: &str = concat!(
    "number,title,url,state,isDraft,author,headRefName,baseRefName,",
    "headRefOid,baseRefOid,body,updatedAt,closed,mergedAt,",
    "reviewDecision,mergeable,mergeStateStatus,reviewRequests,latestReviews"
);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GhCommandError {
    MissingGh,
    Failed { status: Option<i32>, stderr: String },
}

pub type GhCommandResult<T> = std::result::Result<T, GhCommandError>;

pub trait GhCommandRunner {
    fn run(&self, args: &[String]) -> GhCommandResult<String>;

    /// Variant for `gh` invocations that take their payload on stdin (e.g.
    /// `gh api ... --input -`). The default panics; concrete runners that
    /// might be reached by code needing stdin must override.
    fn run_with_stdin(&self, _args: &[String], _stdin: &str) -> GhCommandResult<String> {
        panic!("run_with_stdin not implemented for this GhCommandRunner");
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct SystemGhRunner;

impl GhCommandRunner for SystemGhRunner {
    fn run(&self, args: &[String]) -> GhCommandResult<String> {
        run_command_output("gh", None, args.iter().map(|arg| OsStr::new(arg.as_str())))
            .map_err(GhCommandError::from)
    }

    fn run_with_stdin(&self, args: &[String], stdin: &str) -> GhCommandResult<String> {
        run_command_output_with_stdin(
            "gh",
            None,
            args.iter().map(|arg| OsStr::new(arg.as_str())),
            stdin,
        )
        .map_err(GhCommandError::from)
    }
}

impl From<CommandOutputError> for GhCommandError {
    fn from(error: CommandOutputError) -> Self {
        match error.kind {
            CommandOutputErrorKind::NotFound => Self::MissingGh,
            CommandOutputErrorKind::SpawnFailed | CommandOutputErrorKind::Unsuccessful => {
                Self::Failed {
                    status: error.status,
                    stderr: error.stderr,
                }
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct GitHubGhBackend<R = SystemGhRunner> {
    default_repository: Option<ForgeRepository>,
    runner: R,
    /// Optional path to a local checkout. When present, the backend may
    /// satisfy `fetch_file_lines` from local git objects before falling back
    /// to `gh api`. It is **never** used as the source of truth for PR
    /// contents; the source of truth is always GitHub.
    local_checkout: Option<PathBuf>,
    /// Whether `get_pull_request_info` requests the `statusCheckRollup` response from GitHub.
    show_pr_checks: bool,
    /// Whether `get_pull_request_info` requests pull-request conversation
    /// comments from GitHub.
    show_pr_comments: bool,
}

impl GitHubGhBackend<SystemGhRunner> {
    pub fn new(default_repository: Option<ForgeRepository>) -> Self {
        Self {
            default_repository,
            runner: SystemGhRunner,
            local_checkout: None,
            show_pr_checks: false,
            show_pr_comments: true,
        }
    }

    pub fn with_local_checkout(mut self, checkout: Option<PathBuf>) -> Self {
        self.local_checkout = checkout;
        self
    }
}

impl<R> GitHubGhBackend<R>
where
    R: GhCommandRunner,
{
    pub fn with_runner(default_repository: Option<ForgeRepository>, runner: R) -> Self {
        Self {
            default_repository,
            runner,
            local_checkout: None,
            show_pr_checks: false,
            show_pr_comments: true,
        }
    }

    pub fn set_local_checkout(&mut self, checkout: Option<PathBuf>) {
        self.local_checkout = checkout;
    }

    pub fn with_pr_checks(mut self, show_pr_checks: bool) -> Self {
        self.show_pr_checks = show_pr_checks;
        self
    }

    pub fn with_pr_comments(mut self, show_pr_comments: bool) -> Self {
        self.show_pr_comments = show_pr_comments;
        self
    }

    pub fn local_checkout(&self) -> Option<&Path> {
        self.local_checkout.as_deref()
    }

    fn resolve_repository(&self, target: &PullRequestTarget) -> Result<ForgeRepository> {
        target
            .repository
            .clone()
            .or_else(|| self.default_repository.clone())
            .ok_or_else(|| {
                TuicrError::Forge(format!(
                    "GitHub pull request target `{}` does not include a repository",
                    target.original
                ))
            })
    }

    fn run_gh(&self, args: Vec<String>, host: &str) -> Result<String> {
        self.runner
            .run(&args)
            .map_err(|err| map_gh_error(err, host))
    }

    fn pull_request_file_metadata(&self, pr: &PullRequestDetails) -> Result<Vec<FileMetadata>> {
        let mut metadata = Vec::new();
        for page in 1..=30 {
            let endpoint = format!(
                "repos/{}/{}/pulls/{}/files?per_page=100&page={page}",
                pr.repository.owner, pr.repository.name, pr.number
            );
            let mut args = vec!["api".to_string()];
            push_hostname(&mut args, &pr.repository.host);
            args.push(endpoint);
            let output = self.run_gh(args, &pr.repository.host)?;
            let rows: Vec<GhPullRequestFile> = serde_json::from_str(&output)?;
            let received = rows.len();
            metadata.extend(
                rows.into_iter()
                    .map(GhPullRequestFile::into_metadata)
                    .collect::<Result<Vec<_>>>()?,
            );
            if received < 100 {
                return Ok(metadata);
            }
        }
        Err(TuicrError::Forge(
            "GitHub pull request exceeds the 3000-file REST API limit".into(),
        ))
    }
}

impl<R> ForgeBackend for GitHubGhBackend<R>
where
    R: GhCommandRunner + Sync,
{
    fn list_pull_requests(&self, query: PullRequestListQuery) -> Result<PagedPullRequests> {
        let page_size = query.page_size.max(1);
        let requested = query.already_loaded + page_size + 1;
        let mut args = vec![
            "pr".to_string(),
            "list".to_string(),
            "--repo".to_string(),
            gh_repo_arg(&query.repository),
            "--state".to_string(),
            "open".to_string(),
            "--limit".to_string(),
            requested.to_string(),
            "--json".to_string(),
            PR_LIST_JSON_FIELDS.to_string(),
        ];
        let search = match query.scope {
            PullRequestListScope::Open => None,
            // A configured `pr_search` replaces the default review query; a
            // blank value keeps it.
            PullRequestListScope::ReviewRequested => match query.search.as_deref().map(str::trim) {
                Some(search) if !search.is_empty() => Some(search),
                _ => Some("review-requested:@me"),
            },
            // Leaves out PRs that reach the user only through a team request.
            PullRequestListScope::PersonallyRequested => Some("user-review-requested:@me"),
        };
        if let Some(search) = search {
            args.push("--search".to_string());
            args.push(search.to_string());
        }
        let output = self.run_gh(args, &query.repository.host)?;
        let rows: Vec<GhPullRequestSummary> = serde_json::from_str(&output)?;
        let has_more = rows.len() > query.already_loaded + page_size;
        let mut pull_requests = rows
            .into_iter()
            .skip(query.already_loaded)
            .take(page_size)
            .map(|row| row.into_summary(&query.repository))
            .collect::<Vec<_>>();
        // Best-effort: a failed lookup leaves the column empty rather than
        // failing the whole list.
        let numbers: Vec<u64> = pull_requests.iter().map(|pr| pr.number).collect();
        if let Ok(dates) = self.fetch_last_commit_dates(&query.repository, &numbers) {
            for pr in &mut pull_requests {
                pr.last_commit_at = dates.get(&pr.number).copied();
            }
        }
        let total_loaded = query.already_loaded + pull_requests.len();

        Ok(PagedPullRequests {
            pull_requests,
            has_more,
            total_loaded,
        })
    }

    fn get_pull_request(&self, target: PullRequestTarget) -> Result<PullRequestDetails> {
        Ok(self.get_pull_request_info(target)?.details)
    }

    fn get_pull_request_info(&self, target: PullRequestTarget) -> Result<PullRequestInfo> {
        let repository = self.resolve_repository(&target)?;
        let output = self.run_gh(
            vec![
                "pr".to_string(),
                "view".to_string(),
                target.number.to_string(),
                "--repo".to_string(),
                gh_repo_arg(&repository),
                "--json".to_string(),
                match (self.show_pr_checks, self.show_pr_comments) {
                    (true, true) => PR_INFO_JSON_FIELDS,
                    (false, true) => PR_INFO_JSON_FIELDS_WITHOUT_CHECKS,
                    (true, false) => PR_INFO_JSON_FIELDS_WITHOUT_COMMENTS,
                    (false, false) => PR_INFO_JSON_FIELDS_WITHOUT_CHECKS_OR_COMMENTS,
                }
                .to_string(),
            ],
            &repository.host,
        )?;
        super::pr_info::parse_pull_request_info(&output, &repository)
    }

    fn get_pull_request_diff(&self, pr: &PullRequestDetails) -> Result<Vec<FilePatch>> {
        // We want the *cumulative* diff between base and head for the PR.
        // `gh pr diff --patch` returns mbox-style `git format-patch` output
        // — one patch per commit — so a 7-commit PR yields 7 separate
        // `diff --git` blocks per file, which our parser dutifully turns
        // into duplicate `DiffFile`s. Plain `gh pr diff` (no `--patch`)
        // returns the single cumulative diff. Hard-won lesson; see the
        // duplicate-files-in-list bug.
        //
        // A local checkout goes first: GitHub refuses the diff of a PR above
        // 300 files or 20,000 lines, and caps the file list at 3,000 files.
        if let Some(root) = self.local_checkout.as_deref()
            && let Some(diff) = local_pr_diff(root, &pr.base_sha, &pr.head_sha)
        {
            return Ok(diff);
        }

        // The file list and the patch text are independent requests, so they
        // run concurrently. A file-list error still wins over a patch error,
        // as it did when the file list was fetched first.
        let (metadata, patch) = crate::forge::join(
            || self.pull_request_file_metadata(pr),
            || {
                self.run_gh(
                    vec![
                        "pr".to_string(),
                        "diff".to_string(),
                        pr.number.to_string(),
                        "--repo".to_string(),
                        gh_repo_arg(&pr.repository),
                        "--color".to_string(),
                        "never".to_string(),
                    ],
                    &pr.repository.host,
                )
            },
        );
        let metadata = metadata?;
        let patch = patch?;
        pair_metadata_with_patch(metadata, patch.as_bytes())
    }

    fn local_checkout_path(&self) -> Option<PathBuf> {
        self.local_checkout.clone()
    }

    fn list_pull_request_commits(&self, pr: &PullRequestDetails) -> Result<Vec<PullRequestCommit>> {
        // GitHub paginates `pulls/<num>/commits` at 250 commits per page (max
        // per_page=100; PRs are capped at 250 commits via the API). Paginate
        // explicitly so multi-page PRs work; bound the loop defensively.
        let mut commits: Vec<PullRequestCommit> = Vec::new();
        for page in 1..=10 {
            let endpoint = format!(
                "repos/{}/{}/pulls/{}/commits?per_page=100&page={}",
                pr.repository.owner, pr.repository.name, pr.number, page,
            );
            let mut args = vec!["api".to_string()];
            push_hostname(&mut args, &pr.repository.host);
            args.push(endpoint);
            let output = self.run_gh(args, &pr.repository.host)?;
            let rows: Vec<GhPrCommit> = serde_json::from_str(&output)?;
            let received = rows.len();
            commits.extend(rows.into_iter().map(GhPrCommit::into_pull_request_commit));
            if received < 100 {
                break;
            }
        }
        Ok(commits)
    }

    fn get_pull_request_commit_range_diff(
        &self,
        pr: &PullRequestDetails,
        start_sha: &str,
        end_sha: &str,
    ) -> Result<Vec<FilePatch>> {
        // Fast path: when both SHAs live in the local checkout, `git diff`
        // gives us the cumulative diff in O(local-IO) without round-tripping
        // through GitHub. The PR diff text is the source of truth; the forge
        // matches it except that the local diff leaves out what a merge of the
        // base branch brought in (see `local_range_diff`), which the compare
        // fallback below still shows.
        if let Some(root) = self.local_checkout.as_deref()
            && let Some(diff) = local_range_diff(root, &pr.base_sha, start_sha, end_sha)
        {
            return Ok(diff);
        }

        // The JSON response provides authoritative file metadata; a second
        // request asks for the full patch. Their shared source order lets us
        // pair them without inspecting display-oriented path headers.
        let endpoint = format!(
            "repos/{}/{}/compare/{}...{}",
            pr.repository.owner, pr.repository.name, start_sha, end_sha,
        );
        let mut metadata_args = vec!["api".to_string()];
        push_hostname(&mut metadata_args, &pr.repository.host);
        metadata_args.push(endpoint.clone());
        let metadata_output = self.run_gh(metadata_args, &pr.repository.host)?;
        let compare: GhCompare = serde_json::from_str(&metadata_output)?;
        let metadata = compare
            .files
            .into_iter()
            .map(GhPullRequestFile::into_metadata)
            .collect::<Result<Vec<_>>>()?;

        let mut args = vec![
            "api".to_string(),
            "-H".to_string(),
            "Accept: application/vnd.github.diff".to_string(),
        ];
        push_hostname(&mut args, &pr.repository.host);
        args.push(endpoint);
        let patch = self.run_gh(args, &pr.repository.host)?;
        pair_metadata_with_patch(metadata, patch.as_bytes())
    }

    fn resolve_diff_base_sha(&self, pr: &PullRequestDetails) -> Option<String> {
        // GraphQL's `baseRefOid` usually equals the merge base, but it tracks
        // the base branch tip once the base moves under a long-lived PR. The
        // PR diff stays three-dot, so the old side would then be read at the
        // wrong revision.
        if let Some(root) = self.local_checkout.as_deref()
            && let Some(sha) = local_merge_base(root, &pr.base_sha, &pr.head_sha)
        {
            return Some(sha);
        }

        // `per_page=1` trims the `commits` array; `files` is returned either
        // way, so this stays one modest request rather than a cheap one.
        let endpoint = format!(
            "repos/{}/{}/compare/{}...{}?per_page=1",
            pr.repository.owner, pr.repository.name, pr.base_sha, pr.head_sha,
        );
        let mut args = vec!["api".to_string()];
        push_hostname(&mut args, &pr.repository.host);
        args.push(endpoint);
        let output = self.run_gh(args, &pr.repository.host).ok()?;
        let comparison: GhCompare = serde_json::from_str(&output).ok()?;
        comparison
            .merge_base_commit
            .map(|commit| commit.sha)
            .filter(|sha| !sha.is_empty())
    }

    fn list_review_threads(&self, pr: &PullRequestDetails) -> Result<Vec<RemoteReviewThread>> {
        let mut all: Vec<RemoteReviewThread> = Vec::new();
        let mut cursor: Option<String> = None;
        // Bound the pagination loop so a buggy/cyclic server can't hang us.
        // 100 threads * 100 pages = 10k threads; well beyond realistic PRs.
        for _ in 0..100 {
            let args = self.build_review_threads_args(pr, cursor.as_deref());
            let output = self.run_gh(args, &pr.repository.host)?;
            let parsed = parse_graphql_page(&output)?;
            all.extend(parsed.threads);
            cursor = next_cursor(parsed.page_info);
            if cursor.is_none() {
                break;
            }
        }
        Ok(all)
    }

    fn list_review_summaries(&self, pr: &PullRequestDetails) -> Result<Vec<RemoteReviewSummary>> {
        let mut all: Vec<RemoteReviewSummary> = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..100 {
            let args = self.build_review_summaries_args(pr, cursor.as_deref());
            let output = self.run_gh(args, &pr.repository.host)?;
            let parsed = parse_reviews_page(&output)?;
            all.extend(parsed.summaries);
            cursor = next_cursor(parsed.page_info);
            if cursor.is_none() {
                break;
            }
        }
        Ok(all)
    }

    fn list_pull_request_review_metadata(
        &self,
        pr: &PullRequestDetails,
    ) -> Result<crate::forge::traits::PullRequestReviewMetadata> {
        let mut all = crate::forge::traits::PullRequestReviewMetadata::default();
        let mut cursor: Option<String> = None;
        for _ in 0..100 {
            let args = self.build_review_metadata_args(pr, cursor.as_deref());
            let output = self.run_gh(args, &pr.repository.host)?;
            let parsed = super::review_metadata::parse_graphql_page(&output)?;
            if all.viewer_login.is_none() {
                all.viewer_login = parsed.metadata.viewer_login;
            }
            all.reviews.extend(parsed.metadata.reviews);
            cursor = next_cursor(parsed.page_info);
            if cursor.is_none() {
                break;
            }
        }
        Ok(all)
    }

    /// Local blob when the checkout has the PR's SHA, REST otherwise. The PR's
    /// exact SHAs may or may not be present locally; we silently fall back.
    fn fetch_file_content(&self, request: ForgeFileLinesRequest) -> Result<String> {
        match self
            .local_checkout
            .as_deref()
            .and_then(|root| read_blob(root, request.sha(), request.path.as_path()))
        {
            Some(content) => Ok(content),
            None => self.fetch_file_via_api(&request),
        }
    }

    fn file_line_count(&self, request: ForgeFileLinesRequest) -> Result<u32> {
        let content = self.fetch_file_content(request)?;
        Ok(content.lines().count() as u32)
    }

    /// One `git cat-file --batch` for the blobs the checkout has, then one
    /// GraphQL query per [`BLOB_TEXTS_PER_QUERY`] files for the rest (the PR
    /// head is often not fetched yet). Blobs GraphQL can't return as text, and
    /// every blob of a query that fails, fall back to a REST call each.
    fn file_line_counts(&self, requests: Vec<ForgeFileLinesRequest>) -> Vec<Option<u32>> {
        let specs: Vec<String> = requests
            .iter()
            .map(|r| {
                let path = forge_path(&r.path);
                format!("{}:{path}", r.sha())
            })
            .collect();
        let mut counts = vec![None; requests.len()];
        if let Some(root) = self.local_checkout.as_deref()
            && let Ok(blobs) = read_git_objects_without_lazy_fetch(
                root,
                specs.iter().cloned().enumerate().collect(),
            )
        {
            for (i, content) in blobs {
                counts[i] = Some(content.lines().count() as u32);
            }
        }

        let missing: Vec<usize> = (0..requests.len())
            .filter(|&i| counts[i].is_none())
            .collect();
        for chunk in missing.chunks(BLOB_TEXTS_PER_QUERY) {
            let chunk_specs: Vec<&str> = chunk.iter().map(|&i| specs[i].as_str()).collect();
            if let Ok(texts) = self.fetch_blob_texts(&requests[0].repository, &chunk_specs) {
                for (&i, text) in chunk.iter().zip(texts) {
                    counts[i] = text.map(|text| text.lines().count() as u32);
                }
            }
        }

        for (i, request) in requests.into_iter().enumerate() {
            if counts[i].is_none() {
                counts[i] = self.file_line_count(request).ok();
            }
        }
        counts
    }

    fn create_review(
        &self,
        pr: &PullRequestDetails,
        request: CreateReviewRequest<'_>,
    ) -> Result<GhCreateReviewResponse> {
        let payload = build_review_payload(
            request.commit_id,
            request.body,
            request.event,
            request.comments,
        );
        let output = self.post_review_json(pr, "", &payload)?;
        parse_create_review_response(&output)
    }

    fn can_set_draft_state(&self) -> bool {
        true
    }

    fn set_draft_state(&self, pr: &PullRequestDetails, draft: bool) -> Result<Option<String>> {
        let mut args = vec![
            "pr".to_string(),
            "ready".to_string(),
            pr.number.to_string(),
            "--repo".to_string(),
            gh_repo_arg(&pr.repository),
        ];
        if draft {
            args.push("--undo".to_string());
        }
        self.runner
            .run(&args)
            .map_err(|err| map_set_draft_error(err, &pr.repository.host))?;
        Ok(None)
    }

    fn supports_thread_replies(&self) -> bool {
        true
    }

    /// The REST review payload cannot carry replies, so the review is opened
    /// pending, each reply is added to it, and the event (if any) submits it.
    /// A failure after the review exists deletes it, so nothing is posted.
    fn create_review_with_replies(
        &self,
        pr: &PullRequestDetails,
        request: CreateReviewRequest<'_>,
        replies: &[ThreadReply],
    ) -> Result<GhCreateReviewResponse> {
        if replies.is_empty() {
            return self.create_review(pr, request);
        }
        let event = request.event.github_event();
        let body = request.body;
        let payload = build_review_payload(
            request.commit_id,
            request.body,
            SubmitEvent::Draft,
            request.comments,
        );
        let output = self.post_review_json(pr, "", &payload)?;
        let pending = parse_create_review_response(&output)?;
        let finish = || -> Result<GhCreateReviewResponse> {
            let node_id = serde_json::from_str::<serde_json::Value>(&output)?
                .get("node_id")
                .and_then(|v| v.as_str())
                .map(str::to_string)
                .ok_or_else(|| {
                    TuicrError::Forge("Create-review response missing `node_id`".to_string())
                })?;
            for reply in replies {
                self.add_thread_reply(pr, &node_id, reply)?;
            }
            let Some(event) = event else {
                return Ok(pending.clone());
            };
            let mut submit = serde_json::json!({ "event": event });
            if !body.is_empty() {
                submit["body"] = serde_json::Value::from(body);
            }
            let output = self.post_review_json(pr, &format!("/{}/events", pending.id), &submit)?;
            parse_create_review_response(&output)
        };
        finish().map_err(|err| match self.delete_pending_review(pr, pending.id) {
            Ok(()) => err,
            Err(_) => TuicrError::Forge(format!(
                "{err}; the pending review #{} is left on GitHub, discard it there",
                pending.id
            )),
        })
    }
}

impl<R> GitHubGhBackend<R>
where
    R: GhCommandRunner,
{
    /// POST `payload` on stdin to `pulls/<n>/reviews<suffix>`; the raw response.
    fn post_review_json(
        &self,
        pr: &PullRequestDetails,
        suffix: &str,
        payload: &serde_json::Value,
    ) -> Result<String> {
        let mut args = vec![
            "api".to_string(),
            format!(
                "repos/{}/{}/pulls/{}/reviews{suffix}",
                pr.repository.owner, pr.repository.name, pr.number,
            ),
            "--method".to_string(),
            "POST".to_string(),
            "--input".to_string(),
            "-".to_string(),
        ];
        push_hostname(&mut args, &pr.repository.host);
        self.runner
            .run_with_stdin(&args, &serde_json::to_string(payload)?)
            .map_err(|err| map_create_review_error(err, &pr.repository.host))
    }

    fn add_thread_reply(
        &self,
        pr: &PullRequestDetails,
        review_node_id: &str,
        reply: &ThreadReply,
    ) -> Result<()> {
        let mut args = vec![
            "api".to_string(),
            "graphql".to_string(),
            "-f".to_string(),
            "query=mutation($threadId: ID!, $reviewId: ID!, $body: String!) { \
             addPullRequestReviewThreadReply(input: {pullRequestReviewThreadId: $threadId, \
             pullRequestReviewId: $reviewId, body: $body}) { comment { id } } }"
                .to_string(),
            "-f".to_string(),
            format!("threadId={}", reply.thread_id),
            "-f".to_string(),
            format!("reviewId={review_node_id}"),
            "-f".to_string(),
            format!("body={}", reply.body),
        ];
        push_hostname(&mut args, &pr.repository.host);
        self.run_gh(args, &pr.repository.host).map(|_| ())
    }

    fn delete_pending_review(&self, pr: &PullRequestDetails, review_id: u64) -> Result<()> {
        let mut args = vec![
            "api".to_string(),
            format!(
                "repos/{}/{}/pulls/{}/reviews/{review_id}",
                pr.repository.owner, pr.repository.name, pr.number,
            ),
            "--method".to_string(),
            "DELETE".to_string(),
        ];
        push_hostname(&mut args, &pr.repository.host);
        self.run_gh(args, &pr.repository.host).map(|_| ())
    }

    fn build_review_threads_args(
        &self,
        pr: &PullRequestDetails,
        cursor: Option<&str>,
    ) -> Vec<String> {
        self.build_graphql_args(pr, &build_query(cursor), cursor)
    }

    fn build_review_summaries_args(
        &self,
        pr: &PullRequestDetails,
        cursor: Option<&str>,
    ) -> Vec<String> {
        self.build_graphql_args(pr, &build_reviews_query(cursor), cursor)
    }

    fn build_review_metadata_args(
        &self,
        pr: &PullRequestDetails,
        cursor: Option<&str>,
    ) -> Vec<String> {
        self.build_graphql_args(pr, &super::review_metadata::build_query(cursor), cursor)
    }

    fn build_graphql_args(
        &self,
        pr: &PullRequestDetails,
        query: &str,
        cursor: Option<&str>,
    ) -> Vec<String> {
        let mut args = vec![
            "api".to_string(),
            "graphql".to_string(),
            "-f".to_string(),
            format!("query={query}"),
            // `-f` keeps string variables strings (a repo named "2024" or
            // "true" must not be coerced); only `number` needs `-F`.
            "-f".to_string(),
            format!("owner={}", pr.repository.owner),
            "-f".to_string(),
            format!("name={}", pr.repository.name),
            "-F".to_string(),
            format!("number={}", pr.number),
        ];
        if let Some(c) = cursor {
            args.push("-f".to_string());
            args.push(format!("after={c}"));
        }
        // Enterprise host routing — `gh api graphql --hostname` picks the
        // correct endpoint when the repo lives on a non-default host.
        push_hostname(&mut args, &pr.repository.host);
        args
    }

    /// Committer date of each listed PR's newest commit, keyed by PR number,
    /// in one GraphQL query. `gh pr list --json commits` would instead fetch
    /// up to 100 commits, each with up to 100 authors, for every PR on the
    /// page. A PR missing from the response is missing from the map.
    fn fetch_last_commit_dates(
        &self,
        repository: &ForgeRepository,
        numbers: &[u64],
    ) -> Result<HashMap<u64, DateTime<Utc>>> {
        if numbers.is_empty() {
            return Ok(HashMap::new());
        }
        let fields: Vec<String> = numbers
            .iter()
            .map(|n| {
                format!(
                    "pr{n}: pullRequest(number: {n}) {{ commits(last: 1) {{ nodes {{ commit {{ committedDate }} }} }} }}"
                )
            })
            .collect();
        let query = format!(
            "query($owner: String!, $name: String!) {{ repository(owner: $owner, name: $name) {{ {} }} }}",
            fields.join(" ")
        );
        let mut args = vec![
            "api".to_string(),
            "graphql".to_string(),
            "-f".to_string(),
            format!("query={query}"),
            "-f".to_string(),
            format!("owner={}", repository.owner),
            "-f".to_string(),
            format!("name={}", repository.name),
        ];
        push_hostname(&mut args, &repository.host);
        let output = self.run_gh(args, &repository.host)?;
        let value: serde_json::Value = serde_json::from_str(&output)?;
        let prs = &value["data"]["repository"];
        Ok(numbers
            .iter()
            .filter_map(|&n| {
                let date = prs[format!("pr{n}")]["commits"]["nodes"][0]["commit"]["committedDate"]
                    .as_str()?;
                let date = DateTime::parse_from_rfc3339(date).ok()?;
                Some((n, date.with_timezone(&Utc)))
            })
            .collect())
    }

    /// Read `<sha>:<path>` blobs as text with one GraphQL query, in order.
    /// `None` for a blob GitHub won't return whole as text: missing, binary or
    /// truncated.
    fn fetch_blob_texts(
        &self,
        repository: &ForgeRepository,
        specs: &[&str],
    ) -> Result<Vec<Option<String>>> {
        let variables: Vec<String> = (0..specs.len())
            .map(|i| format!("$e{i}: String!"))
            .collect();
        let fields: Vec<String> = (0..specs.len())
            .map(|i| {
                format!("f{i}: object(expression: $e{i}) {{ ... on Blob {{ text isTruncated }} }}")
            })
            .collect();
        let query = format!(
            "query($owner: String!, $name: String!, {}) {{ repository(owner: $owner, name: $name) {{ {} }} }}",
            variables.join(", "),
            fields.join(" ")
        );
        // `-f`, not `-F`: values stay strings, so a path that looks like a
        // number or starts with `@` is never coerced or read as a file.
        let mut args = vec![
            "api".to_string(),
            "graphql".to_string(),
            "-f".to_string(),
            format!("query={query}"),
            "-f".to_string(),
            format!("owner={}", repository.owner),
            "-f".to_string(),
            format!("name={}", repository.name),
        ];
        for (i, spec) in specs.iter().enumerate() {
            args.push("-f".to_string());
            args.push(format!("e{i}={spec}"));
        }
        push_hostname(&mut args, &repository.host);
        let output = self.run_gh(args, &repository.host)?;
        let value: serde_json::Value = serde_json::from_str(&output)?;
        let blobs = &value["data"]["repository"];
        Ok((0..specs.len())
            .map(|i| {
                let blob = &blobs[format!("f{i}")];
                match blob["isTruncated"].as_bool() {
                    Some(false) => blob["text"].as_str().map(str::to_owned),
                    _ => None,
                }
            })
            .collect())
    }

    fn fetch_file_via_api(&self, request: &ForgeFileLinesRequest) -> Result<String> {
        // `gh api repos/<owner>/<repo>/contents/<path>?ref=<sha>` returns a
        // JSON object with base64-encoded `content` for text files. The
        // `Accept: application/vnd.github.raw` header skips JSON wrapping
        // and returns raw bytes, which we use here to keep parsing simple
        // and binary-safe (callers already gate binary files out).
        let endpoint = format!(
            "repos/{}/{}/contents/{}?ref={}",
            request.repository.owner,
            request.repository.name,
            percent_encode_path(&forge_path(&request.path)),
            percent_encode_component(request.sha()),
        );
        let mut args = vec![
            "api".to_string(),
            "-H".to_string(),
            "Accept: application/vnd.github.raw".to_string(),
        ];
        push_hostname(&mut args, &request.repository.host);
        args.push(endpoint);
        self.run_gh(args, &request.repository.host)
    }
}

pub fn parse_pull_request_target(input: &str) -> Result<PullRequestTarget> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return malformed_target(input);
    }

    if let Some(target) = parse_numeric_target(trimmed) {
        return Ok(target);
    }
    if let Some(target) = parse_url_target(trimmed) {
        return Ok(target);
    }
    if let Some(target) = parse_repo_hash_target(trimmed) {
        return Ok(target);
    }

    malformed_target(input)
}

pub fn parse_github_remote_url(remote_url: &str) -> Option<ForgeRepository> {
    let trimmed = trim_url_suffix(remote_url.trim());
    if trimmed.is_empty() {
        return None;
    }

    if let Some((host, path)) = parse_scp_like_remote(trimmed) {
        let resolved = resolve_ssh_hostname(host);
        return repository_from_path(&resolved, path);
    }

    let without_scheme = strip_scheme(trimmed).unwrap_or(trimmed);
    let without_user = without_scheme
        .rsplit_once('@')
        .map(|(_, rest)| rest)
        .unwrap_or(without_scheme);
    let (host, path) = without_user.split_once('/')?;
    repository_from_path(normalize_ssh_transport_host(strip_port(host)), path)
}

fn parse_numeric_target(target: &str) -> Option<PullRequestTarget> {
    if !target.chars().all(|ch| ch.is_ascii_digit()) {
        return None;
    }
    let number = target.parse::<u64>().ok()?;
    if number == 0 {
        return None;
    }
    Some(PullRequestTarget::number(number, target))
}

fn parse_url_target(target: &str) -> Option<PullRequestTarget> {
    let without_scheme = strip_scheme(target)?;
    let trimmed = trim_url_suffix(without_scheme);
    let mut parts = trimmed.split('/').filter(|part| !part.is_empty());
    let host = strip_port(strip_userinfo(parts.next()?));
    let owner = parts.next()?;
    let repo = parts.next()?;
    let segment = parts.next()?;
    let (number, repository) = if segment == "pull" {
        // GitHub: /<owner>/<repo>/pull/<n>
        (
            parts.next()?.parse::<u64>().ok()?,
            ForgeRepository::github(host, owner, strip_git_suffix(repo)),
        )
    } else if segment == "-" {
        // GitLab: /<owner>/<repo>/-/merge_requests/<n>
        if parts.next()? != "merge_requests" {
            return None;
        }
        (
            parts.next()?.parse::<u64>().ok()?,
            ForgeRepository::gitlab(host, owner, strip_git_suffix(repo)),
        )
    } else {
        return None;
    };
    if number == 0 {
        return None;
    }

    Some(PullRequestTarget::with_repository(
        repository, number, target,
    ))
}

fn parse_repo_hash_target(target: &str) -> Option<PullRequestTarget> {
    let (repo_part, number_part) = target.split_once('#')?;
    let number = number_part.parse::<u64>().ok()?;
    if number == 0 {
        return None;
    }
    let parts = repo_part
        .split('/')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>();
    let repository = match parts.as_slice() {
        [owner, repo] => {
            ForgeRepository::github(DEFAULT_GITHUB_HOST, *owner, strip_git_suffix(repo))
        }
        // A dotless first segment is a GitLab subgroup (`group/sub/repo#N`),
        // not a host: leave it to the GitLab target parser.
        [host, owner, repo] if host.contains('.') => {
            forge_repo_from_host(strip_port(host), owner, strip_git_suffix(repo))
        }
        _ => return None,
    };

    Some(PullRequestTarget::with_repository(
        repository, number, target,
    ))
}

/// Build a `ForgeRepository` from host/owner/repo, picking the forge kind
/// based on the host name.
fn forge_repo_from_host(host: &str, owner: &str, repo: &str) -> ForgeRepository {
    crate::forge::parse_any_remote_url(&format!("https://{host}/{owner}/{repo}"))
        .unwrap_or_else(|| ForgeRepository::github(host, owner, repo))
}

fn strip_userinfo(host: &str) -> &str {
    host.rsplit_once('@').map(|(_, h)| h).unwrap_or(host)
}

/// Resolve an SSH host alias to its real `HostName` via `~/.ssh/config`.
/// Returns the alias unchanged when the config is missing, unreadable, or
/// contains no matching block.
///
/// Limitations: only exact `Host` patterns are matched. Wildcard (`*`),
/// negation (`!`), `Match`, and `Include` directives are not supported;
/// a `Host`/`HostName` pair that depends on any of those falls back to
/// the alias unchanged.
fn resolve_ssh_hostname(alias: &str) -> String {
    let resolved = read_ssh_hostname(alias);
    normalize_ssh_transport_host(&resolved).to_string()
}

/// Map GitHub's documented SSH-over-HTTPS transport host back to its API host.
///
/// Users behind networks that block port 22 follow GitHub's [SSH-over-443
/// workaround](https://docs.github.com/en/authentication/troubleshooting-ssh/using-ssh-over-the-https-port)
/// and set `Hostname ssh.github.com` for `github.com` in `~/.ssh/config`. The
/// resolved hostname is correct for git transport but `ssh.github.com` is not
/// a real DNS name for API calls — only `github.com`/`api.github.com` is.
fn normalize_ssh_transport_host(host: &str) -> &str {
    if host.eq_ignore_ascii_case("ssh.github.com") {
        "github.com"
    } else {
        host
    }
}

fn repository_from_path(host: &str, path: &str) -> Option<ForgeRepository> {
    let mut parts = path.split('/').filter(|part| !part.is_empty());
    let owner = parts.next()?;
    let repo = parts.next()?;
    Some(ForgeRepository::github(
        host,
        owner,
        strip_git_suffix(trim_url_suffix(repo)),
    ))
}

fn strip_git_suffix(value: &str) -> &str {
    value.strip_suffix(".git").unwrap_or(value)
}

/// Cursor of the next GraphQL page, or `None` when pagination is over.
fn next_cursor(page_info: Option<GhPageInfo>) -> Option<String> {
    page_info
        .filter(|info| info.has_next_page)
        .and_then(|info| info.end_cursor)
}

/// Route a `gh api` call to a GitHub Enterprise host; github.com is the default.
fn push_hostname(args: &mut Vec<String>, host: &str) {
    if host != DEFAULT_GITHUB_HOST {
        args.push("--hostname".to_string());
        args.push(host.to_string());
    }
}

fn gh_repo_arg(repository: &ForgeRepository) -> String {
    if repository.host == DEFAULT_GITHUB_HOST {
        repository.slug()
    } else {
        format!("{}/{}", repository.host, repository.slug())
    }
}

fn map_gh_error(error: GhCommandError, host: &str) -> TuicrError {
    match error {
        GhCommandError::MissingGh => TuicrError::Forge(
            "GitHub integration requires `gh`.\nInstall GitHub CLI and run `gh auth login`."
                .to_string(),
        ),
        GhCommandError::Failed { stderr, .. } if looks_like_auth_failure(&stderr) => {
            TuicrError::Forge(format!(
                "GitHub authentication failed.\nRun `gh auth login` for {host}."
            ))
        }
        GhCommandError::Failed { stderr, status } => {
            let detail = if stderr.is_empty() {
                status
                    .map(|code| format!("gh exited with status {code}"))
                    .unwrap_or_else(|| "gh command failed".to_string())
            } else {
                stderr
            };
            TuicrError::Forge(format!("GitHub command failed: {detail}"))
        }
    }
}

fn looks_like_auth_failure(stderr: &str) -> bool {
    let lower = stderr.to_ascii_lowercase();
    lower.contains("gh auth login")
        || lower.contains("not logged in")
        || lower.contains("not logged into")
        || lower.contains("authentication failed")
        || lower.contains("requires authentication")
}

fn looks_like_permission_failure(stderr: &str) -> bool {
    let lower = stderr.to_ascii_lowercase();
    lower.contains("resource not accessible by integration")
        || lower.contains("must have pull request write")
        || lower.contains("http 403")
        || lower.contains("status: 403")
        || lower.contains("403 forbidden")
}

fn looks_like_pending_review_conflict(stderr: &str) -> bool {
    let lower = stderr.to_ascii_lowercase();
    lower.contains("only have one pending review per pull request")
}

fn looks_like_unknown_commit(stderr: &str) -> bool {
    let lower = stderr.to_ascii_lowercase();
    lower.contains("commitoid is not part of the pull request")
        || lower.contains("commit_id is not part of the pull request")
}

/// Error mapping specific to create-review. Permission failures get their
/// own message per the spec; pending-review conflicts and unknown-commit
/// 422s get actionable messages too. Other failures fall through to the
/// standard missing-gh / auth / generic mapping.
fn map_create_review_error(error: GhCommandError, host: &str) -> TuicrError {
    if let GhCommandError::Failed { stderr, .. } = &error {
        if looks_like_permission_failure(stderr) {
            return TuicrError::Forge(
                "Cannot submit review: GitHub token lacks pull request write permission."
                    .to_string(),
            );
        }
        if looks_like_pending_review_conflict(stderr) {
            return TuicrError::Forge(
                "You already have a pending review on this PR. Finish or discard it on GitHub, then try again."
                    .to_string(),
            );
        }
        if looks_like_unknown_commit(stderr) {
            return TuicrError::Forge(
                "GitHub rejected the review: the selected commit is not part of this PR (it may have been removed by a force-push). Reload with :e and try again."
                    .to_string(),
            );
        }
    }
    map_gh_error(error, host)
}

fn map_set_draft_error(error: GhCommandError, host: &str) -> TuicrError {
    if let GhCommandError::Failed { stderr, .. } = &error
        && looks_like_permission_failure(stderr)
    {
        return TuicrError::Forge(
            "Cannot change draft state: you lack write access to this PR.".to_string(),
        );
    }
    map_gh_error(error, host)
}

/// Parse the GitHub `pulls/<n>/reviews` response into our minimal shape.
/// GitHub returns more fields; we only extract what the App needs.
fn parse_create_review_response(output: &str) -> Result<GhCreateReviewResponse> {
    let value: serde_json::Value = serde_json::from_str(output)?;
    let id = value
        .get("id")
        .and_then(|v| v.as_u64())
        .ok_or_else(|| TuicrError::Forge("Create-review response missing `id`".to_string()))?;
    let html_url = value
        .get("html_url")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let state = value
        .get("state")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    Ok(GhCreateReviewResponse {
        id,
        html_url,
        state,
    })
}

fn malformed_target<T>(input: &str) -> Result<T> {
    Err(TuicrError::Forge(format!(
        "Malformed GitHub pull request target: `{input}`"
    )))
}

#[cfg(test)]
pub(crate) mod tests_fixture {
    pub const SIMPLE_PATCH: &str = r##"diff --git a/src/lib.rs b/src/lib.rs
index 1111111..2222222 100644
--- a/src/lib.rs
+++ b/src/lib.rs
@@ -1,3 +1,3 @@
 pub fn answer() -> u32 {
-    41
+    42
 }
"##;
}

#[cfg(test)]
mod tests {
    use crate::forge::remote_url::resolve_ssh_hostname_from_config;
    use std::fs;
    use std::sync::Mutex;

    use chrono::TimeZone;

    use super::*;
    use crate::forge::traits::ForgeBackend;

    const PR_LIST_JSON: &str = r##"
[
  {
    "number": 148,
    "title": "Add forge-backed PR review",
    "author": { "login": "alice" },
    "headRefName": "forge-review",
    "baseRefName": "main",
    "updatedAt": "2026-05-12T18:30:00Z",
    "url": "https://github.com/agavra/tuicr/pull/148",
    "state": "OPEN",
    "isDraft": false
  },
  {
    "number": 125,
    "title": "Support fetching and pushing reviews",
    "author": { "login": "YPares" },
    "headRefName": "reviews",
    "baseRefName": "main",
    "updatedAt": "2026-05-08T10:00:00Z",
    "url": "https://github.com/agavra/tuicr/pull/125",
    "state": "OPEN",
    "isDraft": true
  }
]
"##;

    // Only #148 has a commit; #125 resolves without one.
    const LAST_COMMIT_JSON: &str = r##"
{
  "data": {
    "repository": {
      "pr148": { "commits": { "nodes": [ { "commit": { "committedDate": "2026-03-01T09:00:00Z" } } ] } },
      "pr125": { "commits": { "nodes": [] } }
    }
  }
}
"##;

    const PR_VIEW_JSON: &str = r##"
{
  "number": 125,
  "title": "Support fetching and pushing reviews",
  "url": "https://github.com/agavra/tuicr/pull/125",
  "state": "OPEN",
  "isDraft": false,
  "author": { "login": "alice" },
  "headRefName": "reviews",
  "baseRefName": "main",
  "headRefOid": "abcdef1234567890",
  "baseRefOid": "1234567890abcdef",
  "body": "Review workflow",
  "updatedAt": "2026-05-12T18:30:00Z",
  "closed": false,
  "mergedAt": null
}
"##;

    const PR_PATCH: &str = r##"
diff --git a/src/lib.rs b/src/lib.rs
index 1111111..2222222 100644
--- a/src/lib.rs
+++ b/src/lib.rs
@@ -1,3 +1,3 @@
 pub fn answer() -> u32 {
-    41
+    42
 }
"##;

    #[derive(Default)]
    struct FakeGhRunner {
        calls: Mutex<Vec<Vec<String>>>,
        /// Captured stdin payloads, paired in order with `calls` entries that
        /// went through `run_with_stdin`. Empty for plain `run` invocations.
        stdin_calls: Mutex<Vec<(Vec<String>, String)>>,
        /// When set, `run_with_stdin` returns this error instead of a stub
        /// success response. Lets tests exercise error mapping.
        stdin_error: Mutex<Option<GhCommandError>>,
        /// When set, the PR list's last-commit GraphQL query fails.
        last_commit_error: Mutex<bool>,
        /// When set, `run_with_stdin` returns this body as the success output.
        /// Defaults to `CREATE_REVIEW_RESPONSE_JSON` when None.
        stdin_response: Mutex<Option<String>>,
        /// When set, the thread-reply GraphQL mutation fails.
        reply_error: Mutex<bool>,
    }

    impl GhCommandRunner for FakeGhRunner {
        fn run(&self, args: &[String]) -> GhCommandResult<String> {
            self.calls.lock().unwrap().push(args.to_vec());
            match args.first().map(String::as_str) {
                // gh pr list/view/diff — second arg is the subcommand.
                Some("pr") => match args.get(1).map(String::as_str) {
                    Some("list") => Ok(PR_LIST_JSON.to_string()),
                    Some("view") => Ok(PR_VIEW_JSON.to_string()),
                    Some("diff") => Ok(PR_PATCH.to_string()),
                    _ => Err(GhCommandError::Failed {
                        status: Some(1),
                        stderr: "unexpected pr command".to_string(),
                    }),
                },
                // gh api graphql — dispatch by the query body so the
                // mock returns shape-appropriate fixtures for both the
                // reviewThreads and reviews queries.
                Some("api") if args.get(1).map(String::as_str) == Some("graphql") => {
                    let query = args
                        .iter()
                        .find(|a| a.starts_with("query="))
                        .map(String::as_str)
                        .unwrap_or("");
                    if query.contains("commits(last: 1)") {
                        if *self.last_commit_error.lock().unwrap() {
                            return Err(GhCommandError::Failed {
                                status: Some(1),
                                stderr: "rate limited".to_string(),
                            });
                        }
                        Ok(LAST_COMMIT_JSON.to_string())
                    } else if query.contains("reviewThreads(") {
                        Ok(REVIEW_THREADS_JSON.to_string())
                    } else if query.contains("viewer { login }") && query.contains("commit { oid }")
                    {
                        Ok(REVIEW_METADATA_JSON.to_string())
                    } else if query.contains("reviews(") {
                        Ok(REVIEW_SUMMARIES_JSON.to_string())
                    } else if query.contains("addPullRequestReviewThreadReply") {
                        if *self.reply_error.lock().unwrap() {
                            return Err(GhCommandError::Failed {
                                status: Some(1),
                                stderr: "thread is locked".to_string(),
                            });
                        }
                        Ok(r#"{"data":{"addPullRequestReviewThreadReply":{"comment":{"id":"PRRC_9"}}}}"#.to_string())
                    } else {
                        Err(GhCommandError::Failed {
                            status: Some(1),
                            stderr: "unexpected graphql query".to_string(),
                        })
                    }
                }
                // gh api repos/.../pulls/<n>/commits (commit list).
                Some("api")
                    if args
                        .iter()
                        .any(|a| a.contains("/pulls/") && a.contains("/files")) =>
                {
                    Ok(PR_FILES_JSON.to_string())
                }
                Some("api")
                    if args
                        .iter()
                        .any(|a| a.contains("/pulls/") && a.contains("/commits")) =>
                {
                    Ok(PR_COMMITS_JSON.to_string())
                }
                // gh api repos/.../compare/<base>...<head>. The range diff
                // asks for `Accept: ...diff` and gets patch text; without
                // that header the same endpoint is the merge-base lookup and
                // returns JSON.
                Some("api") if args.iter().any(|a| a.contains("/compare/")) => {
                    if args
                        .iter()
                        .any(|a| a == "Accept: application/vnd.github.diff")
                    {
                        Ok(COMPARE_DIFF.to_string())
                    } else {
                        Ok(COMPARE_JSON.to_string())
                    }
                }
                Some("api") if args.iter().any(|a| a == "DELETE") => Ok("{}".to_string()),
                _ => Err(GhCommandError::Failed {
                    status: Some(1),
                    stderr: "unexpected command".to_string(),
                }),
            }
        }

        fn run_with_stdin(&self, args: &[String], stdin: &str) -> GhCommandResult<String> {
            self.calls.lock().unwrap().push(args.to_vec());
            self.stdin_calls
                .lock()
                .unwrap()
                .push((args.to_vec(), stdin.to_string()));
            if let Some(err) = self.stdin_error.lock().unwrap().clone() {
                return Err(err);
            }
            Ok(self
                .stdin_response
                .lock()
                .unwrap()
                .clone()
                .unwrap_or_else(|| CREATE_REVIEW_RESPONSE_JSON.to_string()))
        }
    }

    const CREATE_REVIEW_RESPONSE_JSON: &str = r##"{
        "id": 123456,
        "html_url": "https://github.com/agavra/tuicr/pull/125#pullrequestreview-123456",
        "state": "COMMENTED"
    }"##;

    const PR_COMMITS_JSON: &str = r##"[
        {
            "sha": "aaaaaaa1111111111111111111111111111aaaa",
            "commit": {
                "message": "First commit\n\nbody text",
                "author": { "name": "Alice", "email": "a@x", "date": "2026-05-10T10:00:00Z" }
            }
        },
        {
            "sha": "bbbbbbb2222222222222222222222222222bbbb",
            "commit": {
                "message": "Second commit",
                "author": { "name": "Bob", "email": "b@x", "date": "2026-05-11T10:00:00Z" }
            }
        }
    ]"##;

    const PR_FILES_JSON: &str = r##"[{"filename":"src/lib.rs","status":"modified"}]"##;

    /// `compare` without the diff Accept header. Carries both readers of this
    /// endpoint: the file metadata the range diff pairs with the patch, and
    /// the merge base. `merge_base_commit.sha` deliberately differs from the
    /// `baseaaa` tip the mock reports as `baseRefOid` — that drift is exactly
    /// what `resolve_diff_base_sha` exists to correct.
    const COMPARE_JSON: &str = r##"{
        "status": "diverged",
        "merge_base_commit": { "sha": "mergebase111" },
        "commits": [],
        "files": [{"filename":"src/lib.rs","status":"modified"}]
    }"##;

    const COMPARE_DIFF: &str = r##"diff --git a/src/lib.rs b/src/lib.rs
index 1111111..2222222 100644
--- a/src/lib.rs
+++ b/src/lib.rs
@@ -1,3 +1,3 @@
 pub fn answer() -> u32 {
-    41
+    42
 }
"##;

    const REVIEW_THREADS_JSON: &str = r##"{
        "data": {
            "repository": {
                "pullRequest": {
                    "reviewThreads": {
                        "pageInfo": { "hasNextPage": false, "endCursor": null },
                        "nodes": [
                            {
                                "id": "PRRT_1",
                                "isResolved": false,
                                "isOutdated": false,
                                "path": "src/lib.rs",
                                "line": 42,
                                "diffSide": "RIGHT",
                                "comments": {
                                    "nodes": [
                                        {
                                            "id": "PRRC_1",
                                            "body": "remote one",
                                            "author": { "login": "alice" },
                                            "url": "https://example.com/1"
                                        }
                                    ]
                                }
                            }
                        ]
                    }
                }
            }
        }
    }"##;

    const REVIEW_SUMMARIES_JSON: &str = r##"{
        "data": {
            "repository": {
                "pullRequest": {
                    "reviews": {
                        "pageInfo": { "hasNextPage": false, "endCursor": null },
                        "nodes": [
                            {
                                "id": "PRR_1",
                                "state": "COMMENTED",
                                "body": "Overall LGTM",
                                "author": { "login": "alice" },
                                "submittedAt": "2026-05-12T18:30:00Z",
                                "url": "https://example.com/r/1"
                            }
                        ]
                    }
                }
            }
        }
    }"##;

    const REVIEW_METADATA_JSON: &str = r##"{
        "data": {
            "viewer": { "login": "ronen-hoffer" },
            "repository": {
                "pullRequest": {
                    "reviews": {
                        "pageInfo": { "hasNextPage": false, "endCursor": null },
                        "nodes": [
                            {
                                "author": { "login": "alice" },
                                "submittedAt": "2026-05-12T18:30:00Z",
                                "commit": { "oid": "aaaaaaa1111111111111111111111111111aaaa" }
                            },
                            {
                                "author": { "login": "ronen-hoffer" },
                                "submittedAt": "2026-05-13T09:00:00Z",
                                "commit": { "oid": "bbbbbbb2222222222222222222222222222bbbb" }
                            }
                        ]
                    }
                }
            }
        }
    }"##;

    fn repo() -> ForgeRepository {
        ForgeRepository::github("github.com", "agavra", "tuicr")
    }

    #[test]
    fn repository_display_name_omits_github_com() {
        assert_eq!(repo().display_name(), "agavra/tuicr");
        assert_eq!(
            ForgeRepository::github("github.example.com", "agavra", "tuicr").display_name(),
            "github.example.com/agavra/tuicr"
        );
    }

    #[test]
    fn parses_numeric_pull_request_target() {
        let target = parse_pull_request_target("125").unwrap();
        assert_eq!(target.number, 125);
        assert_eq!(target.repository, None);
    }

    #[test]
    fn parses_owner_repo_pull_request_target() {
        let target = parse_pull_request_target("agavra/tuicr#125").unwrap();
        assert_eq!(target.number, 125);
        assert_eq!(target.repository.unwrap(), repo());
    }

    #[test]
    fn parses_enterprise_owner_repo_pull_request_target() {
        let target = parse_pull_request_target("github.example.com/agavra/tuicr#125").unwrap();
        let repository = target.repository.unwrap();
        assert_eq!(repository.host, "github.example.com");
        assert_eq!(repository.slug(), "agavra/tuicr");
    }

    #[test]
    fn leaves_dotless_three_segment_shorthand_to_gitlab() {
        assert!(parse_pull_request_target("group/subgroup/repo#42").is_err());
    }

    #[test]
    fn strips_port_from_host_qualified_shorthand() {
        let target = parse_pull_request_target("github.example.com:443/agavra/tuicr#125").unwrap();
        assert_eq!(target.repository.unwrap().host, "github.example.com");
    }

    #[test]
    fn parses_full_pull_request_url() {
        let target = parse_pull_request_target("https://github.com/agavra/tuicr/pull/125").unwrap();
        assert_eq!(target.number, 125);
        assert_eq!(target.repository.unwrap(), repo());
    }

    #[test]
    fn parses_enterprise_pull_url_as_github_even_when_host_contains_gitlab() {
        let target =
            parse_pull_request_target("https://gitlab.ghe.company.com/agavra/tuicr/pull/125")
                .unwrap();
        let repository = target.repository.unwrap();
        assert_eq!(target.number, 125);
        assert_eq!(repository.kind, crate::forge::traits::ForgeKind::GitHub);
        assert_eq!(repository.host, "gitlab.ghe.company.com");
        assert_eq!(repository.slug(), "agavra/tuicr");
    }

    #[test]
    fn rejects_malformed_pull_request_target() {
        let err = parse_pull_request_target("agavra/tuicr/pulls/125").unwrap_err();
        assert!(
            err.to_string()
                .contains("Malformed GitHub pull request target")
        );
    }

    #[test]
    fn parses_https_remote_url() {
        let repository = parse_github_remote_url("https://github.com/agavra/tuicr.git").unwrap();
        assert_eq!(repository, repo());
    }

    #[test]
    fn parses_scp_like_ssh_remote_url() {
        let repository = parse_github_remote_url("git@github.com:agavra/tuicr.git").unwrap();
        assert_eq!(repository, repo());
    }

    #[test]
    fn parses_ssh_remote_url() {
        let repository =
            parse_github_remote_url("ssh://git@github.example.com/agavra/tuicr.git").unwrap();
        assert_eq!(repository.host, "github.example.com");
        assert_eq!(repository.slug(), "agavra/tuicr");
    }

    #[test]
    fn parses_ssh_remote_url_with_custom_port() {
        // GitHub Enterprise instances behind a non-default SSH port must not
        // leak that port into the ForgeRepository host; it breaks `--repo`
        // URL construction against the HTTPS API.
        let repository =
            parse_github_remote_url("ssh://git@github.example.com:2222/agavra/tuicr.git").unwrap();
        assert_eq!(repository.host, "github.example.com");
        assert_eq!(repository.slug(), "agavra/tuicr");
    }

    #[test]
    fn url_target_strips_port_and_userinfo() {
        let t = parse_pull_request_target("https://github.com:443/agavra/tuicr/pull/125").unwrap();
        assert_eq!(t.repository.unwrap().host, "github.com");
        let t = parse_pull_request_target("https://u@github.com/agavra/tuicr/pull/125").unwrap();
        assert_eq!(t.repository.unwrap().host, "github.com");
    }

    #[test]
    fn repo_hash_target_matches_gitlab_host_case_insensitively() {
        let t = parse_pull_request_target("GITLAB.example.com/agavra/tuicr#125").unwrap();
        assert_eq!(
            t.repository.unwrap().kind,
            crate::forge::traits::ForgeKind::GitLab
        );
    }

    #[test]
    fn resolve_ssh_hostname_resolves_alias_to_configured_hostname() {
        // (case name, alias, config, expected hostname)
        let cases: &[(&str, &str, &str, &str)] = &[
            (
                "basic alias",
                "github-work",
                "Host github-work\n    HostName github.com\n",
                "github.com",
            ),
            (
                "tab separator",
                "github-work",
                "Host\tgithub-work\n\tHostName\tgithub.com\n",
                "github.com",
            ),
            (
                "equals separator",
                "github-work",
                "Host=github-work\n    HostName=github.com\n",
                "github.com",
            ),
            (
                "case-insensitive keywords",
                "github-work",
                "host github-work\n    hostname github.com\n",
                "github.com",
            ),
            (
                "trailing comment stripped",
                "github-work",
                "Host github-work\n    HostName github.com # inline comment\n",
                "github.com",
            ),
            (
                "blank and comment lines ignored",
                "github-work",
                "\
# leading comment

Host github-work
    # nested comment
    HostName github.com
",
                "github.com",
            ),
            (
                "multi-pattern block: second pattern",
                "github-work",
                "\
Host github.com github-personal
    HostName github.com

Host github-work
    HostName github.mycompany.com
",
                "github.mycompany.com",
            ),
            (
                "multi-pattern block: first pattern",
                "github-personal",
                "\
Host github.com github-personal
    HostName github.com

Host github-work
    HostName github.mycompany.com
",
                "github.com",
            ),
            (
                "duplicate Host blocks: first wins",
                "github-work",
                "\
Host github-work
    HostName first.example.com

Host github-work
    HostName second.example.com
",
                "first.example.com",
            ),
        ];

        for (name, alias, config, expected) in cases {
            assert_eq!(
                resolve_ssh_hostname_from_config(alias, config),
                *expected,
                "case: {name}",
            );
        }
    }

    #[test]
    fn resolve_ssh_hostname_falls_back_to_alias_when_unresolved() {
        // (case name, alias, config). All cases expect the alias back unchanged.
        let cases: &[(&str, &str, &str)] = &[
            (
                "host not in config",
                "github-work",
                "Host github.com\n    HostName github.com\n",
            ),
            (
                "block has no HostName",
                "github-work",
                "Host github-work\n    User git\n    IdentitiesOnly yes\n",
            ),
            (
                "wildcard patterns unsupported",
                "foo.github.com",
                "\
Host *.github.com
    HostName fallback.example.com

Host *
    HostName catchall.example.com
",
            ),
            (
                "Match directive terminates Host block",
                "github-work",
                "\
Host github-work
Match host github-work
    HostName should-not-leak.example.com
",
            ),
        ];

        for (name, alias, config) in cases {
            assert_eq!(
                resolve_ssh_hostname_from_config(alias, config),
                *alias,
                "case: {name}",
            );
        }
    }

    #[test]
    fn normalizes_github_ssh_over_443_transport_host() {
        // `ssh.github.com` is GitHub's documented SSH-over-HTTPS-port transport
        // host. After resolving ~/.ssh/config it must map back to github.com,
        // otherwise downstream API calls hit the nonexistent api.ssh.github.com.
        assert_eq!(normalize_ssh_transport_host("ssh.github.com"), "github.com");
        assert_eq!(normalize_ssh_transport_host("SSH.GitHub.com"), "github.com");
        assert_eq!(normalize_ssh_transport_host("github.com"), "github.com");
        assert_eq!(
            normalize_ssh_transport_host("github.example.com"),
            "github.example.com"
        );
    }

    #[test]
    fn parses_scp_url_with_ssh_over_443_hostname_rewrite() {
        // ~/.ssh/config rewrites github.com -> ssh.github.com:443 for transport.
        // The forge repository must still report github.com so API calls work.
        let config = "Host github.com\n    HostName ssh.github.com\n    Port 443\n";
        let url = "git@github.com:agavra/tuicr.git";
        let trimmed = trim_url_suffix(url.trim());
        let (host, path) = parse_scp_like_remote(trimmed).unwrap();
        let resolved =
            normalize_ssh_transport_host(&resolve_ssh_hostname_from_config(host, config))
                .to_string();
        let repo = repository_from_path(&resolved, path).unwrap();
        assert_eq!(repo.host, "github.com");
        assert_eq!(repo.slug(), "agavra/tuicr");
    }

    #[test]
    fn parses_ssh_scheme_url_with_ssh_over_443_transport_host() {
        let repo =
            parse_github_remote_url("ssh://git@ssh.github.com:443/agavra/tuicr.git").unwrap();
        assert_eq!(repo.host, "github.com");
        assert_eq!(repo.owner, "agavra");
        assert_eq!(repo.name, "tuicr");
    }

    #[test]
    fn parse_scp_url_with_ssh_alias_resolves_via_config() {
        // End-to-end check on the SCP-style path: alias in the URL gets
        // swapped for the configured HostName before repository construction.
        let config = "Host github-work\n    HostName github.com\n";
        let url = "git@github-work:example-org/example-repo.git";
        let trimmed = trim_url_suffix(url.trim());
        let (host, path) = parse_scp_like_remote(trimmed).unwrap();
        let resolved = resolve_ssh_hostname_from_config(host, config);
        let repo = repository_from_path(&resolved, path).unwrap();
        assert_eq!(repo.host, "github.com");
        assert_eq!(repo.slug(), "example-org/example-repo");
    }

    #[test]
    fn list_pull_requests_uses_gh_json_output() {
        let runner = FakeGhRunner::default();
        let backend = GitHubGhBackend::with_runner(None, runner);
        let result = backend
            .list_pull_requests(PullRequestListQuery::first_page(repo(), 1))
            .unwrap();

        assert_eq!(result.pull_requests.len(), 1);
        assert!(result.has_more);
        assert_eq!(result.total_loaded, 1);
        assert_eq!(result.pull_requests[0].number, 148);
        assert_eq!(result.pull_requests[0].author.as_deref(), Some("alice"));

        let calls = backend.runner.calls.lock().unwrap();
        assert_eq!(
            calls[0],
            vec![
                "pr",
                "list",
                "--repo",
                "agavra/tuicr",
                "--state",
                "open",
                "--limit",
                "2",
                "--json",
                PR_LIST_JSON_FIELDS,
            ]
        );
    }

    #[test]
    fn list_pull_requests_can_filter_to_review_requested() {
        let runner = FakeGhRunner::default();
        let backend = GitHubGhBackend::with_runner(None, runner);
        backend
            .list_pull_requests(PullRequestListQuery::first_page_with_scope(
                repo(),
                1,
                PullRequestListScope::ReviewRequested,
            ))
            .unwrap();

        let calls = backend.runner.calls.lock().unwrap();
        assert_eq!(
            calls[0],
            vec![
                "pr",
                "list",
                "--repo",
                "agavra/tuicr",
                "--state",
                "open",
                "--limit",
                "2",
                "--json",
                PR_LIST_JSON_FIELDS,
                "--search",
                "review-requested:@me",
            ]
        );
    }

    #[test]
    fn list_pull_requests_can_filter_to_personally_requested() {
        let runner = FakeGhRunner::default();
        let backend = GitHubGhBackend::with_runner(None, runner);
        backend
            .list_pull_requests(PullRequestListQuery::first_page_with_scope(
                repo(),
                1,
                PullRequestListScope::PersonallyRequested,
            ))
            .unwrap();

        let calls = backend.runner.calls.lock().unwrap();
        assert_eq!(
            calls[0],
            vec![
                "pr",
                "list",
                "--repo",
                "agavra/tuicr",
                "--state",
                "open",
                "--limit",
                "2",
                "--json",
                PR_LIST_JSON_FIELDS,
                "--search",
                "user-review-requested:@me",
            ]
        );
    }

    #[test]
    fn list_pull_requests_pr_search_replaces_review_requested_query() {
        let runner = FakeGhRunner::default();
        let backend = GitHubGhBackend::with_runner(None, runner);
        let mut query = PullRequestListQuery::first_page_with_scope(
            repo(),
            1,
            PullRequestListScope::ReviewRequested,
        );
        query.search = Some("review-requested:@me draft:false status:success".to_string());
        backend.list_pull_requests(query).unwrap();

        let calls = backend.runner.calls.lock().unwrap();
        assert_eq!(
            calls[0],
            vec![
                "pr",
                "list",
                "--repo",
                "agavra/tuicr",
                "--state",
                "open",
                "--limit",
                "2",
                "--json",
                PR_LIST_JSON_FIELDS,
                "--search",
                "review-requested:@me draft:false status:success",
            ]
        );
    }

    #[test]
    fn list_pull_requests_pr_search_applies_to_later_pages() {
        let runner = FakeGhRunner::default();
        let backend = GitHubGhBackend::with_runner(None, runner);
        backend
            .list_pull_requests(PullRequestListQuery {
                repository: repo(),
                already_loaded: 1,
                page_size: 1,
                scope: PullRequestListScope::ReviewRequested,
                search: Some("review-requested:@me draft:false".to_string()),
            })
            .unwrap();

        let calls = backend.runner.calls.lock().unwrap();
        assert_eq!(
            calls[0],
            vec![
                "pr",
                "list",
                "--repo",
                "agavra/tuicr",
                "--state",
                "open",
                "--limit",
                "3",
                "--json",
                PR_LIST_JSON_FIELDS,
                "--search",
                "review-requested:@me draft:false",
            ]
        );
    }

    #[test]
    fn list_pull_requests_pr_search_does_not_apply_to_personally_requested() {
        let runner = FakeGhRunner::default();
        let backend = GitHubGhBackend::with_runner(None, runner);
        let mut query = PullRequestListQuery::first_page_with_scope(
            repo(),
            1,
            PullRequestListScope::PersonallyRequested,
        );
        query.search = Some("review-requested:@me draft:false".to_string());
        backend.list_pull_requests(query).unwrap();

        let calls = backend.runner.calls.lock().unwrap();
        assert_eq!(calls[0].last().unwrap(), "user-review-requested:@me");
    }

    #[test]
    fn list_pull_requests_pr_search_blank_uses_review_requested() {
        for search in [Some("   ".to_string()), Some(String::new())] {
            let runner = FakeGhRunner::default();
            let backend = GitHubGhBackend::with_runner(None, runner);
            let mut query = PullRequestListQuery::first_page_with_scope(
                repo(),
                1,
                PullRequestListScope::ReviewRequested,
            );
            query.search = search;
            backend.list_pull_requests(query).unwrap();

            let calls = backend.runner.calls.lock().unwrap();
            assert_eq!(
                calls[0],
                vec![
                    "pr",
                    "list",
                    "--repo",
                    "agavra/tuicr",
                    "--state",
                    "open",
                    "--limit",
                    "2",
                    "--json",
                    PR_LIST_JSON_FIELDS,
                    "--search",
                    "review-requested:@me",
                ]
            );
        }
    }

    #[test]
    fn list_pull_requests_pr_search_does_not_apply_to_open_scope() {
        let runner = FakeGhRunner::default();
        let backend = GitHubGhBackend::with_runner(None, runner);
        let mut query = PullRequestListQuery::first_page(repo(), 1);
        query.search = Some("review-requested:@me draft:false status:success".to_string());
        backend.list_pull_requests(query).unwrap();

        let calls = backend.runner.calls.lock().unwrap();
        assert_eq!(
            calls[0],
            vec![
                "pr",
                "list",
                "--repo",
                "agavra/tuicr",
                "--state",
                "open",
                "--limit",
                "2",
                "--json",
                PR_LIST_JSON_FIELDS,
            ]
        );
    }

    #[test]
    fn list_pull_requests_can_load_next_slice() {
        let runner = FakeGhRunner::default();
        let backend = GitHubGhBackend::with_runner(None, runner);
        let result = backend
            .list_pull_requests(PullRequestListQuery {
                repository: repo(),
                already_loaded: 1,
                page_size: 1,
                scope: PullRequestListScope::Open,
                search: None,
            })
            .unwrap();

        assert_eq!(result.pull_requests.len(), 1);
        assert!(!result.has_more);
        assert_eq!(result.total_loaded, 2);
        assert_eq!(result.pull_requests[0].number, 125);

        let calls = backend.runner.calls.lock().unwrap();
        assert_eq!(
            calls[0],
            vec![
                "pr",
                "list",
                "--repo",
                "agavra/tuicr",
                "--state",
                "open",
                "--limit",
                "3",
                "--json",
                PR_LIST_JSON_FIELDS,
            ]
        );
    }

    #[test]
    fn list_pull_requests_reads_last_commit_date_in_one_graphql_call() {
        let runner = FakeGhRunner::default();
        let backend = GitHubGhBackend::with_runner(None, runner);
        let result = backend
            .list_pull_requests(PullRequestListQuery::first_page(repo(), 2))
            .unwrap();

        let last_commit: Vec<_> = result
            .pull_requests
            .iter()
            .map(|pr| (pr.number, pr.last_commit_at))
            .collect();
        assert_eq!(
            last_commit,
            vec![
                (
                    148,
                    Some(Utc.with_ymd_and_hms(2026, 3, 1, 9, 0, 0).unwrap())
                ),
                (125, None),
            ]
        );

        let calls = backend.runner.calls.lock().unwrap();
        assert_eq!(calls.len(), 2, "pr list plus one graphql query");
        let query = calls[1]
            .iter()
            .find(|a| a.starts_with("query="))
            .expect("graphql query arg");
        assert!(query.contains("pr148: pullRequest(number: 148)"));
        assert!(query.contains("pr125: pullRequest(number: 125)"));
        assert!(calls[1].contains(&"owner=agavra".to_string()));
        assert!(calls[1].contains(&"name=tuicr".to_string()));
    }

    #[test]
    fn list_pull_requests_queries_last_commit_only_for_the_loaded_slice() {
        let runner = FakeGhRunner::default();
        let backend = GitHubGhBackend::with_runner(None, runner);
        backend
            .list_pull_requests(PullRequestListQuery {
                repository: repo(),
                already_loaded: 1,
                page_size: 1,
                scope: PullRequestListScope::ReviewRequested,
                search: None,
            })
            .unwrap();

        let calls = backend.runner.calls.lock().unwrap();
        let query = calls[1]
            .iter()
            .find(|a| a.starts_with("query="))
            .expect("graphql query arg");
        assert!(query.contains("pullRequest(number: 125)"));
        assert!(!query.contains("pullRequest(number: 148)"));
    }

    #[test]
    fn list_pull_requests_still_loads_when_last_commit_query_fails() {
        let runner = FakeGhRunner::default();
        *runner.last_commit_error.lock().unwrap() = true;
        let backend = GitHubGhBackend::with_runner(None, runner);
        let result = backend
            .list_pull_requests(PullRequestListQuery::first_page(repo(), 2))
            .unwrap();

        assert_eq!(result.pull_requests.len(), 2);
        assert!(
            result
                .pull_requests
                .iter()
                .all(|pr| pr.last_commit_at.is_none())
        );
    }

    #[test]
    fn list_pull_requests_routes_last_commit_query_to_enterprise_host() {
        let runner = FakeGhRunner::default();
        let backend = GitHubGhBackend::with_runner(None, runner);
        let repository = ForgeRepository::github("github.example.com", "agavra", "tuicr");
        backend
            .list_pull_requests(PullRequestListQuery::first_page(repository, 1))
            .unwrap();

        let calls = backend.runner.calls.lock().unwrap();
        assert!(
            calls[1]
                .windows(2)
                .any(|w| w[0] == "--hostname" && w[1] == "github.example.com")
        );
    }

    #[test]
    fn list_pull_requests_uses_host_qualified_repo_for_enterprise() {
        let runner = FakeGhRunner::default();
        let backend = GitHubGhBackend::with_runner(None, runner);
        let repository = ForgeRepository::github("github.example.com", "agavra", "tuicr");
        backend
            .list_pull_requests(PullRequestListQuery::first_page(repository, 1))
            .unwrap();

        let calls = backend.runner.calls.lock().unwrap();
        assert_eq!(calls[0][3], "github.example.com/agavra/tuicr");
    }

    #[test]
    fn get_pull_request_uses_default_repository_for_numeric_target() {
        let runner = FakeGhRunner::default();
        let backend = GitHubGhBackend::with_runner(Some(repo()), runner);
        let details = backend
            .get_pull_request(parse_pull_request_target("125").unwrap())
            .unwrap();

        assert_eq!(details.number, 125);
        assert_eq!(details.head_sha, "abcdef1234567890");
        assert!(!details.is_read_only());
    }

    #[test]
    fn can_skip_pull_request_check_rollup() {
        let runner = FakeGhRunner::default();
        let backend = GitHubGhBackend::with_runner(Some(repo()), runner).with_pr_checks(false);

        let info = backend
            .get_pull_request_info(parse_pull_request_target("125").unwrap())
            .unwrap();

        assert!(info.checks.is_empty());
        let calls = backend.runner.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(
            calls[0].last().map(String::as_str),
            Some(PR_INFO_JSON_FIELDS_WITHOUT_CHECKS)
        );
        assert!(
            !calls[0]
                .last()
                .expect("expected --json field list")
                .contains("statusCheckRollup")
        );
    }

    #[test]
    fn can_skip_pull_request_conversation_comments() {
        let runner = FakeGhRunner::default();
        let backend = GitHubGhBackend::with_runner(Some(repo()), runner)
            .with_pr_checks(true)
            .with_pr_comments(false);

        let info = backend
            .get_pull_request_info(parse_pull_request_target("125").unwrap())
            .unwrap();

        assert!(info.issue_comments.is_empty());
        let calls = backend.runner.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(
            calls[0].last().map(String::as_str),
            Some(PR_INFO_JSON_FIELDS_WITHOUT_COMMENTS)
        );
        assert!(
            !calls[0]
                .last()
                .expect("expected --json field list")
                .split(',')
                .any(|field| field == "comments")
        );
    }

    #[test]
    fn get_pull_request_requires_repository() {
        let runner = FakeGhRunner::default();
        let backend = GitHubGhBackend::with_runner(None, runner);
        let err = backend
            .get_pull_request(parse_pull_request_target("125").unwrap())
            .unwrap_err();
        assert!(err.to_string().contains("does not include a repository"));
    }

    #[test]
    fn get_pull_request_diff_pairs_metadata_with_patch_text() {
        let runner = FakeGhRunner::default();
        let backend = GitHubGhBackend::with_runner(Some(repo()), runner);
        let details = backend
            .get_pull_request(parse_pull_request_target("125").unwrap())
            .unwrap();
        let patches = backend.get_pull_request_diff(&details).unwrap();

        assert_eq!(patches.len(), 1);
        assert_eq!(
            patches[0].new_path.as_deref(),
            Some(Path::new("src/lib.rs"))
        );
        assert_eq!(patches[0].patch, PR_PATCH.trim_start());
    }

    #[test]
    fn should_not_pass_patch_flag_to_gh_pr_diff() {
        // Regression: `gh pr diff --patch` returns mbox-style per-commit
        // patches concatenated, which the diff parser turns into duplicate
        // DiffFile entries (one per commit-touching-the-same-file). We
        // want the cumulative diff. Lock the argv so this can't silently
        // regress.
        let runner = FakeGhRunner::default();
        let backend = GitHubGhBackend::with_runner(Some(repo()), runner);
        let details = backend
            .get_pull_request(parse_pull_request_target("125").unwrap())
            .unwrap();
        let _ = backend.get_pull_request_diff(&details).unwrap();

        let calls = backend.runner.calls.lock().unwrap();
        let diff_call = calls
            .iter()
            .find(|args| {
                args.first().map(String::as_str) == Some("pr")
                    && args.get(1).map(String::as_str) == Some("diff")
            })
            .expect("expected a `gh pr diff` call");
        assert!(
            !diff_call.iter().any(|a| a == "--patch"),
            "`gh pr diff` must NOT pass --patch (mbox output duplicates files); got {diff_call:?}"
        );
    }

    /// Deterministic barrier with a timeout so a regression to sequential
    /// execution fails with a panic instead of deadlocking the test runner.
    struct Rendezvous {
        expected: usize,
        arrived: std::sync::Mutex<usize>,
        cvar: std::sync::Condvar,
    }

    impl Rendezvous {
        fn new(expected: usize) -> Self {
            Self {
                expected,
                arrived: std::sync::Mutex::new(0),
                cvar: std::sync::Condvar::new(),
            }
        }

        fn wait(&self) {
            let mut count = self.arrived.lock().unwrap();
            *count += 1;
            if *count >= self.expected {
                self.cvar.notify_all();
                return;
            }
            let (guard, timeout) = self
                .cvar
                .wait_timeout_while(count, std::time::Duration::from_secs(5), |c| {
                    *c < self.expected
                })
                .unwrap();
            assert!(
                !timeout.timed_out(),
                "expected {} concurrent requests, only {} arrived",
                self.expected,
                *guard
            );
        }
    }

    /// Wraps `FakeGhRunner`, optionally synchronizing the file-list and
    /// `gh pr diff` requests at a rendezvous or failing either call, to
    /// exercise the concurrent fetch in `get_pull_request_diff`.
    #[derive(Default)]
    struct SlowGhRunner {
        inner: FakeGhRunner,
        rendezvous: Option<Rendezvous>,
        fail_files: bool,
        fail_diff: bool,
        in_flight: std::sync::atomic::AtomicUsize,
        peak_in_flight: std::sync::atomic::AtomicUsize,
    }

    impl GhCommandRunner for SlowGhRunner {
        fn run(&self, args: &[String]) -> GhCommandResult<String> {
            use std::sync::atomic::Ordering::SeqCst;
            let is_files = args
                .iter()
                .any(|a| a.contains("/pulls/") && a.contains("/files"));
            let is_diff = args.first().map(String::as_str) == Some("pr")
                && args.get(1).map(String::as_str) == Some("diff");
            let now = self.in_flight.fetch_add(1, SeqCst) + 1;
            self.peak_in_flight.fetch_max(now, SeqCst);
            if (is_files || is_diff)
                && let Some(rendezvous) = &self.rendezvous
            {
                rendezvous.wait();
            }
            self.in_flight.fetch_sub(1, SeqCst);
            if (self.fail_files && is_files) || (self.fail_diff && is_diff) {
                return Err(GhCommandError::Failed {
                    status: Some(1),
                    stderr: if is_files {
                        "files failed"
                    } else {
                        "diff failed"
                    }
                    .to_string(),
                });
            }
            self.inner.run(args)
        }
    }

    #[test]
    fn should_fetch_pr_file_list_and_patch_concurrently() {
        // given — both diff requests must meet at the rendezvous to proceed.
        let runner = SlowGhRunner {
            rendezvous: Some(Rendezvous::new(2)),
            ..Default::default()
        };
        let backend = GitHubGhBackend::with_runner(Some(repo()), runner);
        let details = backend
            .get_pull_request(parse_pull_request_target("125").unwrap())
            .unwrap();
        // when
        let patches = backend.get_pull_request_diff(&details).unwrap();
        // then — both requests overlapped deterministically.
        assert_eq!(patches.len(), 1);
        assert_eq!(
            backend
                .runner
                .peak_in_flight
                .load(std::sync::atomic::Ordering::SeqCst),
            2
        );
    }

    #[test]
    fn should_report_pr_diff_errors_in_the_sequential_order() {
        let gh_error = |stderr: &str| {
            map_gh_error(
                GhCommandError::Failed {
                    status: Some(1),
                    stderr: stderr.to_string(),
                },
                DEFAULT_GITHUB_HOST,
            )
            .to_string()
        };
        // The file list used to be fetched first, so its error wins.
        for (fail_files, fail_diff, expected) in [
            (true, false, gh_error("files failed")),
            (false, true, gh_error("diff failed")),
            (true, true, gh_error("files failed")),
        ] {
            // given
            let runner = SlowGhRunner {
                fail_files,
                fail_diff,
                ..Default::default()
            };
            let backend = GitHubGhBackend::with_runner(Some(repo()), runner);
            let details = backend
                .get_pull_request(parse_pull_request_target("125").unwrap())
                .unwrap();
            // when
            let error = backend.get_pull_request_diff(&details).unwrap_err();
            // then
            assert_eq!(
                error.to_string(),
                expected,
                "fail_files={fail_files} fail_diff={fail_diff}"
            );
        }
    }

    #[test]
    fn should_list_review_threads_via_graphql_api_call() {
        // given
        let runner = FakeGhRunner::default();
        let backend = GitHubGhBackend::with_runner(Some(repo()), runner);
        let details = backend
            .get_pull_request(parse_pull_request_target("125").unwrap())
            .unwrap();
        // when
        let threads = backend.list_review_threads(&details).unwrap();
        // then
        assert_eq!(threads.len(), 1);
        assert_eq!(threads[0].id, "PRRT_1");
        assert_eq!(threads[0].path, "src/lib.rs");
        // and — the API call was placed against `gh api graphql` with the
        // owner/name/number parameters.
        let calls = backend.runner.calls.lock().unwrap();
        let graphql_call = calls
            .iter()
            .find(|args| args.first().map(String::as_str) == Some("api"))
            .expect("expected a gh api call");
        assert_eq!(graphql_call[1], "graphql");
        assert!(graphql_call.iter().any(|a| a == "owner=agavra"));
        assert!(graphql_call.iter().any(|a| a == "name=tuicr"));
        assert!(graphql_call.iter().any(|a| a == "number=125"));
    }

    #[test]
    fn should_list_review_summaries_via_graphql_api_call() {
        // given
        let runner = FakeGhRunner::default();
        let backend = GitHubGhBackend::with_runner(Some(repo()), runner);
        let details = backend
            .get_pull_request(parse_pull_request_target("125").unwrap())
            .unwrap();
        // when
        let summaries = backend.list_review_summaries(&details).unwrap();
        // then — the COMMENTED review with body is surfaced.
        assert_eq!(summaries.len(), 1);
        assert_eq!(summaries[0].id, "PRR_1");
        assert_eq!(summaries[0].author.as_deref(), Some("alice"));
        assert_eq!(summaries[0].body, "Overall LGTM");
        // and — the call routes the `reviews(` query, not `reviewThreads(`.
        let calls = backend.runner.calls.lock().unwrap();
        let summaries_call = calls
            .iter()
            .find(|args| {
                args.first().map(String::as_str) == Some("api")
                    && args.iter().any(|a| a.contains("reviews(first:"))
            })
            .expect("expected a reviews graphql call");
        assert!(summaries_call.iter().any(|a| a == "owner=agavra"));
        assert!(summaries_call.iter().any(|a| a == "number=125"));
    }

    #[test]
    fn should_list_pull_request_review_metadata_via_graphql_api_call() {
        // given
        let runner = FakeGhRunner::default();
        let backend = GitHubGhBackend::with_runner(Some(repo()), runner);
        let details = backend
            .get_pull_request(parse_pull_request_target("125").unwrap())
            .unwrap();
        // when
        let metadata = backend.list_pull_request_review_metadata(&details).unwrap();
        // then
        assert_eq!(metadata.viewer_login.as_deref(), Some("ronen-hoffer"));
        assert_eq!(metadata.reviews.len(), 2);
        assert_eq!(metadata.reviews[1].author.as_deref(), Some("ronen-hoffer"));
        assert_eq!(
            metadata.reviews[1].commit_oid.as_deref(),
            Some("bbbbbbb2222222222222222222222222222bbbb")
        );
        // and — the query requests viewer login and review commit oids.
        let calls = backend.runner.calls.lock().unwrap();
        let metadata_call = calls
            .iter()
            .find(|args| {
                args.first().map(String::as_str) == Some("api")
                    && args.iter().any(|a| a.contains("viewer { login }"))
                    && args.iter().any(|a| a.contains("commit { oid }"))
            })
            .expect("expected review metadata graphql call");
        assert!(metadata_call.iter().any(|a| a == "owner=agavra"));
        assert!(metadata_call.iter().any(|a| a == "number=125"));
    }

    #[test]
    fn should_list_pull_request_commits_via_api_pagination_endpoint() {
        // given
        let runner = FakeGhRunner::default();
        let backend = GitHubGhBackend::with_runner(Some(repo()), runner);
        let details = backend
            .get_pull_request(parse_pull_request_target("125").unwrap())
            .unwrap();
        // when
        let commits = backend.list_pull_request_commits(&details).unwrap();
        // then — both commits parse with summary, short sha, and author.
        assert_eq!(commits.len(), 2);
        assert_eq!(commits[0].oid, "aaaaaaa1111111111111111111111111111aaaa");
        assert_eq!(commits[0].short_oid, "aaaaaaa");
        assert_eq!(commits[0].summary, "First commit");
        assert_eq!(commits[0].author, "Alice");
        assert!(commits[0].timestamp.is_some());
        assert_eq!(commits[1].summary, "Second commit");
        // and — the call targeted the pulls/<n>/commits endpoint.
        let calls = backend.runner.calls.lock().unwrap();
        let commits_call = calls
            .iter()
            .find(|args| {
                args.iter()
                    .any(|a| a.contains("/pulls/125/commits") && a.contains("per_page=100"))
            })
            .expect("expected a pulls commits api call");
        assert_eq!(commits_call[0], "api");
    }

    #[test]
    fn should_request_compare_endpoint_for_range_diff_when_no_local_checkout() {
        // given
        let runner = FakeGhRunner::default();
        let backend = GitHubGhBackend::with_runner(Some(repo()), runner);
        let details = backend
            .get_pull_request(parse_pull_request_target("125").unwrap())
            .unwrap();
        // when
        let diff = backend
            .get_pull_request_commit_range_diff(&details, "baseaaa", "headbbb")
            .unwrap();
        // then
        assert_eq!(diff.len(), 1);
        assert!(diff[0].patch.contains("diff --git a/src/lib.rs"));
        // and — the call hit the compare endpoint with the Accept diff header.
        let calls = backend.runner.calls.lock().unwrap();
        let compare_call = calls
            .iter()
            .find(|args| {
                args.iter()
                    .any(|a| a.contains("/compare/baseaaa...headbbb"))
                    && args
                        .iter()
                        .any(|a| a == "Accept: application/vnd.github.diff")
            })
            .expect("expected a compare api call");
        assert!(compare_call.contains(&"Accept: application/vnd.github.diff".to_string()));
    }

    #[test]
    fn should_resolve_diff_base_sha_to_compare_merge_base_not_base_ref_oid() {
        // given — the mock reports baseRefOid 1234567890abcdef while compare
        // reports a different merge base, i.e. the base branch has moved.
        let runner = FakeGhRunner::default();
        let backend = GitHubGhBackend::with_runner(Some(repo()), runner);
        let details = backend
            .get_pull_request(parse_pull_request_target("125").unwrap())
            .unwrap();
        assert_eq!(details.base_sha, "1234567890abcdef");
        // when
        let resolved = backend.resolve_diff_base_sha(&details);
        // then — the three-dot merge base wins over the branch tip.
        assert_eq!(resolved.as_deref(), Some("mergebase111"));
        // and — it hit compare between the reported base and head, without
        // the diff Accept header that would return patch text instead.
        let calls = backend.runner.calls.lock().unwrap();
        let compare_call = calls
            .iter()
            .find(|args| {
                args.iter()
                    .any(|a| a.contains("/compare/1234567890abcdef...abcdef1234567890"))
            })
            .expect("expected a compare api call");
        assert!(!compare_call.contains(&"Accept: application/vnd.github.diff".to_string()));
        assert!(compare_call.iter().any(|a| a.contains("per_page=1")));
    }

    #[test]
    fn should_leave_diff_base_sha_unrefined_when_compare_call_fails() {
        // given — a runner that fails every call.
        struct FailingGhRunner;
        impl GhCommandRunner for FailingGhRunner {
            fn run(&self, _args: &[String]) -> GhCommandResult<String> {
                Err(GhCommandError::Failed {
                    status: Some(1),
                    stderr: "network down".to_string(),
                })
            }
        }
        let details = GitHubGhBackend::with_runner(Some(repo()), FakeGhRunner::default())
            .get_pull_request(parse_pull_request_target("125").unwrap())
            .unwrap();
        let backend = GitHubGhBackend::with_runner(Some(repo()), FailingGhRunner);
        // when
        let resolved = backend.resolve_diff_base_sha(&details);
        // then — best-effort: callers keep the unrefined base_sha.
        assert_eq!(resolved, None);
    }

    /// Run `git` in `root`, returning trimmed stdout. Panics on failure so
    /// setup problems surface as test errors rather than silent `None`s.
    fn git(root: &Path, args: &[&str]) -> String {
        let out = run_command_output("git", Some(root), args.iter().map(|a| OsStr::new(*a)))
            .unwrap_or_else(|e| panic!("git {args:?} failed: {e:?}"));
        out.trim().to_string()
    }

    fn commit(root: &Path, name: &str) -> String {
        fs::write(root.join(name), name).unwrap();
        git(root, &["add", "."]);
        git(root, &["commit", "-m", name, "--no-gpg-sign"]);
        git(root, &["rev-parse", "HEAD"])
    }

    #[test]
    fn should_read_pr_diff_from_local_checkout_without_calling_github() {
        // given — a checkout that holds the PR's base and head.
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git(root, &["init", "--quiet"]);
        git(root, &["config", "user.email", "test@example.com"]);
        git(root, &["config", "user.name", "Test"]);
        let base = commit(root, "a");
        let head = commit(root, "b");

        let mut backend = GitHubGhBackend::with_runner(Some(repo()), FakeGhRunner::default());
        backend.set_local_checkout(Some(root.to_path_buf()));
        let mut details = backend
            .get_pull_request(parse_pull_request_target("125").unwrap())
            .unwrap();
        details.base_sha = base;
        details.head_sha = head;
        let calls_before = backend.runner.calls.lock().unwrap().len();

        // when
        let patches = backend.get_pull_request_diff(&details).unwrap();

        // then — the local diff, with no `gh pr diff` or file-list call,
        // so GitHub's diff size limits do not apply.
        assert_eq!(patches.len(), 1);
        assert_eq!(patches[0].new_path.as_deref(), Some(Path::new("b")));
        assert_eq!(backend.runner.calls.lock().unwrap().len(), calls_before);
    }

    #[test]
    fn should_fall_back_to_gh_when_local_checkout_lacks_the_pr_head() {
        // given — a checkout that holds the base but not the head.
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git(root, &["init", "--quiet"]);
        git(root, &["config", "user.email", "test@example.com"]);
        git(root, &["config", "user.name", "Test"]);
        let base = commit(root, "a");

        let mut backend = GitHubGhBackend::with_runner(Some(repo()), FakeGhRunner::default());
        backend.set_local_checkout(Some(root.to_path_buf()));
        let mut details = backend
            .get_pull_request(parse_pull_request_target("125").unwrap())
            .unwrap();
        details.base_sha = base;
        details.head_sha = "0".repeat(40);

        // when
        let patches = backend.get_pull_request_diff(&details).unwrap();

        // then — the diff comes from `gh pr diff`.
        assert_eq!(
            patches[0].new_path.as_deref(),
            Some(Path::new("src/lib.rs"))
        );
        let calls = backend.runner.calls.lock().unwrap();
        assert!(
            calls
                .iter()
                .any(|args| args.starts_with(&["pr".into(), "diff".into()]))
        );
    }

    #[test]
    fn should_resolve_diff_base_sha_locally_when_base_branch_moved_past_the_branch_point() {
        // given — a repo where the base tip has advanced past the commit the
        // PR branch forked from. This is exactly the drift that makes
        // baseRefOid the wrong revision to read the diff's old side at.
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git(root, &["init", "--quiet"]);
        git(root, &["config", "user.email", "test@example.com"]);
        git(root, &["config", "user.name", "Test"]);
        git(root, &["config", "commit.gpgsign", "false"]);

        let fork_point = commit(root, "a");
        let pr_head = commit(root, "b");
        // Detach back to the fork point and advance the base independently.
        git(root, &["checkout", "--quiet", &fork_point]);
        let base_tip = commit(root, "c");
        assert_ne!(base_tip, fork_point);

        // when — the backend has a local checkout containing both commits.
        let mut backend = GitHubGhBackend::with_runner(Some(repo()), FakeGhRunner::default());
        backend.set_local_checkout(Some(root.to_path_buf()));
        let mut details = backend
            .get_pull_request(parse_pull_request_target("125").unwrap())
            .unwrap();
        details.base_sha = base_tip.clone();
        details.head_sha = pr_head;
        let resolved = backend.resolve_diff_base_sha(&details);

        // then — the fork point, not the base tip the forge reported.
        assert_eq!(resolved.as_deref(), Some(fork_point.as_str()));
        // and — no compare API call was needed.
        assert!(
            !backend
                .runner
                .calls
                .lock()
                .unwrap()
                .iter()
                .any(|args| args.iter().any(|a| a.contains("/compare/"))),
            "local merge-base must not fall through to the compare API"
        );
    }

    #[test]
    fn should_fall_back_to_compare_api_when_local_checkout_lacks_the_commits() {
        // given — a valid repo that doesn't contain the PR's commits.
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git(root, &["init", "--quiet"]);
        git(root, &["config", "user.email", "test@example.com"]);
        git(root, &["config", "user.name", "Test"]);
        git(root, &["config", "commit.gpgsign", "false"]);
        commit(root, "a");

        let mut backend = GitHubGhBackend::with_runner(Some(repo()), FakeGhRunner::default());
        backend.set_local_checkout(Some(root.to_path_buf()));
        let details = backend
            .get_pull_request(parse_pull_request_target("125").unwrap())
            .unwrap();
        // when — base/head SHAs are absent from the checkout.
        let resolved = backend.resolve_diff_base_sha(&details);
        // then — the forge answers instead of a wrong-or-missing local one.
        assert_eq!(resolved.as_deref(), Some("mergebase111"));
    }

    #[test]
    fn maps_missing_gh_to_install_message() {
        let err = map_gh_error(GhCommandError::MissingGh, "github.com");
        assert!(err.to_string().contains("GitHub integration requires `gh`"));
    }

    #[test]
    fn maps_auth_failure_to_login_message() {
        let err = map_gh_error(
            GhCommandError::Failed {
                status: Some(4),
                stderr: "run `gh auth login` to authenticate".to_string(),
            },
            "github.example.com",
        );
        assert!(err.to_string().contains("GitHub authentication failed"));
        assert!(err.to_string().contains("github.example.com"));
    }

    // create_review tests

    use crate::forge::submit::{GhSide, InlineComment, SubmitEvent};
    use crate::forge::traits::CreateReviewRequest;
    use std::path::PathBuf;

    fn inline(line: u32, body: &str) -> InlineComment {
        InlineComment {
            path: PathBuf::from("src/lib.rs"),
            line,
            side: GhSide::Right,
            counterpart_line: None,
            start_line: None,
            start_side: None,
            range_anchors: None,
            old_path: None,
            body: body.to_string(),
            comment_id: format!("cid-{line}"),
        }
    }

    #[test]
    fn should_post_create_review_to_reviews_endpoint_with_stdin_payload() {
        // given
        let runner = FakeGhRunner::default();
        let backend = GitHubGhBackend::with_runner(Some(repo()), runner);
        let details = backend
            .get_pull_request(parse_pull_request_target("125").unwrap())
            .unwrap();
        let comments = vec![inline(42, "[ISSUE] boom")];
        let request = CreateReviewRequest {
            event: SubmitEvent::Comment,
            commit_id: "abcdef1234567890",
            base_commit_id: None,
            body: "review body",
            comments: &comments,
        };
        // when
        let response = backend.create_review(&details, request).unwrap();
        // then
        assert_eq!(response.id, 123456);
        assert_eq!(response.state, "COMMENTED");
        assert!(response.html_url.contains("pullrequestreview-123456"));

        // and — the call hit the expected endpoint with stdin
        let stdin_calls = backend.runner.stdin_calls.lock().unwrap();
        assert_eq!(stdin_calls.len(), 1);
        let (args, stdin) = &stdin_calls[0];
        assert_eq!(args[0], "api");
        assert_eq!(args[1], "repos/agavra/tuicr/pulls/125/reviews");
        assert!(args.iter().any(|a| a == "--method"));
        assert!(args.iter().any(|a| a == "POST"));
        assert!(args.iter().any(|a| a == "--input"));
        assert!(args.iter().any(|a| a == "-"));
        // and — the stdin carries the JSON payload with the expected fields
        let payload: serde_json::Value = serde_json::from_str(stdin).unwrap();
        assert_eq!(payload["commit_id"], "abcdef1234567890");
        assert_eq!(payload["body"], "review body");
        assert_eq!(payload["event"], "COMMENT");
        assert_eq!(payload["comments"][0]["line"], 42);
        assert_eq!(payload["comments"][0]["side"], "RIGHT");
        // and — comment_id stays out of the payload (it's internal state)
        assert!(
            payload["comments"][0].get("comment_id").is_none(),
            "comment_id should not leak into the JSON payload"
        );
    }

    #[test]
    fn should_omit_event_field_for_draft_submission() {
        // given
        let runner = FakeGhRunner::default();
        let backend = GitHubGhBackend::with_runner(Some(repo()), runner);
        let details = backend
            .get_pull_request(parse_pull_request_target("125").unwrap())
            .unwrap();
        // when — draft submission
        let _ = backend
            .create_review(
                &details,
                CreateReviewRequest {
                    event: SubmitEvent::Draft,
                    commit_id: "sha",
                    base_commit_id: None,
                    body: "",
                    comments: &[],
                },
            )
            .unwrap();
        // then — the payload omits `event`
        let stdin_calls = backend.runner.stdin_calls.lock().unwrap();
        let (_, stdin) = &stdin_calls[0];
        let payload: serde_json::Value = serde_json::from_str(stdin).unwrap();
        assert!(payload.get("event").is_none());
    }

    #[test]
    fn every_api_call_routes_to_the_enterprise_host() {
        // given — every backend operation that shells out to `gh api`
        let enterprise = ForgeRepository::github("github.example.com", "agavra", "tuicr");
        let backend =
            GitHubGhBackend::with_runner(Some(enterprise.clone()), FakeGhRunner::default());
        let mut details = backend
            .get_pull_request(parse_pull_request_target("125").unwrap())
            .unwrap();
        details.repository = enterprise.clone();
        let file_request = ForgeFileLinesRequest {
            repository: enterprise.clone(),
            base_sha: "0".repeat(40),
            head_sha: "1".repeat(40),
            path: PathBuf::from("a.rs"),
            status: crate::model::FileStatus::Modified,
            side: crate::forge::traits::ForgeFileSide::Head,
            start_line: 0,
            end_line: 0,
        };
        // when — results are irrelevant; only the recorded arguments matter
        let _ = backend.pull_request_file_metadata(&details);
        let _ = backend.list_pull_request_commits(&details);
        let _ = backend.get_pull_request_commit_range_diff(&details, "baseaaa", "headbbb");
        let _ = backend.resolve_diff_base_sha(&details);
        let _ = backend.list_review_threads(&details);
        let _ = backend.list_review_summaries(&details);
        let _ = backend.list_pull_request_review_metadata(&details);
        let _ = backend.fetch_file_via_api(&file_request);
        let _ = backend.fetch_blob_texts(&enterprise, &["sha:a.rs"]);
        let _ = backend.list_pull_requests(PullRequestListQuery::first_page(enterprise.clone(), 1));
        let _ = backend.create_review(
            &details,
            CreateReviewRequest {
                event: SubmitEvent::Comment,
                commit_id: "sha",
                base_commit_id: None,
                body: "",
                comments: &[],
            },
        );
        // then
        let calls = backend.runner.calls.lock().unwrap();
        let api_calls: Vec<_> = calls
            .iter()
            .filter(|args| args.first().map(String::as_str) == Some("api"))
            .collect();
        assert!(api_calls.len() >= 11, "{} api calls", api_calls.len());
        for args in api_calls {
            assert!(
                args.windows(2)
                    .any(|w| w[0] == "--hostname" && w[1] == "github.example.com"),
                "missing --hostname: {args:?}"
            );
        }
    }

    #[test]
    fn next_cursor_requires_a_next_page_and_an_end_cursor() {
        let page = |has_next_page, end_cursor: Option<&str>| {
            Some(GhPageInfo {
                has_next_page,
                end_cursor: end_cursor.map(str::to_string),
            })
        };
        assert_eq!(next_cursor(page(true, Some("c1"))), Some("c1".to_string()));
        assert_eq!(next_cursor(page(false, Some("c1"))), None);
        assert_eq!(next_cursor(page(true, None)), None);
        assert_eq!(next_cursor(None), None);
    }

    /// Serves a first GraphQL page that advertises a next page, then the
    /// plain fixtures (no next page).
    #[derive(Default)]
    struct PagingRunner {
        inner: FakeGhRunner,
        served: std::sync::atomic::AtomicBool,
    }

    impl GhCommandRunner for PagingRunner {
        fn run(&self, args: &[String]) -> GhCommandResult<String> {
            let out = self.inner.run(args)?;
            let graphql = args.get(1).map(String::as_str) == Some("graphql");
            if graphql && !self.served.swap(true, std::sync::atomic::Ordering::SeqCst) {
                return Ok(out.replace(
                    r#""hasNextPage": false, "endCursor": null"#,
                    r#""hasNextPage": true, "endCursor": "c1""#,
                ));
            }
            Ok(out)
        }
    }

    #[test]
    fn review_listings_follow_the_cursor_once_then_stop() {
        type Listing = fn(&GitHubGhBackend<PagingRunner>, &PullRequestDetails);
        let listings: [(&str, Listing); 3] = [
            ("threads", |b, pr| {
                b.list_review_threads(pr).unwrap();
            }),
            ("summaries", |b, pr| {
                b.list_review_summaries(pr).unwrap();
            }),
            ("metadata", |b, pr| {
                b.list_pull_request_review_metadata(pr).unwrap();
            }),
        ];
        for (name, list) in listings {
            // given
            let backend = GitHubGhBackend::with_runner(Some(repo()), PagingRunner::default());
            let details = backend
                .get_pull_request(parse_pull_request_target("125").unwrap())
                .unwrap();
            // when
            list(&backend, &details);
            // then — exactly two pages; the second carries the cursor
            let calls = backend.runner.inner.calls.lock().unwrap();
            let graphql: Vec<_> = calls
                .iter()
                .filter(|a| a.get(1).map(String::as_str) == Some("graphql"))
                .collect();
            assert_eq!(graphql.len(), 2, "{name}");
            assert!(
                !graphql[0].iter().any(|a| a.starts_with("after=")),
                "{name}"
            );
            assert!(graphql[1].iter().any(|a| a == "after=c1"), "{name}");
        }
    }

    #[test]
    fn graphql_string_variables_are_never_coerced() {
        // given — a repository whose name looks like a number, and a numeric cursor
        let repository = ForgeRepository::github("github.com", "101", "2024");
        let backend =
            GitHubGhBackend::with_runner(Some(repository.clone()), FakeGhRunner::default());
        let mut details = backend
            .get_pull_request(parse_pull_request_target("125").unwrap())
            .unwrap();
        details.repository = repository;
        // when
        let args = backend.build_review_threads_args(&details, Some("123"));
        // then — string variables use `-f`; only `number` uses `-F`
        for (key, flag) in [
            ("owner=101", "-f"),
            ("name=2024", "-f"),
            ("after=123", "-f"),
            ("number=125", "-F"),
        ] {
            let i = args.iter().position(|a| a == key).unwrap();
            assert_eq!(args[i - 1], flag, "{key}");
        }
    }

    #[test]
    fn should_send_hostname_argument_for_enterprise_host() {
        // given — enterprise host
        let runner = FakeGhRunner::default();
        let enterprise = ForgeRepository::github("github.example.com", "agavra", "tuicr");
        let backend = GitHubGhBackend::with_runner(Some(enterprise.clone()), runner);
        let mut details = backend
            .get_pull_request(parse_pull_request_target("125").unwrap())
            .unwrap();
        details.repository = enterprise;
        // when
        let _ = backend
            .create_review(
                &details,
                CreateReviewRequest {
                    event: SubmitEvent::Comment,
                    commit_id: "sha",
                    base_commit_id: None,
                    body: "",
                    comments: &[],
                },
            )
            .unwrap();
        // then
        let stdin_calls = backend.runner.stdin_calls.lock().unwrap();
        let (args, _) = &stdin_calls[0];
        assert!(args.iter().any(|a| a == "--hostname"));
        assert!(args.iter().any(|a| a == "github.example.com"));
    }

    #[test]
    fn should_map_permission_failure_to_pull_request_write_message() {
        // given — a runner that fails with a 403-style stderr
        let runner = FakeGhRunner::default();
        *runner.stdin_error.lock().unwrap() = Some(GhCommandError::Failed {
            status: Some(1),
            stderr: "HTTP 403: Resource not accessible by integration".to_string(),
        });
        let backend = GitHubGhBackend::with_runner(Some(repo()), runner);
        let details = backend
            .get_pull_request(parse_pull_request_target("125").unwrap())
            .unwrap();
        // when
        let err = backend
            .create_review(
                &details,
                CreateReviewRequest {
                    event: SubmitEvent::Comment,
                    commit_id: "sha",
                    base_commit_id: None,
                    body: "",
                    comments: &[],
                },
            )
            .unwrap_err();
        // then
        let msg = err.to_string();
        assert!(
            msg.contains("pull request write permission"),
            "got: {msg:?}"
        );
    }

    #[test]
    fn should_map_auth_failure_during_create_review() {
        // given — a runner that fails with auth-failure stderr
        let runner = FakeGhRunner::default();
        *runner.stdin_error.lock().unwrap() = Some(GhCommandError::Failed {
            status: Some(4),
            stderr: "Run `gh auth login` to authenticate".to_string(),
        });
        let backend = GitHubGhBackend::with_runner(Some(repo()), runner);
        let details = backend
            .get_pull_request(parse_pull_request_target("125").unwrap())
            .unwrap();
        // when
        let err = backend
            .create_review(
                &details,
                CreateReviewRequest {
                    event: SubmitEvent::Comment,
                    commit_id: "sha",
                    base_commit_id: None,
                    body: "",
                    comments: &[],
                },
            )
            .unwrap_err();
        // then
        assert!(err.to_string().contains("GitHub authentication failed"));
    }

    #[test]
    fn should_map_missing_gh_during_create_review() {
        // given — gh is not installed
        let runner = FakeGhRunner::default();
        *runner.stdin_error.lock().unwrap() = Some(GhCommandError::MissingGh);
        let backend = GitHubGhBackend::with_runner(Some(repo()), runner);
        let details = backend
            .get_pull_request(parse_pull_request_target("125").unwrap())
            .unwrap();
        // when
        let err = backend
            .create_review(
                &details,
                CreateReviewRequest {
                    event: SubmitEvent::Comment,
                    commit_id: "sha",
                    base_commit_id: None,
                    body: "",
                    comments: &[],
                },
            )
            .unwrap_err();
        // then
        assert!(err.to_string().contains("GitHub integration requires `gh`"));
    }

    #[test]
    fn should_error_when_create_review_response_is_missing_id() {
        // given — malformed response from gh
        let runner = FakeGhRunner::default();
        *runner.stdin_response.lock().unwrap() =
            Some(r#"{"html_url": "x", "state": "COMMENTED"}"#.to_string());
        let backend = GitHubGhBackend::with_runner(Some(repo()), runner);
        let details = backend
            .get_pull_request(parse_pull_request_target("125").unwrap())
            .unwrap();
        // when
        let err = backend
            .create_review(
                &details,
                CreateReviewRequest {
                    event: SubmitEvent::Comment,
                    commit_id: "sha",
                    base_commit_id: None,
                    body: "",
                    comments: &[],
                },
            )
            .unwrap_err();
        // then
        assert!(err.to_string().contains("Create-review response missing"));
    }

    #[test]
    fn should_recognize_must_have_pull_request_write_as_permission_failure() {
        // given
        let runner = FakeGhRunner::default();
        *runner.stdin_error.lock().unwrap() = Some(GhCommandError::Failed {
            status: Some(1),
            stderr: "must have pull request write permission".to_string(),
        });
        let backend = GitHubGhBackend::with_runner(Some(repo()), runner);
        let details = backend
            .get_pull_request(parse_pull_request_target("125").unwrap())
            .unwrap();
        // when
        let err = backend
            .create_review(
                &details,
                CreateReviewRequest {
                    event: SubmitEvent::Comment,
                    commit_id: "sha",
                    base_commit_id: None,
                    body: "",
                    comments: &[],
                },
            )
            .unwrap_err();
        // then
        assert!(err.to_string().contains("pull request write permission"));
    }

    #[test]
    fn should_map_pending_review_conflict_to_finish_or_discard_message() {
        // 422 from GitHub when a pending review already exists for this user
        // on this PR. We surface a clear actionable message.
        let runner = FakeGhRunner::default();
        *runner.stdin_error.lock().unwrap() = Some(GhCommandError::Failed {
            status: Some(22),
            stderr: "gh: Unprocessable Entity (HTTP 422)\n\
                {\"message\":\"Unprocessable Entity\",\"errors\":\
                [\"User can only have one pending review per pull request\"]}"
                .to_string(),
        });
        let backend = GitHubGhBackend::with_runner(Some(repo()), runner);
        let details = backend
            .get_pull_request(parse_pull_request_target("125").unwrap())
            .unwrap();
        let err = backend
            .create_review(
                &details,
                CreateReviewRequest {
                    event: SubmitEvent::Comment,
                    commit_id: "sha",
                    base_commit_id: None,
                    body: "",
                    comments: &[],
                },
            )
            .unwrap_err();
        let msg = err.to_string();
        assert!(
            msg.contains("pending review on this PR"),
            "expected pending-review hint, got: {msg:?}"
        );
        assert!(msg.contains("Finish or discard"), "got: {msg:?}");
    }

    #[test]
    fn should_map_unknown_commit_to_force_push_hint() {
        // 422 from GitHub when commit_id isn't part of the PR (e.g., the PR
        // was force-pushed since the session loaded).
        let runner = FakeGhRunner::default();
        *runner.stdin_error.lock().unwrap() = Some(GhCommandError::Failed {
            status: Some(22),
            stderr: "gh: Unprocessable Entity (HTTP 422)\n\
                {\"message\":\"Unprocessable Entity\",\"errors\":\
                [\"The commitOID is not part of the pull request\"]}"
                .to_string(),
        });
        let backend = GitHubGhBackend::with_runner(Some(repo()), runner);
        let details = backend
            .get_pull_request(parse_pull_request_target("125").unwrap())
            .unwrap();
        let err = backend
            .create_review(
                &details,
                CreateReviewRequest {
                    event: SubmitEvent::Comment,
                    commit_id: "sha",
                    base_commit_id: None,
                    body: "",
                    comments: &[],
                },
            )
            .unwrap_err();
        let msg = err.to_string();
        assert!(
            msg.contains("not part of this PR"),
            "expected unknown-commit hint, got: {msg:?}"
        );
        assert!(msg.contains(":e"), "got: {msg:?}");
    }

    // set_draft_state tests

    #[derive(Default)]
    struct DraftStateRunner {
        calls: Mutex<Vec<Vec<String>>>,
        error: Option<GhCommandError>,
    }

    impl GhCommandRunner for DraftStateRunner {
        fn run(&self, args: &[String]) -> GhCommandResult<String> {
            self.calls.lock().unwrap().push(args.to_vec());
            match &self.error {
                Some(err) => Err(err.clone()),
                None => Ok(String::new()),
            }
        }
    }

    fn draft_details(repository: ForgeRepository) -> PullRequestDetails {
        let mut details = GitHubGhBackend::with_runner(Some(repo()), FakeGhRunner::default())
            .get_pull_request(parse_pull_request_target("125").unwrap())
            .unwrap();
        details.repository = repository;
        details
    }

    fn strings(args: &[&str]) -> Vec<String> {
        args.iter().map(|a| a.to_string()).collect()
    }

    #[test]
    fn should_run_gh_pr_ready_when_marking_ready() {
        // given
        let backend = GitHubGhBackend::with_runner(Some(repo()), DraftStateRunner::default());
        // when
        backend
            .set_draft_state(&draft_details(repo()), false)
            .unwrap();
        // then
        let calls = backend.runner.calls.lock().unwrap();
        assert_eq!(
            *calls,
            vec![strings(&["pr", "ready", "125", "--repo", "agavra/tuicr"])]
        );
    }

    #[test]
    fn should_pass_undo_when_converting_to_draft() {
        // given
        let backend = GitHubGhBackend::with_runner(Some(repo()), DraftStateRunner::default());
        // when
        backend
            .set_draft_state(&draft_details(repo()), true)
            .unwrap();
        // then
        let calls = backend.runner.calls.lock().unwrap();
        assert_eq!(
            *calls,
            vec![strings(&[
                "pr",
                "ready",
                "125",
                "--repo",
                "agavra/tuicr",
                "--undo"
            ])]
        );
    }

    #[test]
    fn should_prefix_enterprise_host_in_repo_arg_for_draft_state() {
        // given
        let ghe = ForgeRepository::github("github.example.com", "agavra", "tuicr");
        let backend = GitHubGhBackend::with_runner(Some(ghe.clone()), DraftStateRunner::default());
        // when
        backend.set_draft_state(&draft_details(ghe), false).unwrap();
        // then
        let calls = backend.runner.calls.lock().unwrap();
        assert_eq!(calls[0][4], "github.example.com/agavra/tuicr");
    }

    #[test]
    fn should_explain_missing_write_access_when_draft_state_is_forbidden() {
        // given
        let runner = DraftStateRunner {
            error: Some(GhCommandError::Failed {
                status: Some(1),
                stderr: "GraphQL: Resource not accessible by integration (markPullRequestReadyForReview)".to_string(),
            }),
            ..Default::default()
        };
        let backend = GitHubGhBackend::with_runner(Some(repo()), runner);
        // when
        let err = backend
            .set_draft_state(&draft_details(repo()), false)
            .unwrap_err();
        // then
        assert!(
            err.to_string().contains("you lack write access to this PR"),
            "got: {err}"
        );
    }

    #[test]
    fn should_report_generic_gh_failure_when_draft_state_fails() {
        // given
        let runner = DraftStateRunner {
            error: Some(GhCommandError::Failed {
                status: Some(1),
                stderr: "network down".to_string(),
            }),
            ..Default::default()
        };
        let backend = GitHubGhBackend::with_runner(Some(repo()), runner);
        // when
        let err = backend
            .set_draft_state(&draft_details(repo()), true)
            .unwrap_err();
        // then
        assert!(err.to_string().contains("network down"), "got: {err}");
    }

    // create_review_with_replies tests

    const PENDING_REVIEW_RESPONSE_JSON: &str = r##"{
        "id": 77,
        "node_id": "PRR_77",
        "html_url": "https://github.com/agavra/tuicr/pull/125#pullrequestreview-77",
        "state": "PENDING"
    }"##;

    fn reply() -> crate::forge::submit::ThreadReply {
        crate::forge::submit::ThreadReply {
            thread_id: "PRRT_1".to_string(),
            body: "fixed, thanks".to_string(),
            comment_id: "cid-reply".to_string(),
        }
    }

    fn submit_with_reply(
        runner: FakeGhRunner,
        event: SubmitEvent,
    ) -> (
        GitHubGhBackend<FakeGhRunner>,
        Result<crate::forge::traits::GhCreateReviewResponse>,
    ) {
        *runner.stdin_response.lock().unwrap() = Some(PENDING_REVIEW_RESPONSE_JSON.to_string());
        let backend = GitHubGhBackend::with_runner(Some(repo()), runner);
        let details = backend
            .get_pull_request(parse_pull_request_target("125").unwrap())
            .unwrap();
        let comments = vec![inline(42, "inline")];
        let result = backend.create_review_with_replies(
            &details,
            CreateReviewRequest {
                event,
                commit_id: "sha",
                base_commit_id: None,
                body: "summary",
                comments: &comments,
            },
            &[reply()],
        );
        (backend, result)
    }

    fn reply_mutation_fields(calls: &[Vec<String>]) -> Vec<HashMap<String, String>> {
        calls
            .iter()
            .filter(|args| {
                args.iter()
                    .any(|a| a.contains("addPullRequestReviewThreadReply"))
            })
            .map(|args| {
                args.iter()
                    .filter_map(|a| a.split_once('='))
                    .map(|(k, v)| (k.to_string(), v.to_string()))
                    .collect()
            })
            .collect()
    }

    #[test]
    fn should_reply_inside_a_pending_review_then_submit_it() {
        let (backend, result) = submit_with_reply(FakeGhRunner::default(), SubmitEvent::Comment);
        assert_eq!(result.unwrap().id, 77);

        let stdin_calls = backend.runner.stdin_calls.lock().unwrap();
        assert_eq!(stdin_calls.len(), 2, "{stdin_calls:?}");
        let (create_args, create) = &stdin_calls[0];
        assert_eq!(create_args[1], "repos/agavra/tuicr/pulls/125/reviews");
        let create: serde_json::Value = serde_json::from_str(create).unwrap();
        assert!(create.get("event").is_none(), "opened pending: {create}");
        assert_eq!(create["comments"][0]["body"], "inline");
        let (submit_args, submit) = &stdin_calls[1];
        assert_eq!(
            submit_args[1],
            "repos/agavra/tuicr/pulls/125/reviews/77/events"
        );
        let submit: serde_json::Value = serde_json::from_str(submit).unwrap();
        assert_eq!(submit["event"], "COMMENT");
        assert_eq!(submit["body"], "summary");

        let replies = reply_mutation_fields(&backend.runner.calls.lock().unwrap());
        assert_eq!(replies.len(), 1);
        assert_eq!(replies[0]["threadId"], "PRRT_1");
        assert_eq!(replies[0]["reviewId"], "PRR_77");
        assert_eq!(replies[0]["body"], "fixed, thanks");
    }

    #[test]
    fn should_leave_a_draft_review_with_replies_pending() {
        let (backend, result) = submit_with_reply(FakeGhRunner::default(), SubmitEvent::Draft);
        assert_eq!(result.unwrap().state, "PENDING");
        assert_eq!(backend.runner.stdin_calls.lock().unwrap().len(), 1);
        assert_eq!(
            reply_mutation_fields(&backend.runner.calls.lock().unwrap()).len(),
            1
        );
    }

    #[test]
    fn should_discard_the_pending_review_when_a_reply_fails() {
        let runner = FakeGhRunner::default();
        *runner.reply_error.lock().unwrap() = true;
        let (backend, result) = submit_with_reply(runner, SubmitEvent::Comment);
        let err = result.unwrap_err().to_string();
        assert!(err.contains("thread is locked"), "{err}");

        // nothing was submitted, and the pending review was deleted
        assert_eq!(backend.runner.stdin_calls.lock().unwrap().len(), 1);
        let calls = backend.runner.calls.lock().unwrap();
        assert!(
            calls.iter().any(|args| args
                .iter()
                .any(|a| a == "repos/agavra/tuicr/pulls/125/reviews/77")
                && args.iter().any(|a| a == "DELETE")),
            "{calls:?}"
        );
    }

    #[test]
    fn should_post_one_review_when_there_are_no_replies() {
        let backend = GitHubGhBackend::with_runner(Some(repo()), FakeGhRunner::default());
        assert!(backend.supports_thread_replies());
        let details = backend
            .get_pull_request(parse_pull_request_target("125").unwrap())
            .unwrap();
        backend
            .create_review_with_replies(
                &details,
                CreateReviewRequest {
                    event: SubmitEvent::Comment,
                    commit_id: "sha",
                    base_commit_id: None,
                    body: "",
                    comments: &[],
                },
                &[],
            )
            .unwrap();
        let stdin_calls = backend.runner.stdin_calls.lock().unwrap();
        assert_eq!(stdin_calls.len(), 1);
        let payload: serde_json::Value = serde_json::from_str(&stdin_calls[0].1).unwrap();
        assert_eq!(payload["event"], "COMMENT");
    }
}

#[cfg(test)]
mod line_count_tests {
    use std::collections::HashMap;
    use std::fs;
    use std::sync::Mutex;

    use super::*;
    use crate::forge::traits::ForgeFileSide;

    const HEAD: &str = "1111111111111111111111111111111111111111";

    /// Answers the blob-text GraphQL query from `texts` (keyed by
    /// `<sha>:<path>`) and records every call.
    #[derive(Default)]
    struct BlobRunner {
        texts: HashMap<String, String>,
        /// Body of every REST `contents` call.
        rest_text: String,
        calls: Mutex<Vec<Vec<String>>>,
    }

    impl GhCommandRunner for BlobRunner {
        fn run(&self, args: &[String]) -> GhCommandResult<String> {
            self.calls.lock().unwrap().push(args.to_vec());
            if args.iter().any(|arg| arg.contains("/contents/")) {
                return Ok(self.rest_text.clone());
            }
            let mut blobs = serde_json::Map::new();
            for arg in args {
                let Some((name, spec)) = arg.split_once('=') else {
                    continue;
                };
                let Some(i) = name.strip_prefix('e') else {
                    continue;
                };
                let blob = match self.texts.get(spec) {
                    Some(text) => serde_json::json!({ "text": text, "isTruncated": false }),
                    None => serde_json::Value::Null,
                };
                blobs.insert(format!("f{i}"), blob);
            }
            Ok(serde_json::json!({ "data": { "repository": blobs } }).to_string())
        }
    }

    fn request(path: &str) -> ForgeFileLinesRequest {
        ForgeFileLinesRequest {
            repository: ForgeRepository::github("github.com", "agavra", "tuicr"),
            base_sha: "0000000000000000000000000000000000000000".to_string(),
            head_sha: HEAD.to_string(),
            path: PathBuf::from(path),
            status: crate::model::FileStatus::Modified,
            side: ForgeFileSide::Head,
            start_line: 0,
            end_line: 0,
        }
    }

    #[test]
    fn should_count_lines_of_unfetched_files_with_one_graphql_query() {
        // given — no local checkout, as when the PR head isn't fetched yet
        let runner = BlobRunner {
            texts: HashMap::from([
                (format!("{HEAD}:a.rs"), "1\n2\n".to_string()),
                (format!("{HEAD}:b.rs"), "1\n2\n3\n".to_string()),
                (format!("{HEAD}:c.rs"), "1\n".to_string()),
            ]),
            ..Default::default()
        };
        let backend = GitHubGhBackend::with_runner(None, runner);
        // when
        let counts =
            backend.file_line_counts(vec![request("a.rs"), request("b.rs"), request("c.rs")]);
        // then — one round trip instead of one per file
        assert_eq!(counts, vec![Some(2), Some(3), Some(1)]);
        assert_eq!(backend.runner.calls.lock().unwrap().len(), 1);
    }

    #[test]
    fn should_ask_github_only_for_files_missing_from_the_checkout() {
        // given — the checkout has a.rs at HEAD but not b.rs
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let git = |args: &[&str]| {
            run_command_output("git", Some(root), args.iter().map(OsStr::new)).unwrap()
        };
        git(&["init", "--quiet"]);
        git(&["config", "user.email", "test@example.com"]);
        git(&["config", "user.name", "test"]);
        git(&["config", "commit.gpgsign", "false"]);
        fs::write(root.join("a.rs"), "1\n2\n3\n4\n").unwrap();
        git(&["add", "a.rs"]);
        git(&["commit", "--quiet", "-m", "add a"]);
        let head = git(&["rev-parse", "HEAD"]).trim().to_string();
        let runner = BlobRunner {
            texts: HashMap::from([(format!("{head}:b.rs"), "1\n".to_string())]),
            ..Default::default()
        };
        let mut backend = GitHubGhBackend::with_runner(None, runner);
        backend.set_local_checkout(Some(root.to_path_buf()));
        let requests = ["a.rs", "b.rs"].map(|path| ForgeFileLinesRequest {
            head_sha: head.clone(),
            ..request(path)
        });
        // when
        let counts = backend.file_line_counts(requests.to_vec());
        // then
        assert_eq!(counts, vec![Some(4), Some(1)]);
        let calls = backend.runner.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert!(calls[0].contains(&format!("e0={head}:b.rs")));
        assert!(!calls[0].iter().any(|arg| arg.ends_with(":a.rs")));
    }

    #[test]
    fn should_fall_back_to_rest_for_a_blob_graphql_does_not_return() {
        // given — GraphQL returns a.rs but not b.rs (binary or truncated)
        let runner = BlobRunner {
            texts: HashMap::from([(format!("{HEAD}:a.rs"), "1\n2\n".to_string())]),
            rest_text: "1\n2\n3\n".to_string(),
            ..Default::default()
        };
        let backend = GitHubGhBackend::with_runner(None, runner);
        // when
        let counts = backend.file_line_counts(vec![request("a.rs"), request("b.rs")]);
        // then — one GraphQL query, then one REST call for b.rs only
        assert_eq!(counts, vec![Some(2), Some(3)]);
        let calls = backend.runner.calls.lock().unwrap();
        assert_eq!(calls.len(), 2);
        assert!(calls[1].iter().any(|arg| arg.contains("/contents/b.rs")));
    }

    #[test]
    fn should_percent_encode_the_path_and_ref_of_a_contents_request() {
        // given — `#` would end the URL path and drop `?ref=`; `?` and `%` corrupt it
        let runner = BlobRunner {
            rest_text: "body".to_string(),
            ..Default::default()
        };
        let backend = GitHubGhBackend::with_runner(None, runner);
        // when
        let text = backend
            .fetch_file_content(request("src/C#/a?b%2F.cs"))
            .unwrap();
        // then
        assert_eq!(text, "body");
        let calls = backend.runner.calls.lock().unwrap();
        assert!(
            calls[0].iter().any(|arg| arg
                == &format!("repos/agavra/tuicr/contents/src/C%23/a%3Fb%252F.cs?ref={HEAD}")),
            "{:?}",
            calls[0]
        );
    }

    #[cfg(unix)]
    #[test]
    fn should_keep_a_unix_backslash_in_a_contents_request() {
        // given
        let backend = GitHubGhBackend::with_runner(None, BlobRunner::default());
        // when
        backend.fetch_file_content(request("src/a\\b.rs")).unwrap();
        // then — `\` is a filename byte, not a separator
        let calls = backend.runner.calls.lock().unwrap();
        assert!(
            calls[0]
                .iter()
                .any(|arg| arg.contains("/contents/src/a%5Cb.rs?")),
            "{:?}",
            calls[0]
        );
    }

    #[test]
    fn should_keep_a_unix_backslash_in_batch_blob_specs() {
        // given
        let backend = GitHubGhBackend::with_runner(None, BlobRunner::default());
        // when
        backend.file_line_counts(vec![request("src/a\\b.rs")]);
        // then
        let calls = backend.runner.calls.lock().unwrap();
        assert!(
            calls[0]
                .iter()
                .any(|arg| arg == &format!("e0={HEAD}:src/a\\b.rs")),
            "{:?}",
            calls[0]
        );
    }
}
