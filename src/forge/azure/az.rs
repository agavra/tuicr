//! Azure DevOps backend: `ForgeBackend` over the Azure DevOps REST API.
//!
//! Transport is pluggable ([`AzHttp`]):
//! - [`PatHttp`] calls the REST API directly over HTTPS with a Personal Access
//!   Token (HTTP Basic auth). Used automatically when a PAT env var is set.
//! - [`AzCliHttp`] uses `az login` credentials. It uses `az rest` for ordinary
//!   requests and sends paginated requests directly to read response headers.
//!
//! PAT is preferred because many enterprise tenants don't provision the Azure
//! DevOps AAD app, so `az rest` can't mint a token there.
//!
//! Diffs come from a local clone (`git diff base...head`) because Azure DevOps
//! has no single unified-diff REST endpoint — the same approach GitLab uses for
//! its commit-range path. PR metadata and review submission go through the
//! REST API; commit messages and file content prefer the clone when available.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde_json::json;

use crate::error::{Result, TuicrError};
use crate::forge::forge_path;
use crate::forge::local_git::{read_blob, read_commit_message, run_git_probe};
use crate::forge::remote_comments::RemoteReviewThread;
use crate::forge::remote_url::{
    parse_scp_like_remote, strip_port, strip_scheme, trim_detail, trim_url_suffix,
};
use crate::forge::submit::{GhSide, SubmitEvent};
use crate::forge::traits::{
    CreateReviewRequest, ForgeBackend, ForgeFileLinesRequest, ForgeRepository,
    GhCreateReviewResponse, PagedPullRequests, PullRequestCommit, PullRequestDetails,
    PullRequestListQuery, PullRequestListScope, PullRequestTarget, SubmitReceipts,
};
use crate::forge::{local_merge_base, local_range_diff};
use crate::model::FilePatch;
use crate::process::{CommandOutputError, CommandOutputErrorKind, run_command_output};
use crate::vcs::git::raw::run_git_diff;

use super::models::{
    AzConnectionData, AzGitCommitRef, AzList, AzPullRequest, AzThread, AzThreadResponse,
};

/// REST api-version pinned across all calls.
const API_VERSION: &str = "7.1";
/// Well-known Azure DevOps AAD application (resource) id. `az rest --resource`
/// uses it to acquire a token for the Azure DevOps audience.
const AZ_RESOURCE: &str = "499b84ac-1321-427f-aa17-267ca6975798";
/// How much of an error body to keep, in characters. Long enough for a real
/// Azure DevOps message, short enough not to flood the status line.
/// Canonical Azure DevOps cloud host. `*.visualstudio.com` URLs are normalized
/// to this so all API URLs share one shape.
const DEFAULT_AZURE_HOST: &str = "dev.azure.com";
/// Ceiling on continuation-token pages for `list_pull_request_commits`
/// (100 pages x 100 commits = 10,000 commits), matching GitLab/Bitbucket.
const MAX_COMMIT_PAGES: usize = 100;
/// Env vars checked (in order) for a Personal Access Token.
const PAT_ENV_VARS: &[&str] = &["AZURE_DEVOPS_EXT_PAT", "AZURE_DEVOPS_PAT"];
/// Env var naming a self-hosted Azure DevOps Server / TFS instance.
const SERVER_URL_ENV_VAR: &str = "AZURE_DEVOPS_SERVER_URL";

// ---------- Transport ----------

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AzHttpError {
    /// The transport itself is unavailable (e.g. `az` not installed).
    Missing(String),
    /// 401 — missing, expired or rejected credentials.
    Auth(String),
    /// 403 — signed in, but not allowed to do this.
    Forbidden(String),
    /// Any other non-2xx status or transport error.
    Failed { status: Option<u16>, body: String },
}

pub type AzHttpResult<T> = std::result::Result<T, AzHttpError>;

/// Raw 2xx response body plus any `x-ms-continuationtoken` pagination header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AzHttpResponse {
    pub body: String,
    pub continuation_token: Option<String>,
}

/// HTTP transport for the Azure DevOps REST API. `url` already carries the
/// `api-version` query parameter. Returns the raw 2xx response body.
pub trait AzHttp: Send + Sync {
    fn request(&self, method: &str, url: &str, body: Option<&str>) -> AzHttpResult<String>;

    /// Like [`request`], also returning the `x-ms-continuationtoken` response
    /// header when the transport exposes HTTP headers.
    fn request_with_continuation(
        &self,
        method: &str,
        url: &str,
        body: Option<&str>,
    ) -> AzHttpResult<AzHttpResponse> {
        self.request(method, url, body).map(|body| AzHttpResponse {
            body,
            continuation_token: None,
        })
    }
}

/// Direct REST transport using a Personal Access Token (HTTP Basic auth:
/// empty username, PAT as password — the Azure DevOps convention).
pub struct PatHttp {
    auth_header: String,
    agent: ureq::Agent,
}

impl PatHttp {
    pub fn new(pat: &str) -> Self {
        let token = BASE64.encode(format!(":{pat}"));
        Self::with_auth_header(format!("Basic {token}"))
    }

    fn with_auth_header(auth_header: String) -> Self {
        let config = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(30)))
            .http_status_as_error(false)
            .tls_config(crate::forge::platform_tls_config())
            .build();
        Self {
            auth_header,
            agent: config.into(),
        }
    }
}

impl AzHttp for PatHttp {
    fn request(&self, method: &str, url: &str, body: Option<&str>) -> AzHttpResult<String> {
        self.request_with_continuation(method, url, body)
            .map(|response| response.body)
    }

    fn request_with_continuation(
        &self,
        method: &str,
        url: &str,
        body: Option<&str>,
    ) -> AzHttpResult<AzHttpResponse> {
        let result = match method.to_ascii_uppercase().as_str() {
            "GET" => self
                .agent
                .get(url)
                .header("Authorization", self.auth_header.as_str())
                .call(),
            "POST" => self
                .agent
                .post(url)
                .header("Authorization", self.auth_header.as_str())
                .header("Content-Type", "application/json")
                .send(body.unwrap_or("")),
            "PUT" => self
                .agent
                .put(url)
                .header("Authorization", self.auth_header.as_str())
                .header("Content-Type", "application/json")
                .send(body.unwrap_or("")),
            "PATCH" => self
                .agent
                .patch(url)
                .header("Authorization", self.auth_header.as_str())
                .header("Content-Type", "application/json")
                .send(body.unwrap_or("")),
            other => {
                return Err(AzHttpError::Failed {
                    status: None,
                    body: format!("unsupported HTTP method {other}"),
                });
            }
        };

        let response = result.map_err(|err| AzHttpError::Failed {
            status: None,
            body: err.to_string(),
        })?;
        let status = response.status().as_u16();
        let continuation_token = response
            .headers()
            .get("x-ms-continuationtoken")
            .and_then(|value| value.to_str().ok())
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(ToOwned::to_owned);
        let text = response
            .into_body()
            .read_to_string()
            .map_err(|err| AzHttpError::Failed {
                status: Some(status),
                body: err.to_string(),
            })?;

        if (200..300).contains(&status) {
            Ok(AzHttpResponse {
                body: text,
                continuation_token,
            })
        } else if status == 401 {
            Err(AzHttpError::Auth(text))
        } else if status == 403 {
            Err(AzHttpError::Forbidden(text))
        } else {
            Err(AzHttpError::Failed {
                status: Some(status),
                body: text,
            })
        }
    }
}

/// Azure CLI transport (AAD auth from `az login`).
#[derive(Debug, Clone, Copy, Default)]
pub struct AzCliHttp;

impl AzHttp for AzCliHttp {
    fn request(&self, method: &str, url: &str, body: Option<&str>) -> AzHttpResult<String> {
        let mut args = vec![
            "rest".to_string(),
            "--resource".to_string(),
            AZ_RESOURCE.to_string(),
            "--method".to_string(),
            method.to_ascii_lowercase(),
            "--output".to_string(),
            "json".to_string(),
            "--url".to_string(),
            url.to_string(),
        ];
        if let Some(body) = body {
            args.push("--headers".to_string());
            args.push("Content-Type=application/json".to_string());
            args.push("--body".to_string());
            args.push(body.to_string());
        }
        run_az_program(&args).map_err(AzHttpError::from)
    }

    fn request_with_continuation(
        &self,
        method: &str,
        url: &str,
        body: Option<&str>,
    ) -> AzHttpResult<AzHttpResponse> {
        // `az rest` prints the body without the response headers. Get the
        // same Azure DevOps token and use the header-aware transport.
        let args = [
            "account",
            "get-access-token",
            "--resource",
            AZ_RESOURCE,
            "--query",
            "accessToken",
            "--output",
            "tsv",
        ]
        .map(str::to_owned);
        let output = run_az_program(&args).map_err(AzHttpError::from)?;
        let token = output.trim();
        if token.is_empty() {
            return Err(AzHttpError::Auth(
                "Azure CLI returned an empty access token".to_string(),
            ));
        }
        PatHttp::with_auth_header(format!("Bearer {token}"))
            .request_with_continuation(method, url, body)
    }
}

/// Spawn `az` with `args`. On Windows the launcher is `az.cmd`, which
/// `Command::new("az")` won't resolve, so retry with `az.cmd` on NotFound.
fn run_az_program(args: &[String]) -> std::result::Result<String, CommandOutputError> {
    let osargs = || args.iter().map(|a| OsStr::new(a.as_str()));
    match run_command_output(crate::forge::forge_cli("az"), None, osargs()) {
        Err(err) if err.kind == CommandOutputErrorKind::NotFound && cfg!(windows) => {
            run_command_output(crate::forge::forge_cli("az.cmd"), None, osargs())
        }
        other => other,
    }
}

impl From<CommandOutputError> for AzHttpError {
    fn from(error: CommandOutputError) -> Self {
        match error.kind {
            CommandOutputErrorKind::NotFound => Self::Missing(
                "Azure DevOps integration needs either a PAT (set AZURE_DEVOPS_EXT_PAT) or the \
                 Azure CLI (`az`)."
                    .to_string(),
            ),
            CommandOutputErrorKind::SpawnFailed | CommandOutputErrorKind::Unsuccessful => {
                if looks_like_az_forbidden(&error.stderr) {
                    Self::Forbidden(error.stderr)
                } else if looks_like_az_auth_failure(&error.stderr) {
                    Self::Auth(error.stderr)
                } else {
                    Self::Failed {
                        status: error.status.map(|c| c as u16),
                        body: error.stderr,
                    }
                }
            }
        }
    }
}

fn looks_like_az_forbidden(stderr: &str) -> bool {
    let lower = stderr.to_ascii_lowercase();
    lower.contains("forbidden") || lower.contains("403")
}

fn looks_like_az_auth_failure(stderr: &str) -> bool {
    let lower = stderr.to_ascii_lowercase();
    lower.contains("aadsts")
        || lower.contains("az login")
        || lower.contains("not logged in")
        || lower.contains("please run 'az login'")
        || lower.contains("401")
}

/// Read a PAT from the environment, if configured.
fn pat_from_env() -> Option<String> {
    for name in PAT_ENV_VARS {
        if let Ok(value) = std::env::var(name) {
            let trimmed = value.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

/// Pick the transport: a PAT from the environment when present, else `az rest`.
fn default_transport() -> Box<dyn AzHttp> {
    match pat_from_env() {
        Some(pat) => Box::new(PatHttp::new(&pat)),
        None => Box::new(AzCliHttp),
    }
}

// ---------- Local git helpers (mirror gh/glab) ----------

/// `git diff <a><sep><b>` in `repo_root`, returning `None` when either SHA is
/// absent locally or the command fails.
fn local_diff(repo_root: &Path, a: &str, b: &str, sep: &str) -> Option<Vec<FilePatch>> {
    for sha in [a, b] {
        if run_git_probe(
            repo_root,
            ["cat-file", "-e", sha].iter().map(|s| OsStr::new(*s)),
        )
        .is_err()
        {
            return None;
        }
    }
    let range = format!("{a}{sep}{b}");
    run_git_diff(repo_root, &[range.as_str()]).ok()
}

// ---------- Coordinate helpers ----------

/// Split an Azure `ForgeRepository`'s packed `owner` into `(organization,
/// project)`. Errors when `owner` isn't `org/project`. The project is the last
/// segment, so a self-hosted collection path like `tfs/DefaultCollection` stays
/// whole in the organization half.
pub fn azure_coords(repo: &ForgeRepository) -> Result<(String, String)> {
    match repo.owner.rsplit_once('/') {
        Some((org, project)) if !org.is_empty() && !project.is_empty() => {
            Ok((org.to_string(), project.to_string()))
        }
        _ => Err(TuicrError::Forge(format!(
            "Azure DevOps repository `{}` is missing an organization/project (expected owner `org/project`)",
            repo.slug()
        ))),
    }
}

fn git_api_base(repo: &ForgeRepository) -> String {
    // owner is `org/project`, so this yields
    // https://dev.azure.com/org/project/_apis/git/repositories/<repo>
    format!(
        "https://{}/{}/_apis/git/repositories/{}",
        repo.host, repo.owner, repo.name
    )
}

fn with_api_version(url: &str) -> String {
    if url.contains('?') {
        format!("{url}&api-version={API_VERSION}")
    } else {
        format!("{url}?api-version={API_VERSION}")
    }
}

/// Percent-encode a query-value while keeping `/` literal (Azure item paths use
/// real slashes). Encodes the characters that would otherwise break the URL.
fn encode_query_value(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            ' ' => out.push_str("%20"),
            '#' => out.push_str("%23"),
            '?' => out.push_str("%3F"),
            '&' => out.push_str("%26"),
            '+' => out.push_str("%2B"),
            '%' => out.push_str("%25"),
            other => out.push(other),
        }
    }
    out
}

// ---------- Backend ----------

pub struct AzureDevOpsBackend {
    default_repository: Option<ForgeRepository>,
    http: Box<dyn AzHttp>,
    local_checkout: Option<PathBuf>,
}

impl AzureDevOpsBackend {
    /// Build a backend, auto-selecting the transport (PAT env var, else `az`).
    pub fn new(default_repository: Option<ForgeRepository>) -> Self {
        Self {
            default_repository,
            http: default_transport(),
            local_checkout: None,
        }
    }

    /// Build a backend with an explicit transport (used in tests).
    pub fn with_transport(
        default_repository: Option<ForgeRepository>,
        http: Box<dyn AzHttp>,
    ) -> Self {
        Self {
            default_repository,
            http,
            local_checkout: None,
        }
    }

    pub fn with_local_checkout(mut self, checkout: Option<PathBuf>) -> Self {
        self.local_checkout = checkout;
        self
    }

    pub fn set_local_checkout(&mut self, checkout: Option<PathBuf>) {
        self.local_checkout = checkout;
    }

    fn resolve_repository(&self, target: &PullRequestTarget) -> Result<ForgeRepository> {
        target
            .repository
            .clone()
            .or_else(|| self.default_repository.clone())
            .ok_or_else(|| {
                TuicrError::Forge(format!(
                    "Azure DevOps pull request target `{}` does not include a repository",
                    target.original
                ))
            })
    }

    fn get(&self, repo: &ForgeRepository, url: String) -> Result<String> {
        self.http
            .request("GET", &with_api_version(&url), None)
            .map_err(|err| map_http_error(err, &repo.host))
    }

    fn get_with_continuation(&self, repo: &ForgeRepository, url: String) -> Result<AzHttpResponse> {
        self.http
            .request_with_continuation("GET", &with_api_version(&url), None)
            .map_err(|err| map_http_error(err, &repo.host))
    }

    fn get_json<T: serde::de::DeserializeOwned>(
        &self,
        repo: &ForgeRepository,
        url: String,
    ) -> Result<T> {
        let output = self.get(repo, url)?;
        Ok(serde_json::from_str(&output)?)
    }

    fn send(
        &self,
        repo: &ForgeRepository,
        method: &str,
        url: String,
        body: &str,
    ) -> Result<String> {
        self.http
            .request(method, &with_api_version(&url), Some(body))
            .map_err(|err| map_http_error(err, &repo.host))
    }

    /// GET a JSON endpoint that must NOT carry `?api-version`. `connectionData`
    /// is such an endpoint — it rejects `api-version=7.1` with "the requested
    /// version is under preview", so we call it version-less.
    fn get_json_unversioned<T: serde::de::DeserializeOwned>(
        &self,
        repo: &ForgeRepository,
        url: String,
    ) -> Result<T> {
        let output = self
            .http
            .request("GET", &url, None)
            .map_err(|err| map_http_error(err, &repo.host))?;
        Ok(serde_json::from_str(&output)?)
    }

    /// Build each comment's `pullRequestThreadContext` (`changeTrackingId` plus
    /// the iteration pair) for the iteration whose source commit is the
    /// reviewed `commit_id`. Azure requires it for iteration-tracked PRs; a
    /// commit that is not an iteration head, or a file the iteration does not
    /// change, cannot be anchored and is rejected before any POST.
    ///
    /// Equal iterations make Azure diff against the common base, which is the
    /// old side of the cumulative diff. A strict commit subset displays the
    /// parent of its oldest commit instead (`base_commit_id`): its Left
    /// comments anchor only when that parent is the common base or another
    /// iteration head (the pair then starts at that iteration), otherwise they
    /// are rejected. Right-side lines do not depend on the old side.
    ///
    /// A PR without iterations (`supportsIterations=false`) has nothing to
    /// anchor to, so its comments carry no context (`None`).
    fn resolve_thread_contexts(
        &self,
        pr: &PullRequestDetails,
        commit_id: &str,
        base_commit_id: Option<&str>,
        comments: &[crate::forge::submit::InlineComment],
    ) -> Result<Vec<Option<serde_json::Value>>> {
        let base = git_api_base(&pr.repository);
        let iterations: serde_json::Value = self.get_json(
            &pr.repository,
            format!("{base}/pullRequests/{}/iterations", pr.number),
        )?;
        let list = iterations["value"].as_array().cloned().unwrap_or_default();
        if list.is_empty() {
            return Ok(vec![None; comments.len()]);
        }
        let source = |it: &serde_json::Value| {
            it["sourceRefCommit"]["commitId"]
                .as_str()
                .map(str::to_owned)
        };
        let (iteration, head) = list
            .iter()
            .filter(|it| source(it).as_deref() == Some(commit_id))
            .filter_map(|it| Some((it["id"].as_u64()?, it)))
            .max_by_key(|(id, _)| *id)
            .ok_or_else(|| {
                TuicrError::Forge(format!(
                    "Azure DevOps has no pull request iteration for commit {}; inline comments \
                     can only be posted against an iteration head. Select all commits (or \
                     reload the PR) and retry.",
                    short(commit_id)
                ))
            })?;
        let common = head["commonRefCommit"]["commitId"].as_str();

        // Per `$compareTo` value (0 = common base): path -> changeTrackingId.
        let mut trackings: std::collections::HashMap<u64, std::collections::HashMap<String, u64>> =
            Default::default();
        comments
            .iter()
            .map(|comment| {
                let on_left =
                    comment.side == GhSide::Left || comment.start_side == Some(GhSide::Left);
                let first = match base_commit_id {
                    Some(old) if on_left && Some(old) != common => list
                        .iter()
                        .filter(|it| source(it).as_deref() == Some(old))
                        .filter_map(|it| it["id"].as_u64())
                        .filter(|id| *id < iteration)
                        .max()
                        .ok_or_else(|| {
                            TuicrError::Forge(format!(
                                "Azure DevOps cannot anchor a comment on the old side of this \
                                 commit selection: its base {} is neither the common base nor \
                                 an iteration head. Select all commits, or comment on the \
                                 new side.",
                                short(old)
                            ))
                        })?,
                    _ => iteration,
                };
                let compare_to = if first == iteration { 0 } else { first };
                if let std::collections::hash_map::Entry::Vacant(slot) = trackings.entry(compare_to)
                {
                    slot.insert(self.change_tracking_ids(pr, iteration, compare_to)?);
                }
                let mut path = forge_path(&comment.path);
                if !path.starts_with('/') {
                    path = format!("/{path}");
                }
                let id = trackings[&compare_to].get(&path).ok_or_else(|| {
                    TuicrError::Forge(format!(
                        "Azure DevOps iteration {iteration} does not list `{path}` as changed, \
                         so its comment cannot be anchored."
                    ))
                })?;
                Ok(Some(json!({
                    "changeTrackingId": id,
                    "iterationContext": {
                        "firstComparingIteration": first,
                        "secondComparingIteration": iteration,
                    },
                })))
            })
            .collect()
    }

    /// `path -> changeTrackingId` for `iteration` compared to `compare_to`
    /// (0 = the common base), following `nextSkip` paging.
    fn change_tracking_ids(
        &self,
        pr: &PullRequestDetails,
        iteration: u64,
        compare_to: u64,
    ) -> Result<std::collections::HashMap<String, u64>> {
        let base = git_api_base(&pr.repository);
        let mut tracking: std::collections::HashMap<String, u64> = Default::default();
        let mut skip = 0u64;
        loop {
            let url = format!(
                "{base}/pullRequests/{}/iterations/{iteration}/changes?$compareTo={compare_to}&$skip={skip}",
                pr.number
            );
            let page: serde_json::Value = self.get_json(&pr.repository, url)?;
            for entry in page["changeEntries"].as_array().into_iter().flatten() {
                if let (Some(path), Some(id)) = (
                    entry["item"]["path"].as_str(),
                    entry["changeTrackingId"].as_u64(),
                ) {
                    tracking.insert(path.to_string(), id);
                }
            }
            match page["nextSkip"].as_u64() {
                Some(next) if next > skip => skip = next,
                _ => break,
            }
        }
        Ok(tracking)
    }

    /// Resolve the authenticated user's identity id (needed to cast a vote and
    /// to filter the PR list to review-requested).
    fn current_user_id(&self, repo: &ForgeRepository) -> Result<Option<String>> {
        let (org, _project) = azure_coords(repo)?;
        let url = format!("https://{}/{}/_apis/connectionData", repo.host, org);
        let data: AzConnectionData = self.get_json_unversioned(repo, url)?;
        Ok(data
            .authenticated_user
            .map(|u| u.id)
            .filter(|id| !id.is_empty()))
    }

    fn fetch_file_via_api(&self, request: &ForgeFileLinesRequest) -> Result<String> {
        let base = git_api_base(&request.repository);
        let mut path = forge_path(&request.path);
        if !path.starts_with('/') {
            path = format!("/{path}");
        }
        let url = format!(
            "{base}/items?path={}&versionDescriptor.version={}&versionDescriptor.versionType=commit&$format=text",
            encode_query_value(&path),
            request.sha(),
        );
        self.get(&request.repository, url)
    }
}

impl ForgeBackend for AzureDevOpsBackend {
    fn list_pull_requests(&self, query: PullRequestListQuery) -> Result<PagedPullRequests> {
        let page_size = query.page_size.max(1);
        let base = git_api_base(&query.repository);
        // Fetch one extra to detect a further page.
        let mut url = format!(
            "{base}/pullRequests?searchCriteria.status=active&$top={}&$skip={}",
            page_size + 1,
            query.already_loaded,
        );
        // "Requested" scope → only PRs where the current user is a reviewer.
        // Best-effort: if the user id can't be resolved, fall back to all active.
        // `PersonallyRequested` is not in Azure DevOps' scope cycle.
        if matches!(
            query.scope,
            PullRequestListScope::ReviewRequested | PullRequestListScope::PersonallyRequested
        ) && let Some(id) = self.current_user_id(&query.repository).ok().flatten()
        {
            url.push_str(&format!("&searchCriteria.reviewerId={id}"));
        }
        let list: AzList<AzPullRequest> = self.get_json(&query.repository, url)?;
        let has_more = list.value.len() > page_size;
        let pull_requests = list
            .value
            .into_iter()
            .take(page_size)
            .map(|pr| pr.into_summary(&query.repository))
            .collect::<Vec<_>>();
        let total_loaded = query.already_loaded + pull_requests.len();
        Ok(PagedPullRequests {
            pull_requests,
            has_more,
            total_loaded,
        })
    }

    fn get_pull_request(&self, target: PullRequestTarget) -> Result<PullRequestDetails> {
        let repository = self.resolve_repository(&target)?;
        let base = git_api_base(&repository);
        let url = format!("{base}/pullRequests/{}", target.number);
        let pr: AzPullRequest = self.get_json(&repository, url)?;
        Ok(pr.into_details(&repository))
    }

    fn get_pull_request_diff(&self, pr: &PullRequestDetails) -> Result<Vec<FilePatch>> {
        // 3-dot diff (merge-base..head) matches PR review semantics, like the
        // GitHub compare API. Sourced from the local clone.
        let root = self
            .local_checkout
            .as_deref()
            .ok_or_else(missing_checkout)?;
        local_diff(root, &pr.base_sha, &pr.head_sha, "...").ok_or_else(|| {
            TuicrError::Forge(format!(
                "Could not diff {}...{} in the local checkout. Fetch the PR's base and source \
                 commits (e.g. `git fetch origin`) and retry.",
                short(&pr.base_sha),
                short(&pr.head_sha),
            ))
        })
    }

    fn get_pull_request_commit_range_diff(
        &self,
        pr: &PullRequestDetails,
        start_sha: &str,
        end_sha: &str,
    ) -> Result<Vec<FilePatch>> {
        let root = self
            .local_checkout
            .as_deref()
            .ok_or_else(missing_checkout)?;
        local_range_diff(root, &pr.base_sha, start_sha, end_sha).ok_or_else(|| {
            TuicrError::UnsupportedOperation(
                "Commit-range diff requires both commits in the local checkout for Azure DevOps"
                    .to_string(),
            )
        })
    }

    fn resolve_diff_base_sha(&self, pr: &PullRequestDetails) -> Option<String> {
        // `base_sha` is `lastMergeTargetCommit` — the target branch tip, which
        // drifts ahead of the branch point as the target moves. The diff above
        // is three-dot, so the old side lives at the merge base. Azure already
        // requires a local checkout for diffing, so this needs no API call.
        let root = self.local_checkout.as_deref()?;
        local_merge_base(root, &pr.base_sha, &pr.head_sha)
    }

    fn local_checkout_path(&self) -> Option<PathBuf> {
        self.local_checkout.clone()
    }

    /// File content at the request's revision: local blob first, REST fallback.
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

    fn line_count_batch_size(&self) -> usize {
        1
    }

    fn file_line_count(&self, request: ForgeFileLinesRequest) -> Result<u32> {
        let content = self.fetch_file_content(request)?;
        Ok(content.lines().count() as u32)
    }

    fn list_review_threads(&self, pr: &PullRequestDetails) -> Result<Vec<RemoteReviewThread>> {
        let base = git_api_base(&pr.repository);
        let url = format!("{base}/pullRequests/{}/threads", pr.number);
        let list: AzList<AzThread> = self.get_json(&pr.repository, url)?;
        // Azure emits many `system` threads (pushes, policy, votes); the model
        // mapping drops those and keeps human-authored threads.
        Ok(list
            .value
            .into_iter()
            .filter_map(AzThread::into_review_thread)
            .collect())
    }

    fn list_pull_request_commits(&self, pr: &PullRequestDetails) -> Result<Vec<PullRequestCommit>> {
        let base = git_api_base(&pr.repository);
        let mut raw_commits = Vec::new();
        let mut continuation_token: Option<String> = None;
        let mut pages = 0usize;

        loop {
            let url = match &continuation_token {
                Some(token) => format!(
                    "{base}/pullRequests/{}/commits?continuationToken={}",
                    pr.number,
                    encode_query_value(token),
                ),
                None => format!("{base}/pullRequests/{}/commits", pr.number),
            };
            let response = self.get_with_continuation(&pr.repository, url)?;
            let list: AzList<AzGitCommitRef> = serde_json::from_str(&response.body)?;
            raw_commits.extend(list.value);
            pages += 1;

            match response.continuation_token {
                Some(next) => {
                    if pages >= MAX_COMMIT_PAGES {
                        return Err(TuicrError::ForgeLimit(format!(
                            "Azure DevOps pull request commits exceed {MAX_COMMIT_PAGES} pages; refusing to use a partial list"
                        )));
                    }
                    if continuation_token.as_deref() == Some(next.as_str()) {
                        return Err(TuicrError::ForgeLimit(
                            "Azure DevOps pull request commits pagination repeated continuation token; refusing to use a partial list"
                                .to_string(),
                        ));
                    }
                    continuation_token = Some(next);
                }
                None => break,
            }
        }

        // Azure returns PR commits newest-first; the ForgeBackend contract is
        // oldest-first (prepare_open_pr reverses once for display).
        Ok(raw_commits
            .into_iter()
            .rev()
            .map(|mut commit| {
                if commit.comment_truncated {
                    // The clone already holds the PR's commits; avoid a REST round trip
                    // for each long message, especially with the Azure CLI transport.
                    let message = self
                        .local_checkout
                        .as_deref()
                        .and_then(|root| read_commit_message(root, &commit.commit_id))
                        .or_else(|| {
                            let url = format!("{base}/commits/{}", commit.commit_id);
                            self.get_json::<AzGitCommitRef>(&pr.repository, url)
                                .ok()
                                .filter(|full| !full.comment_truncated)
                                .map(|full| full.comment)
                        });
                    if let Some(message) = message {
                        commit.comment = message;
                        commit.comment_truncated = false;
                    }
                }
                commit.into_pull_request_commit()
            })
            .collect())
    }

    fn create_review(
        &self,
        pr: &PullRequestDetails,
        request: CreateReviewRequest<'_>,
    ) -> Result<GhCreateReviewResponse> {
        let mut receipts = SubmitReceipts::default();
        let result = (|| -> Result<GhCreateReviewResponse> {
            let base = git_api_base(&pr.repository);
            let threads_url = format!("{base}/pullRequests/{}/threads", pr.number);
            let mut first_thread_id = 0u64;

            // Resolve the voter before anything is posted: a failure here must
            // not be reported after threads already landed.
            let voter = match request.event {
                SubmitEvent::Approve | SubmitEvent::RequestChanges => {
                    Some(self.current_user_id(&pr.repository)?.ok_or_else(|| {
                        TuicrError::Forge(
                            "Could not resolve the current Azure DevOps user to record a vote"
                                .to_string(),
                        )
                    })?)
                }
                SubmitEvent::Comment | SubmitEvent::Draft => None,
            };

            // Resolve every inline thread's iteration anchor before anything is
            // posted: an unrepresentable commit must not leave a lone summary.
            let anchors = if request.comments.is_empty() {
                Vec::new()
            } else {
                self.resolve_thread_contexts(
                    pr,
                    request.commit_id,
                    request.base_commit_id,
                    request.comments,
                )?
            };

            // Overall review body → a context-less PR comment thread.
            if !request.body.is_empty() {
                let payload = json!({
                    "comments": [{ "parentCommentId": 0, "content": request.body, "commentType": "text" }],
                    "status": "active",
                });
                let out = self.send(
                    &pr.repository,
                    "POST",
                    threads_url.clone(),
                    &serde_json::to_string(&payload)?,
                )?;
                capture_thread_id(&out, &mut first_thread_id);
                receipts.body_posted = true;
            }

            // Each inline comment → a thread anchored to a file/line range.
            for (comment, anchor) in request.comments.iter().zip(anchors) {
                let mut file_path = forge_path(&comment.path);
                if !file_path.starts_with('/') {
                    file_path = format!("/{file_path}");
                }
                let start_line = comment.start_line.unwrap_or(comment.line);
                // Azure anchors a thread via left/right file line ranges. We only
                // ever produce single-side ranges (the submit mapper rejects
                // mixed-side ranges), so both endpoints use `comment.side`.
                let start = json!({ "line": start_line, "offset": 1 });
                let end = json!({ "line": comment.line, "offset": 1 });
                let thread_context = match comment.side {
                    GhSide::Right => json!({
                        "filePath": file_path,
                        "rightFileStart": start,
                        "rightFileEnd": end,
                    }),
                    GhSide::Left => json!({
                        "filePath": file_path,
                        "leftFileStart": start,
                        "leftFileEnd": end,
                    }),
                };
                let mut payload = json!({
                    "comments": [{ "parentCommentId": 0, "content": comment.body, "commentType": "text" }],
                    "status": "active",
                    "threadContext": thread_context,
                });
                if let Some(anchor) = anchor {
                    payload["pullRequestThreadContext"] = anchor;
                }
                let out = self.send(
                    &pr.repository,
                    "POST",
                    threads_url.clone(),
                    &serde_json::to_string(&payload)?,
                )?;
                capture_thread_id(&out, &mut first_thread_id);
                receipts.comment_ids.push(comment.comment_id.clone());
            }

            // Approve / reject map to an Azure reviewer vote. Comment and Draft
            // (Azure has no draft-review primitive) post comments without voting.
            let vote = match request.event {
                SubmitEvent::Approve => Some(10),
                SubmitEvent::RequestChanges => Some(-10),
                SubmitEvent::Comment | SubmitEvent::Draft => None,
            };
            if let (Some(vote), Some(user_id)) = (vote, voter) {
                let url = format!("{base}/pullRequests/{}/reviewers/{}", pr.number, user_id);
                let payload = json!({ "vote": vote });
                self.send(
                    &pr.repository,
                    "PUT",
                    url,
                    &serde_json::to_string(&payload)?,
                )?;
            }

            let state = match request.event {
                SubmitEvent::Approve => "APPROVED",
                SubmitEvent::RequestChanges => "CHANGES_REQUESTED",
                SubmitEvent::Comment | SubmitEvent::Draft => "COMMENTED",
            };
            Ok(GhCreateReviewResponse {
                id: first_thread_id,
                html_url: pr.url.clone(),
                state: state.to_string(),
            })
        })();
        result.map_err(|err| receipts.into_error(err))
    }

    fn can_set_draft_state(&self) -> bool {
        true
    }

    fn set_draft_state(&self, pr: &PullRequestDetails, draft: bool) -> Result<Option<String>> {
        let url = format!(
            "{}/pullRequests/{}",
            git_api_base(&pr.repository),
            pr.number
        );
        let body = json!({ "isDraft": draft }).to_string();
        let output = self
            .http
            .request("PATCH", &with_api_version(&url), Some(&body))
            .map_err(|err| match err {
                AzHttpError::Forbidden(_) => TuicrError::Forge(
                    "Cannot change draft state: you lack permission to edit this pull request."
                        .to_string(),
                ),
                err => map_http_error(err, &pr.repository.host),
            })?;
        let updated: AzPullRequest = serde_json::from_str(&output)?;
        if updated.is_draft != draft {
            return Err(TuicrError::Forge(
                "Azure DevOps did not change the pull request's draft state.".to_string(),
            ));
        }
        Ok(None)
    }
}

fn capture_thread_id(output: &str, first: &mut u64) {
    if *first == 0
        && let Ok(thread) = serde_json::from_str::<AzThreadResponse>(output)
        && thread.id != 0
    {
        *first = thread.id;
    }
}

fn missing_checkout() -> TuicrError {
    TuicrError::Forge(
        "Reviewing an Azure DevOps PR needs a local clone of the repository (Azure exposes no \
         unified-diff API). Run tuicr from inside a clone of the repo."
            .to_string(),
    )
}

fn short(sha: &str) -> String {
    sha.chars().take(8).collect()
}

fn map_http_error(error: AzHttpError, host: &str) -> TuicrError {
    match error {
        AzHttpError::Missing(msg) => TuicrError::Forge(msg),
        AzHttpError::Auth(detail) => {
            let hint = if pat_from_env().is_some() {
                "Azure DevOps rejected the PAT (check it isn't expired and has Code: Read & Write \
                 scope for this organization)."
            } else {
                "Azure DevOps authentication failed. This org may not allow `az` AAD tokens — set \
                 a PAT in AZURE_DEVOPS_EXT_PAT, or run `az login` for the right tenant."
            };
            TuicrError::Forge(format!("{hint}\n{}", trim_detail(&detail)))
        }
        AzHttpError::Forbidden(detail) => TuicrError::Forge(format!(
            "Azure DevOps denied the request (HTTP 403): your account lacks permission for it.\n{}",
            trim_detail(&detail)
        )),
        AzHttpError::Failed { status, body } => {
            let status = status.map(|s| format!(" (HTTP {s})")).unwrap_or_default();
            TuicrError::Forge(format!(
                "Azure DevOps request to {host} failed{status}: {}",
                trim_detail(&body)
            ))
        }
    }
}

// ---------- URL & target parsing ----------

/// True when `host` is an Azure DevOps cloud host.
fn is_cloud_host(host: &str) -> bool {
    let host = host.to_ascii_lowercase();
    host == "dev.azure.com"
        || host == "ssh.dev.azure.com"
        || host.ends_with(".visualstudio.com")
        || host == "vs-ssh.visualstudio.com"
}

/// Hostname of the self-hosted Azure DevOps Server / TFS named by
/// `AZURE_DEVOPS_SERVER_URL`, lowercased. Accepts a bare host or any URL form
/// (`https://tfs.example.com/DefaultCollection`, `ssh://tfs.example.com:22/...`).
fn configured_server_host() -> Option<String> {
    let raw = std::env::var(SERVER_URL_ENV_VAR).ok()?;
    let rest = strip_scheme(raw.trim()).unwrap_or(raw.trim());
    let authority = rest.split('/').next()?;
    let authority = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let host = strip_port(authority).to_ascii_lowercase();
    (!host.is_empty()).then_some(host)
}

/// Parse an Azure DevOps remote (git) URL into a `ForgeRepository`.
///
/// Accepts the HTTPS forms `https://dev.azure.com/{org}/{project}/_git/{repo}`
/// and `https://{org}.visualstudio.com/[DefaultCollection/]{project}/_git/{repo}`
/// (optionally with an `{org}@` userinfo prefix), and the SSH forms
/// `git@ssh.dev.azure.com:v3/{org}/{project}/{repo}` /
/// `{org}@vs-ssh.visualstudio.com:v3/{org}/{project}/{repo}`. Cloud hosts are
/// normalized to `dev.azure.com`.
///
/// A self-hosted Azure DevOps Server / TFS is recognized only when its hostname
/// matches `AZURE_DEVOPS_SERVER_URL`: it has no reserved hostname, so it cannot
/// be told apart from any other git host. Its `{collection}/{project}` path is
/// packed into `owner` like the cloud `org/project`, and the host is kept.
/// Returns `None` for any other host.
pub fn parse_azure_remote_url(remote_url: &str) -> Option<ForgeRepository> {
    parse_azure_remote_url_with(remote_url, configured_server_host().as_deref())
}

fn parse_azure_remote_url_with(
    remote_url: &str,
    server_host: Option<&str>,
) -> Option<ForgeRepository> {
    let trimmed = trim_url_suffix(remote_url.trim());
    if trimmed.is_empty() {
        return None;
    }
    let is_server = |host: &str| server_host.is_some_and(|s| s.eq_ignore_ascii_case(host));

    // SCP-like SSH: `user@host:path`.
    if let Some((host, path)) = parse_scp_like_remote(trimmed) {
        if is_server(host) {
            return azure_from_https_path(host, path);
        }
        if !is_cloud_host(host) {
            return None;
        }
        return azure_from_ssh_path(path);
    }

    let without_scheme = strip_scheme(trimmed).unwrap_or(trimmed);
    let (authority, path) = without_scheme.split_once('/')?;
    let host = strip_port(authority.rsplit_once('@').map_or(authority, |(_, h)| h));
    if !is_cloud_host(host) && !is_server(host) {
        return None;
    }
    if trimmed.starts_with("ssh://")
        && is_cloud_host(host)
        && path
            .split_once('/')
            .is_some_and(|(prefix, _)| prefix.eq_ignore_ascii_case("v3"))
    {
        azure_from_ssh_path(path)
    } else {
        azure_from_https_path(host, path)
    }
}

/// Build the repository from an HTTPS path (everything after the host).
fn azure_from_https_path(host: &str, path: &str) -> Option<ForgeRepository> {
    let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    let git_idx = segments
        .iter()
        .position(|&s| s.eq_ignore_ascii_case("_git"))?;
    let repo = strip_git_suffix(segments.get(git_idx + 1)?);
    if repo.is_empty() {
        return None;
    }

    if !is_cloud_host(host) {
        // Self-hosted: every segment before the project is the collection path
        // (`DefaultCollection`, or `tfs/DefaultCollection` under a virtual
        // directory), so none of them may be dropped. `/{collection}/_git/{repo}`
        // is the project's default repo, whose name is the project's. Under a
        // virtual directory that shorthand is ambiguous: callers must provide
        // the explicit collection/project path instead.
        let before = &segments[..git_idx];
        let owner = match before.len() {
            0 => return None,
            1 => format!("{}/{repo}", before[0]),
            _ => before.join("/"),
        };
        return Some(ForgeRepository::azure(
            host.to_ascii_lowercase(),
            owner,
            repo,
        ));
    }

    // Segments before `_git`, minus the `DefaultCollection` legacy token.
    let before: Vec<&str> = segments[..git_idx]
        .iter()
        .copied()
        .filter(|&s| !s.eq_ignore_ascii_case("DefaultCollection"))
        .collect();

    let (org, project) = if host.to_ascii_lowercase().ends_with(".visualstudio.com") {
        // org lives in the subdomain; path holds just the project.
        let org = host.split('.').next()?;
        let project = *before.last()?;
        (org.to_string(), project.to_string())
    } else {
        // dev.azure.com: path is org/project.
        if before.len() < 2 {
            return None;
        }
        (before[0].to_string(), before[before.len() - 1].to_string())
    };
    if org.is_empty() || project.is_empty() {
        return None;
    }
    Some(ForgeRepository::azure(
        DEFAULT_AZURE_HOST,
        format!("{org}/{project}"),
        repo,
    ))
}

/// Build the repository from an SSH path (`v3/{org}/{project}/{repo}`).
fn azure_from_ssh_path(path: &str) -> Option<ForgeRepository> {
    let mut segments = path
        .split('/')
        .filter(|segment| !segment.is_empty())
        .peekable();
    if segments
        .peek()
        .is_some_and(|segment| segment.eq_ignore_ascii_case("v3"))
    {
        segments.next();
    }
    let org = segments.next()?;
    let project = segments.next()?;
    let repo = strip_git_suffix(segments.next()?);
    if repo.is_empty() {
        return None;
    }
    Some(ForgeRepository::azure(
        DEFAULT_AZURE_HOST,
        format!("{org}/{project}"),
        repo,
    ))
}

/// Parse a PR target: a bare number or an Azure PR web URL.
///
/// There is deliberately no `org/project/repo#id` shorthand: a bare `a/b/c#n`
/// is ambiguous with GitHub Enterprise's `host/owner/repo#n` form (which the
/// GitHub parser claims earlier in the chain). Azure PRs are referenced by
/// number or full URL.
pub fn parse_pull_request_target_azure(input: &str) -> Result<PullRequestTarget> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return malformed_target(input);
    }

    if let Some(target) = parse_numeric_target(trimmed) {
        return Ok(target);
    }
    if let Some(target) = parse_azure_url_target(trimmed) {
        return Ok(target);
    }
    malformed_target(input)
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

fn parse_azure_url_target(target: &str) -> Option<PullRequestTarget> {
    // The repo parser already tolerates the trailing `/pullrequest/{id}` (it
    // only reads up to the segment after `_git`).
    // Browser-copied URLs carry `?_a=files` or `#...`; parse without them but
    // keep the original text for display.
    let url = trim_url_suffix(target);
    let repository = parse_azure_remote_url(url)?;
    let (_, path) = strip_scheme(url)?.split_once('/')?;
    let mut route = path.split('/').filter(|segment| !segment.is_empty());
    route.find(|segment| segment.eq_ignore_ascii_case("_git"))?;
    route.next()?; // repository
    if !route.next()?.eq_ignore_ascii_case("pullrequest") {
        return None;
    }
    let number = route.next()?.parse::<u64>().ok()?;
    if number == 0 {
        return None;
    }
    Some(PullRequestTarget::with_repository(
        repository, number, target,
    ))
}

fn malformed_target<T>(input: &str) -> Result<T> {
    Err(TuicrError::Forge(format!(
        "Malformed Azure DevOps pull request target: `{input}`"
    )))
}

// ---------- Small URL helpers (mirror gh/glab) ----------

fn strip_git_suffix(value: &str) -> &str {
    value.strip_suffix(".git").unwrap_or(value)
}

#[cfg(test)]
mod tests {
    use crate::forge::remote_url::MAX_DETAIL_CHARS;
    use std::path::PathBuf;
    use std::sync::Mutex;

    use super::*;
    use crate::forge::local_git::test_support::{init_repo, init_repo_with_commit};
    use crate::forge::submit::InlineComment;

    fn azure_repo() -> ForgeRepository {
        ForgeRepository::azure("dev.azure.com", "myorg/myproject", "myrepo")
    }

    // ---- URL parsing ----

    #[test]
    fn parses_https_dev_azure_remote() {
        let repo =
            parse_azure_remote_url("https://dev.azure.com/myorg/myproject/_git/myrepo").unwrap();
        assert_eq!(repo, azure_repo());
    }

    #[test]
    fn parses_https_dev_azure_remote_with_at_sign_in_project_or_repo() {
        let repo =
            parse_azure_remote_url("https://dev.azure.com/myorg/my@project/_git/my@repo").unwrap();
        assert_eq!(
            repo,
            ForgeRepository::azure("dev.azure.com", "myorg/my@project", "my@repo")
        );

        let with_user =
            parse_azure_remote_url("https://myorg@dev.azure.com/myorg/my@project/_git/my@repo.git")
                .unwrap();
        assert_eq!(with_user, repo);
    }

    fn tfs_repo(owner: &str, name: &str) -> ForgeRepository {
        ForgeRepository::azure("tfs.example.com", owner, name)
    }

    #[test]
    fn parses_self_hosted_remotes_keeping_host_and_collection() {
        let host = Some("tfs.example.com");
        for url in [
            "https://tfs.example.com/DefaultCollection/Backup/_git/vbr.git",
            "https://user@TFS.example.com:8443/DefaultCollection/Backup/_git/vbr",
            "ssh://tfs.example.com/DefaultCollection/Backup/_git/vbr",
            "ssh://tfs.example.com:22/DefaultCollection/Backup/_git/vbr",
            "https://tfs.example.com/DefaultCollection/Backup/_git/vbr/pullrequest/7",
        ] {
            assert_eq!(
                parse_azure_remote_url_with(url, host),
                Some(tfs_repo("DefaultCollection/Backup", "vbr")),
                "{url}"
            );
        }
    }

    #[test]
    fn parses_self_hosted_virtual_directory_and_default_repo() {
        let host = Some("tfs.example.com");
        assert_eq!(
            parse_azure_remote_url_with("https://tfs.example.com/tfs/Coll/Proj/_git/r", host),
            Some(tfs_repo("tfs/Coll/Proj", "r"))
        );
        assert_eq!(
            parse_azure_remote_url_with("https://tfs.example.com/Coll/_git/Proj", host),
            Some(tfs_repo("Coll/Proj", "Proj"))
        );
    }

    #[test]
    fn ignores_self_hosted_remotes_unless_host_is_configured() {
        let url = "https://tfs.example.com/DefaultCollection/Backup/_git/vbr";
        assert_eq!(parse_azure_remote_url_with(url, None), None);
        assert_eq!(
            parse_azure_remote_url_with(url, Some("other.example.com")),
            None
        );
    }

    #[test]
    fn splits_self_hosted_owner_at_the_project() {
        let repo = tfs_repo("tfs/Coll/Proj", "r");
        assert_eq!(
            azure_coords(&repo).unwrap(),
            ("tfs/Coll".to_string(), "Proj".to_string())
        );
        assert_eq!(
            git_api_base(&repo),
            "https://tfs.example.com/tfs/Coll/Proj/_apis/git/repositories/r"
        );
    }

    #[test]
    fn parses_https_remote_with_org_userinfo_and_git_suffix() {
        let repo =
            parse_azure_remote_url("https://myorg@dev.azure.com/myorg/myproject/_git/myrepo.git")
                .unwrap();
        assert_eq!(repo, azure_repo());
    }

    #[test]
    fn parses_visualstudio_remote() {
        let repo =
            parse_azure_remote_url("https://myorg.visualstudio.com/myproject/_git/myrepo").unwrap();
        assert_eq!(repo, azure_repo());
    }

    #[test]
    fn parses_visualstudio_remote_with_default_collection() {
        let repo = parse_azure_remote_url(
            "https://myorg.visualstudio.com/DefaultCollection/myproject/_git/myrepo",
        )
        .unwrap();
        assert_eq!(repo, azure_repo());
    }

    #[test]
    fn parses_ssh_remote() {
        let repo =
            parse_azure_remote_url("git@ssh.dev.azure.com:v3/myorg/myproject/myrepo").unwrap();
        assert_eq!(repo, azure_repo());
    }

    #[test]
    fn preserves_azure_ssh_coordinates_named_v3() {
        for url in [
            "git@ssh.dev.azure.com:v3/myorg/v3/v3",
            "ssh://git@ssh.dev.azure.com/v3/myorg/v3/v3",
        ] {
            let repo = parse_azure_remote_url(url).expect(url);
            assert_eq!(repo.owner, "myorg/v3", "{url}");
            assert_eq!(repo.name, "v3", "{url}");
        }
    }

    #[test]
    fn parses_the_legacy_visual_studio_ssh_path() {
        let repo =
            parse_azure_remote_url("ssh://myorg@myorg.visualstudio.com:22/myproject/_git/myrepo")
                .unwrap();
        assert_eq!(repo, azure_repo());
    }

    #[cfg(unix)]
    #[test]
    fn azure_cli_auth_transport_reads_continuation_headers() {
        use std::io::{BufRead, BufReader, Write};
        use std::net::{TcpListener, TcpStream};
        use std::os::unix::fs::PermissionsExt;
        use std::process::Command;

        const TEST_URL: &str = "TUICR_TEST_AZURE_CLI_PAGE_URL";
        if let Ok(url) = std::env::var(TEST_URL) {
            let response = AzCliHttp
                .request_with_continuation("GET", &url, None)
                .unwrap();
            assert_eq!(response.body.trim(), r#"{"value":[]}"#);
            assert_eq!(response.continuation_token.as_deref(), Some("page-two"));
            return;
        }

        let temp = tempfile::tempdir().unwrap();
        let az = temp.path().join(crate::forge::forge_cli("az"));
        std::fs::write(
            &az,
            r#"#!/bin/sh
case "$1 $2" in
  'account get-access-token') printf '%s\n' fake-cli-token ;;
  'rest --resource') printf '%s\n' '{"value":[]}' ;;
  *) exit 2 ;;
esac
"#,
        )
        .unwrap();
        std::fs::set_permissions(az, std::fs::Permissions::from_mode(0o700)).unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut authenticated = false;
            for line in BufReader::new(&mut stream).lines() {
                let line = line.unwrap();
                if line.is_empty() {
                    break;
                }
                authenticated |= line.eq_ignore_ascii_case("Authorization: Bearer fake-cli-token");
            }
            if authenticated {
                stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 12\r\nx-ms-continuationtoken: page-two\r\n\r\n{\"value\":[]}").unwrap();
            }
            authenticated
        });
        let child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "forge::azure::az::tests::azure_cli_auth_transport_reads_continuation_headers",
            ])
            .env("PATH", temp.path())
            .env("NO_PROXY", "127.0.0.1")
            .env(TEST_URL, format!("http://{addr}/commits"))
            .output()
            .unwrap();
        // Unblock accept when the child used the old CLI transport.
        drop(TcpStream::connect(addr));
        let authenticated = server.join().unwrap();
        assert!(
            child.status.success(),
            "{}",
            String::from_utf8_lossy(&child.stdout)
        );
        assert!(
            authenticated,
            "Azure REST request should use the CLI's bearer token"
        );
    }

    #[test]
    fn rejects_non_azure_host() {
        assert!(parse_azure_remote_url("https://github.com/agavra/tuicr").is_none());
        assert!(parse_azure_remote_url("git@github.com:agavra/tuicr.git").is_none());
    }

    // ---- Target parsing ----

    #[test]
    fn parses_numeric_target() {
        let target = parse_pull_request_target_azure("125").unwrap();
        assert_eq!(target.number, 125);
        assert!(target.repository.is_none());
    }

    #[test]
    fn parses_pr_web_url_target() {
        let target = parse_pull_request_target_azure(
            "https://dev.azure.com/myorg/myproject/_git/myrepo/pullrequest/42",
        )
        .unwrap();
        assert_eq!(target.number, 42);
        assert_eq!(target.repository.unwrap(), azure_repo());
    }

    #[test]
    fn parses_pr_web_url_target_with_query_and_fragment() {
        for suffix in ["?_a=files", "?_a=overview#discussion", "/?_a=files", "#x"] {
            let url =
                format!("https://dev.azure.com/myorg/myproject/_git/myrepo/pullrequest/42{suffix}");
            let target = parse_pull_request_target_azure(&url).unwrap();
            assert_eq!(target.number, 42, "{url}");
            assert_eq!(target.repository.unwrap(), azure_repo(), "{url}");
        }
    }

    #[test]
    fn rejects_malformed_target() {
        assert!(parse_pull_request_target_azure("not/a/target").is_err());
    }

    // ---- Coordinate helper ----

    #[test]
    fn azure_coords_splits_owner() {
        let (org, project) = azure_coords(&azure_repo()).unwrap();
        assert_eq!(org, "myorg");
        assert_eq!(project, "myproject");
    }

    #[test]
    fn azure_coords_errors_without_project() {
        let repo = ForgeRepository::azure("dev.azure.com", "myorg", "myrepo");
        assert!(azure_coords(&repo).is_err());
    }

    // ---- Error detail ----

    #[test]
    fn trim_detail_caps_characters_without_splitting_a_multi_byte_character() {
        // given — a body whose 400th *byte* falls inside a 3-byte character.
        // Capping by byte offset panicked here, so a long non-ASCII error
        // body from Azure DevOps took the whole TUI down instead of reporting.
        let detail = format!("{}{}", "a".repeat(399), "€".repeat(10));
        // when
        let trimmed = trim_detail(&detail);
        // then — 400 characters kept, plus the ellipsis
        assert_eq!(trimmed.chars().count(), MAX_DETAIL_CHARS + 1);
        assert!(trimmed.ends_with("a€…"), "unexpected tail: {trimmed}");
    }

    #[test]
    fn trim_detail_leaves_short_detail_untrimmed_and_collapses_whitespace() {
        assert_eq!(trim_detail("  not\n  found\t "), "not found");
    }

    // ---- create_review payload (via a recording transport) ----

    struct RecordingHttp {
        calls: Mutex<Vec<(String, String, Option<String>)>>,
        lookups: Mutex<Vec<String>>,
        responses: Mutex<Vec<AzHttpResult<String>>>,
        continuation_tokens: Mutex<Vec<Option<String>>>,
        iterations: String,
    }

    impl RecordingHttp {
        fn with_responses(responses: Vec<String>) -> Self {
            Self {
                calls: Mutex::new(Vec::new()),
                lookups: Mutex::new(Vec::new()),
                iterations: ITERATIONS.to_string(),
                responses: Mutex::new(responses.into_iter().map(Ok).collect()),
                continuation_tokens: Mutex::new(Vec::new()),
            }
        }
    }

    impl AzHttp for RecordingHttp {
        fn request(&self, method: &str, url: &str, body: Option<&str>) -> AzHttpResult<String> {
            // Iteration lookups are canned and not recorded, so tests see only
            // the calls they care about.
            if method == "GET" && url.contains("/iterations") {
                self.lookups.lock().unwrap().push(url.to_string());
                return Ok(if !url.contains("/changes") {
                    self.iterations.as_str()
                } else if url.contains("$skip=0") {
                    CHANGES_PAGE_1
                } else {
                    CHANGES_PAGE_2
                }
                .to_string());
            }
            self.calls.lock().unwrap().push((
                method.to_string(),
                url.to_string(),
                body.map(str::to_string),
            ));
            let mut responses = self.responses.lock().unwrap();
            if responses.is_empty() {
                Ok("{}".to_string())
            } else {
                responses.remove(0)
            }
        }

        fn request_with_continuation(
            &self,
            method: &str,
            url: &str,
            body: Option<&str>,
        ) -> AzHttpResult<AzHttpResponse> {
            let body = self.request(method, url, body)?;
            let mut tokens = self.continuation_tokens.lock().unwrap();
            let continuation_token = if tokens.is_empty() {
                None
            } else {
                tokens.remove(0)
            };
            Ok(AzHttpResponse {
                body,
                continuation_token,
            })
        }
    }

    /// A transport the test can inspect after the backend has used it.
    #[derive(Clone)]
    struct SharedHttp(std::sync::Arc<RecordingHttp>);
    impl SharedHttp {
        fn new(responses: Vec<String>) -> Self {
            Self(std::sync::Arc::new(RecordingHttp::with_responses(
                responses,
            )))
        }

        fn with_pages(pages: Vec<(String, Option<String>)>) -> Self {
            let (bodies, tokens): (Vec<_>, Vec<_>) = pages.into_iter().unzip();
            let http = RecordingHttp::with_responses(bodies);
            *http.continuation_tokens.lock().unwrap() = tokens;
            Self(std::sync::Arc::new(http))
        }

        fn with_iterations(responses: Vec<String>, iterations: &str) -> Self {
            let mut http = RecordingHttp::with_responses(responses);
            http.iterations = iterations.to_string();
            Self(std::sync::Arc::new(http))
        }
    }
    impl AzHttp for SharedHttp {
        fn request(&self, method: &str, url: &str, body: Option<&str>) -> AzHttpResult<String> {
            self.0.request(method, url, body)
        }

        fn request_with_continuation(
            &self,
            method: &str,
            url: &str,
            body: Option<&str>,
        ) -> AzHttpResult<AzHttpResponse> {
            self.0.request_with_continuation(method, url, body)
        }
    }

    fn pr_details() -> PullRequestDetails {
        PullRequestDetails {
            repository: azure_repo(),
            number: 42,
            title: "t".to_string(),
            url: "https://dev.azure.com/myorg/myproject/_git/myrepo/pullrequest/42".to_string(),
            state: "OPEN".to_string(),
            is_draft: false,
            author: None,
            head_ref_name: "feature".to_string(),
            base_ref_name: "main".to_string(),
            head_sha: "head111".to_string(),
            base_sha: "base000".to_string(),
            body: String::new(),
            updated_at: None,
            closed: false,
            merged_at: None,
            diff_start_sha: None,
        }
    }

    fn inline(line: u32, side: GhSide) -> InlineComment {
        InlineComment {
            path: PathBuf::from("src/lib.rs"),
            line,
            side,
            counterpart_line: None,
            start_line: None,
            start_side: None,
            range_anchors: None,
            old_path: None,
            body: "please fix".to_string(),
            comment_id: "c1".to_string(),
        }
    }

    fn body_json(call: &(String, String, Option<String>)) -> serde_json::Value {
        serde_json::from_str(call.2.as_deref().unwrap()).unwrap()
    }

    #[test]
    fn should_read_a_truncated_commit_message_from_the_clone_without_an_extra_request() {
        // given
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        let sha = init_repo_with_commit(
            root,
            &[
                "Fix the parser",
                "Handle nested expressions.",
                "Keep context.",
            ],
        );
        let sha = sha.as_str();
        let shared = SharedHttp::new(vec![
            json!({
                "count": 1,
                "value": [{
                    "commitId": sha,
                    "comment": "Fix the par",
                    "commentTruncated": true,
                    "author": { "name": "Alice" }
                }]
            })
            .to_string(),
        ]);
        let backend =
            AzureDevOpsBackend::with_transport(Some(azure_repo()), Box::new(shared.clone()))
                .with_local_checkout(Some(root.to_path_buf()));

        // when
        let commits = backend.list_pull_request_commits(&pr_details()).unwrap();

        // then
        assert_eq!(commits.len(), 1);
        assert_eq!(commits[0].oid, sha);
        assert_eq!(commits[0].summary, "Fix the parser");
        assert_eq!(
            commits[0].body.as_deref(),
            Some("Handle nested expressions.\n\nKeep context.")
        );
        assert_eq!(commits[0].author, "Alice");
        let calls = shared.0.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].0, "GET");
        assert!(calls[0].1.contains("/pullRequests/42/commits"));
    }

    #[test]
    fn should_fetch_a_truncated_message_when_the_commit_is_missing_from_the_clone() {
        // given
        let dir = tempfile::tempdir().expect("tempdir");
        init_repo(dir.path());
        let shared = SharedHttp::new(vec![
            r#"{"count":1,"value":[{"commitId":"abcdef1234567890","comment":"Fix the par","commentTruncated":true,"author":{"name":"Alice"}}]}"#.to_string(),
            r#"{"commitId":"abcdef1234567890","comment":"Fix the parser\n\nHandle nested expressions.\n\nKeep context.\n"}"#.to_string(),
        ]);
        let backend =
            AzureDevOpsBackend::with_transport(Some(azure_repo()), Box::new(shared.clone()))
                .with_local_checkout(Some(dir.path().to_path_buf()));

        // when
        let commits = backend.list_pull_request_commits(&pr_details()).unwrap();

        // then
        assert_eq!(commits.len(), 1);
        assert_eq!(commits[0].summary, "Fix the parser");
        assert_eq!(
            commits[0].body.as_deref(),
            Some("Handle nested expressions.\n\nKeep context.")
        );
        assert_eq!(commits[0].author, "Alice");
        let calls = shared.0.calls.lock().unwrap();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].0, "GET");
        assert!(calls[0].1.contains("/pullRequests/42/commits"));
        assert_eq!(calls[1].0, "GET");
        assert_eq!(
            calls[1].1,
            "https://dev.azure.com/myorg/myproject/_apis/git/repositories/myrepo/commits/abcdef1234567890?api-version=7.1"
        );
    }

    #[test]
    fn should_use_an_untruncated_commit_without_an_extra_request() {
        // given
        let shared = SharedHttp::new(vec![
            r#"{"count":1,"value":[{"commitId":"abcdef1234567890","comment":"Fix the parser\n\nHandle nested expressions.","commentTruncated":false}]}"#.to_string(),
        ]);
        let backend =
            AzureDevOpsBackend::with_transport(Some(azure_repo()), Box::new(shared.clone()));
        // when
        let commits = backend.list_pull_request_commits(&pr_details()).unwrap();
        // then
        assert_eq!(commits.len(), 1);
        assert_eq!(commits[0].summary, "Fix the parser");
        assert_eq!(
            commits[0].body.as_deref(),
            Some("Handle nested expressions.")
        );
        assert_eq!(shared.0.calls.lock().unwrap().len(), 1);
    }

    #[test]
    fn should_keep_the_commit_list_when_a_full_message_fetch_fails() {
        // given: Azure returns commits newest-first
        let shared = SharedHttp::new(vec![
            r#"{"count":3,"value":[
                {"commitId":"cccc","comment":"Third sub","commentTruncated":true},
                {"commitId":"bbbb","comment":"Second subject\n\nComplete body."},
                {"commitId":"aaaa","comment":"First subject\n\nPartial body","commentTruncated":true}
            ]}"#
            .to_string(),
        ]);
        shared.0.responses.lock().unwrap().extend([
            Err(AzHttpError::Failed {
                status: Some(503),
                body: "Unavailable".to_string(),
            }),
            Ok(r#"{"commitId":"cccc","comment":"Third subject\n\nThird body."}"#.to_string()),
        ]);
        let backend =
            AzureDevOpsBackend::with_transport(Some(azure_repo()), Box::new(shared.clone()));
        // when
        let commits = backend.list_pull_request_commits(&pr_details()).unwrap();
        // then
        assert_eq!(commits.len(), 3);
        assert_eq!(commits[0].oid, "aaaa");
        assert_eq!(commits[0].summary, "First subject");
        assert_eq!(commits[0].body, None);
        assert_eq!(commits[1].body.as_deref(), Some("Complete body."));
        assert_eq!(commits[2].summary, "Third subject");
        assert_eq!(commits[2].body.as_deref(), Some("Third body."));
        assert_eq!(shared.0.calls.lock().unwrap().len(), 3);
    }

    #[test]
    fn should_not_use_a_body_when_the_full_commit_is_still_flagged_truncated() {
        // given
        let shared = SharedHttp::new(vec![
            r#"{"count":1,"value":[{"commitId":"aaaa","comment":"Subject","commentTruncated":true}]}"#.to_string(),
            r#"{"commitId":"aaaa","comment":"Subject\n\nPartial body","commentTruncated":true}"#.to_string(),
        ]);
        let backend =
            AzureDevOpsBackend::with_transport(Some(azure_repo()), Box::new(shared.clone()));
        // when
        let commits = backend.list_pull_request_commits(&pr_details()).unwrap();
        // then
        assert_eq!(commits.len(), 1);
        assert_eq!(commits[0].summary, "Subject");
        assert_eq!(commits[0].body, None);
        assert_eq!(shared.0.calls.lock().unwrap().len(), 2);
    }

    #[test]
    fn should_return_pull_request_commits_oldest_first() {
        // given: Azure returns PR commits newest-first
        let shared = SharedHttp::new(vec![
            r#"{"count":3,"value":[
                {"commitId":"cccc","comment":"Third (newest)"},
                {"commitId":"bbbb","comment":"Second"},
                {"commitId":"aaaa","comment":"First (oldest)"}
            ]}"#
            .to_string(),
        ]);
        let backend =
            AzureDevOpsBackend::with_transport(Some(azure_repo()), Box::new(shared.clone()));

        // when
        let commits = backend.list_pull_request_commits(&pr_details()).unwrap();

        // then
        let oids: Vec<&str> = commits.iter().map(|c| c.oid.as_str()).collect();
        assert_eq!(oids, vec!["aaaa", "bbbb", "cccc"]);
    }

    #[test]
    fn should_follow_continuation_tokens_when_listing_pull_request_commits() {
        // given: two newest-first pages linked by x-ms-continuationtoken
        let shared = SharedHttp::with_pages(vec![
            (
                r#"{"count":2,"value":[
                    {"commitId":"4444","comment":"Fourth"},
                    {"commitId":"3333","comment":"Third"}
                ]}"#
                .to_string(),
                Some("tok+2&next".to_string()),
            ),
            (
                r#"{"count":2,"value":[
                    {"commitId":"2222","comment":"Second"},
                    {"commitId":"1111","comment":"First"}
                ]}"#
                .to_string(),
                None,
            ),
        ]);
        let backend =
            AzureDevOpsBackend::with_transport(Some(azure_repo()), Box::new(shared.clone()));

        // when
        let commits = backend.list_pull_request_commits(&pr_details()).unwrap();

        // then: reversed across all pages to oldest-first
        let oids: Vec<&str> = commits.iter().map(|c| c.oid.as_str()).collect();
        assert_eq!(oids, vec!["1111", "2222", "3333", "4444"]);
        let calls = shared.0.calls.lock().unwrap();
        assert_eq!(calls.len(), 2);
        assert!(
            calls[1].1.contains("continuationToken=tok%2B2%26next"),
            "expected encoded continuationToken in second request, got {}",
            calls[1].1
        );
    }

    #[test]
    fn should_return_forge_limit_when_pull_request_commits_exceed_max_pages() {
        // given: MAX_COMMIT_PAGES pages and still a continuation token remaining
        let pages = (0..MAX_COMMIT_PAGES)
            .map(|i| {
                (
                    format!(r#"{{"count":1,"value":[{{"commitId":"c{i:04}","comment":"c{i}"}}]}}"#),
                    Some(format!("tok-{i}")),
                )
            })
            .collect();
        let shared = SharedHttp::with_pages(pages);
        let backend =
            AzureDevOpsBackend::with_transport(Some(azure_repo()), Box::new(shared.clone()));

        // when
        let err = backend
            .list_pull_request_commits(&pr_details())
            .expect_err("exceeding MAX_COMMIT_PAGES must fail with ForgeLimit");

        // then
        assert!(matches!(err, TuicrError::ForgeLimit(_)), "got {err:?}");
        assert_eq!(shared.0.calls.lock().unwrap().len(), MAX_COMMIT_PAGES);
    }

    // Iteration 4 shares iteration 3's head commit (the later one wins);
    // iterations 1 and 2 share `old000` (the later one is the base anchor).
    const ITERATIONS: &str = r#"{"value":[
        {"id":1,"sourceRefCommit":{"commitId":"old000"},"commonRefCommit":{"commitId":"base000"}},
        {"id":2,"sourceRefCommit":{"commitId":"old000"},"commonRefCommit":{"commitId":"base000"}},
        {"id":3,"sourceRefCommit":{"commitId":"head111"},"commonRefCommit":{"commitId":"base000"}},
        {"id":4,"sourceRefCommit":{"commitId":"head111"},"commonRefCommit":{"commitId":"base000"}}]}"#;
    // Two pages; page 2 repeats a non-advancing `nextSkip` (must not loop).
    const CHANGES_PAGE_1: &str = r#"{"nextSkip":1,"changeEntries":[
        {"changeTrackingId":7,"item":{"path":"/src/lib.rs"}}]}"#;
    const CHANGES_PAGE_2: &str = r#"{"nextSkip":1,"changeEntries":[
        {"changeTrackingId":8,"item":{"path":"/src/later.rs"}},
        {"changeTrackingId":9,"item":{"path":"/src/a\\b.rs"}}]}"#;

    #[test]
    fn create_review_anchors_threads_to_the_reviewed_iteration() {
        let shared = SharedHttp::new(vec![r#"{"id": 1}"#.to_string()]);
        let backend =
            AzureDevOpsBackend::with_transport(Some(azure_repo()), Box::new(shared.clone()));
        let comments = [inline(10, GhSide::Right)];
        let request = CreateReviewRequest {
            event: SubmitEvent::Comment,
            commit_id: "head111",
            base_commit_id: None,
            body: "",
            comments: &comments,
        };
        backend.create_review(&pr_details(), request).unwrap();
        let calls = shared.0.calls.lock().unwrap();
        let lookups = shared.0.lookups.lock().unwrap();
        assert!(lookups[1].contains("/iterations/4/changes?$compareTo=0&$skip=0"));
        let ctx = &body_json(&calls[0])["pullRequestThreadContext"];
        assert_eq!(ctx["changeTrackingId"], 7);
        assert_eq!(ctx["iterationContext"]["firstComparingIteration"], 4);
        assert_eq!(ctx["iterationContext"]["secondComparingIteration"], 4);
    }

    #[test]
    fn create_review_finds_files_on_later_change_pages_and_without_a_leading_slash() {
        let shared = SharedHttp::new(vec![r#"{"id": 1}"#.to_string()]);
        let backend =
            AzureDevOpsBackend::with_transport(Some(azure_repo()), Box::new(shared.clone()));
        let mut comment = inline(1, GhSide::Right);
        comment.path = PathBuf::from("src/later.rs");
        let comments = [comment];
        let request = CreateReviewRequest {
            event: SubmitEvent::Comment,
            commit_id: "head111",
            base_commit_id: None,
            body: "",
            comments: &comments,
        };
        backend.create_review(&pr_details(), request).unwrap();
        let calls = shared.0.calls.lock().unwrap();
        let ctx = &body_json(&calls[0])["pullRequestThreadContext"];
        assert_eq!(ctx["changeTrackingId"], 8);
    }

    #[test]
    fn create_review_rejects_a_file_the_iteration_does_not_change_before_any_post() {
        let shared = SharedHttp::new(vec![]);
        let backend =
            AzureDevOpsBackend::with_transport(Some(azure_repo()), Box::new(shared.clone()));
        let mut comment = inline(1, GhSide::Right);
        comment.path = PathBuf::from("src/other.rs");
        let comments = [inline(10, GhSide::Right), comment];
        let request = CreateReviewRequest {
            event: SubmitEvent::Comment,
            commit_id: "head111",
            base_commit_id: None,
            body: "summary",
            comments: &comments,
        };
        let err = backend.create_review(&pr_details(), request).unwrap_err();
        assert!(err.to_string().contains("src/other.rs"), "{err}");
        assert!(shared.0.calls.lock().unwrap().is_empty());
    }

    #[test]
    fn create_review_without_inline_comments_skips_the_iteration_lookup() {
        let shared = SharedHttp::new(vec![r#"{"id": 1}"#.to_string()]);
        let backend =
            AzureDevOpsBackend::with_transport(Some(azure_repo()), Box::new(shared.clone()));
        let request = CreateReviewRequest {
            event: SubmitEvent::Comment,
            commit_id: "unknown",
            base_commit_id: None,
            body: "summary",
            comments: &[],
        };
        backend.create_review(&pr_details(), request).unwrap();
        assert!(shared.0.lookups.lock().unwrap().is_empty());
        assert_eq!(shared.0.calls.lock().unwrap().len(), 1);
    }

    #[test]
    fn create_review_rejects_a_commit_that_is_not_an_iteration_before_any_post() {
        let shared = SharedHttp::new(vec![]);
        let backend =
            AzureDevOpsBackend::with_transport(Some(azure_repo()), Box::new(shared.clone()));
        let comments = [inline(10, GhSide::Right)];
        let request = CreateReviewRequest {
            event: SubmitEvent::Comment,
            commit_id: "mid999",
            base_commit_id: None,
            body: "summary",
            comments: &comments,
        };
        let err = backend.create_review(&pr_details(), request).unwrap_err();
        assert!(!matches!(err, TuicrError::PartialSubmit { .. }), "{err:?}");
        let calls = shared.0.calls.lock().unwrap();
        assert!(calls.is_empty(), "{calls:?}");
    }

    /// Run one inline comment through `create_review` with a subset base.
    fn review_with_base(
        iterations: Option<&str>,
        base: Option<&str>,
        mut comment: InlineComment,
        path: &str,
    ) -> (Result<GhCreateReviewResponse>, SharedHttp) {
        let shared = match iterations {
            Some(it) => SharedHttp::with_iterations(vec![r#"{"id": 1}"#.to_string()], it),
            None => SharedHttp::new(vec![r#"{"id": 1}"#.to_string()]),
        };
        let backend =
            AzureDevOpsBackend::with_transport(Some(azure_repo()), Box::new(shared.clone()));
        comment.path = PathBuf::from(path);
        let comments = [comment];
        let request = CreateReviewRequest {
            event: SubmitEvent::Comment,
            commit_id: "head111",
            base_commit_id: base,
            body: "summary",
            comments: &comments,
        };
        let result = backend.create_review(&pr_details(), request);
        (result, shared)
    }

    #[test]
    fn create_review_anchors_a_subset_left_comment_to_the_base_iteration() {
        let (result, shared) =
            review_with_base(None, Some("old000"), inline(3, GhSide::Left), "src/lib.rs");
        result.unwrap();
        let calls = shared.0.calls.lock().unwrap();
        let ctx = &body_json(&calls[1])["pullRequestThreadContext"];
        assert_eq!(ctx["iterationContext"]["firstComparingIteration"], 2);
        assert_eq!(ctx["iterationContext"]["secondComparingIteration"], 4);
        let lookups = shared.0.lookups.lock().unwrap();
        assert!(
            lookups[1].contains("/iterations/4/changes?$compareTo=2&"),
            "{lookups:?}"
        );
    }

    #[test]
    fn create_review_ignores_a_later_iteration_with_the_base_commit() {
        // `head111` is iterations 3 and 4; only 3 precedes the reviewed 4.
        let (result, shared) =
            review_with_base(None, Some("head111"), inline(3, GhSide::Left), "src/lib.rs");
        result.unwrap();
        let calls = shared.0.calls.lock().unwrap();
        let ctx = &body_json(&calls[1])["pullRequestThreadContext"];
        assert_eq!(ctx["iterationContext"]["firstComparingIteration"], 3);
    }

    #[test]
    fn create_review_uses_the_common_base_for_a_subset_based_on_it() {
        let (result, shared) =
            review_with_base(None, Some("base000"), inline(3, GhSide::Left), "src/lib.rs");
        result.unwrap();
        let calls = shared.0.calls.lock().unwrap();
        let ctx = &body_json(&calls[1])["pullRequestThreadContext"];
        assert_eq!(ctx["iterationContext"]["firstComparingIteration"], 4);
        let lookups = shared.0.lookups.lock().unwrap();
        assert!(lookups[1].contains("$compareTo=0&"), "{lookups:?}");
    }

    #[test]
    fn create_review_rejects_a_subset_left_comment_without_a_base_iteration_before_any_post() {
        let (result, shared) =
            review_with_base(None, Some("mid999"), inline(3, GhSide::Left), "src/lib.rs");
        let err = result.unwrap_err();
        assert!(err.to_string().contains("old side"), "{err}");
        assert!(shared.0.calls.lock().unwrap().is_empty());
    }

    #[test]
    fn create_review_rejects_a_range_starting_on_the_left_before_any_post() {
        let mut comment = inline(3, GhSide::Right);
        comment.start_line = Some(1);
        comment.start_side = Some(GhSide::Left);
        let (result, shared) = review_with_base(None, Some("mid999"), comment, "src/lib.rs");
        let err = result.unwrap_err();
        assert!(err.to_string().contains("old side"), "{err}");
        assert!(shared.0.calls.lock().unwrap().is_empty());
    }

    #[test]
    fn create_review_anchors_a_subset_right_comment_without_a_base_iteration() {
        let (result, shared) =
            review_with_base(None, Some("mid999"), inline(3, GhSide::Right), "src/lib.rs");
        result.unwrap();
        let calls = shared.0.calls.lock().unwrap();
        let ctx = &body_json(&calls[1])["pullRequestThreadContext"];
        assert_eq!(ctx["iterationContext"]["firstComparingIteration"], 4);
    }

    #[test]
    fn create_review_posts_without_a_context_when_the_pr_has_no_iterations() {
        let (result, shared) = review_with_base(
            Some(r#"{"value":[],"count":0}"#),
            None,
            inline(3, GhSide::Right),
            "src/lib.rs",
        );
        result.unwrap();
        let calls = shared.0.calls.lock().unwrap();
        assert_eq!(calls.len(), 2);
        assert!(
            body_json(&calls[1])
                .get("pullRequestThreadContext")
                .is_none()
        );
        assert_eq!(shared.0.lookups.lock().unwrap().len(), 1);
    }

    #[test]
    fn create_review_accepts_a_path_that_already_has_a_leading_slash() {
        let (result, shared) =
            review_with_base(None, None, inline(3, GhSide::Right), "/src/lib.rs");
        result.unwrap();
        let calls = shared.0.calls.lock().unwrap();
        assert_eq!(
            body_json(&calls[1])["threadContext"]["filePath"],
            "/src/lib.rs"
        );
        assert_eq!(
            body_json(&calls[1])["pullRequestThreadContext"]["changeTrackingId"],
            7
        );
    }

    #[test]
    fn create_review_posts_inline_thread_with_right_context() {
        let shared = SharedHttp::new(vec![r#"{"id": 555}"#.to_string()]);
        let backend =
            AzureDevOpsBackend::with_transport(Some(azure_repo()), Box::new(shared.clone()));
        let request = CreateReviewRequest {
            event: SubmitEvent::Comment,
            commit_id: "head111",
            base_commit_id: None,
            body: "",
            comments: &[inline(10, GhSide::Right)],
        };
        let resp = backend.create_review(&pr_details(), request).unwrap();
        assert_eq!(resp.id, 555);
        assert_eq!(resp.state, "COMMENTED");

        let calls = shared.0.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].0, "POST");
        assert!(calls[0].1.contains("/pullRequests/42/threads"));
        assert!(calls[0].1.contains("api-version="));
        let body = body_json(&calls[0]);
        assert_eq!(body["threadContext"]["filePath"], "/src/lib.rs");
        assert_eq!(body["threadContext"]["rightFileStart"]["line"], 10);
        assert_eq!(body["threadContext"]["rightFileEnd"]["line"], 10);
        assert_eq!(body["comments"][0]["content"], "please fix");
        assert_eq!(body["status"], "active");
    }

    #[test]
    fn create_review_left_side_uses_left_context() {
        let shared = SharedHttp::new(vec![r#"{"id": 1}"#.to_string()]);
        let backend =
            AzureDevOpsBackend::with_transport(Some(azure_repo()), Box::new(shared.clone()));
        let request = CreateReviewRequest {
            event: SubmitEvent::Comment,
            commit_id: "head111",
            base_commit_id: None,
            body: "",
            comments: &[inline(4, GhSide::Left)],
        };
        backend.create_review(&pr_details(), request).unwrap();
        let calls = shared.0.calls.lock().unwrap();
        let body = body_json(&calls[0]);
        assert_eq!(body["threadContext"]["leftFileStart"]["line"], 4);
        assert!(body["threadContext"].get("rightFileStart").is_none());
    }

    #[test]
    fn create_review_approve_casts_positive_vote() {
        // Responses: connectionData GET → vote PUT.
        let shared = SharedHttp::new(vec![
            r#"{"authenticatedUser": {"id": "user-guid"}}"#.to_string(),
            r#"{}"#.to_string(),
        ]);
        let backend =
            AzureDevOpsBackend::with_transport(Some(azure_repo()), Box::new(shared.clone()));
        let request = CreateReviewRequest {
            event: SubmitEvent::Approve,
            commit_id: "head111",
            base_commit_id: None,
            body: "",
            comments: &[],
        };
        let resp = backend.create_review(&pr_details(), request).unwrap();
        assert_eq!(resp.state, "APPROVED");

        let calls = shared.0.calls.lock().unwrap();
        let put = calls
            .iter()
            .find(|c| c.0 == "PUT")
            .expect("a PUT call for the vote");
        assert!(put.1.contains("/reviewers/user-guid"));
        assert_eq!(body_json(put)["vote"], 10);
    }

    #[test]
    fn backend_is_send_and_sync() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<AzureDevOpsBackend>();
    }

    #[test]
    fn get_pull_request_maps_active_pr() {
        let shared = SharedHttp::new(vec![
            r#"{"pullRequestId":42,"title":"t","status":"active","sourceRefName":"refs/heads/feature","targetRefName":"refs/heads/main","lastMergeSourceCommit":{"commitId":"head111"},"lastMergeTargetCommit":{"commitId":"base000"}}"#.to_string(),
        ]);
        let backend =
            AzureDevOpsBackend::with_transport(Some(azure_repo()), Box::new(shared.clone()));
        let details = backend
            .get_pull_request(PullRequestTarget::number(42, "42"))
            .unwrap();
        assert_eq!(details.head_sha, "head111");
        assert_eq!(details.base_sha, "base000");
        assert_eq!(details.state, "OPEN");
        let calls = shared.0.calls.lock().unwrap();
        assert_eq!(calls[0].0, "GET");
        assert!(calls[0].1.contains("/pullRequests/42?api-version="));
    }

    #[test]
    fn resolve_diff_base_sha_returns_local_merge_base_not_the_target_branch_tip() {
        use std::ffi::OsStr;
        fn git(root: &std::path::Path, args: &[&str]) -> String {
            crate::process::run_command_output(
                "git",
                Some(root),
                args.iter().map(|a| OsStr::new(*a)),
            )
            .unwrap_or_else(|e| panic!("git {args:?} failed: {e:?}"))
            .trim()
            .to_string()
        }
        fn commit(root: &std::path::Path, name: &str) -> String {
            std::fs::write(root.join(name), name).unwrap();
            git(root, &["add", "."]);
            git(root, &["commit", "-m", name, "--no-gpg-sign"]);
            git(root, &["rev-parse", "HEAD"])
        }

        // given — the PR target branch has advanced past the branch point,
        // which is what makes lastMergeTargetCommit the wrong old-side rev.
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        init_repo(root);
        let fork_point = commit(root, "a");
        let pr_head = commit(root, "b");
        git(root, &["checkout", "--quiet", &fork_point]);
        let target_tip = commit(root, "c");
        assert_ne!(target_tip, fork_point);

        let shared = SharedHttp::new(vec![
            r#"{"pullRequestId":42,"title":"t","status":"active","sourceRefName":"refs/heads/feature","targetRefName":"refs/heads/main"}"#.to_string(),
        ]);
        let backend = AzureDevOpsBackend::with_transport(Some(azure_repo()), Box::new(shared))
            .with_local_checkout(Some(root.to_path_buf()));
        let mut details = backend
            .get_pull_request(PullRequestTarget::number(42, "42"))
            .unwrap();
        details.base_sha = target_tip;
        details.head_sha = pr_head;

        // when / then — the three-dot base, resolved without an API call.
        assert_eq!(
            backend.resolve_diff_base_sha(&details).as_deref(),
            Some(fork_point.as_str())
        );
    }

    #[test]
    fn resolve_diff_base_sha_is_none_without_a_local_checkout() {
        let shared = SharedHttp::new(vec![
            r#"{"pullRequestId":42,"title":"t","status":"active","lastMergeSourceCommit":{"commitId":"head111"},"lastMergeTargetCommit":{"commitId":"base000"}}"#.to_string(),
        ]);
        let backend = AzureDevOpsBackend::with_transport(Some(azure_repo()), Box::new(shared));
        let details = backend
            .get_pull_request(PullRequestTarget::number(42, "42"))
            .unwrap();
        // Best-effort: no checkout means base_sha stays as reported.
        assert_eq!(backend.resolve_diff_base_sha(&details), None);
    }

    #[test]
    fn list_open_scope_has_no_reviewer_filter() {
        let shared = SharedHttp::new(vec![
            r#"{"count":1,"value":[{"pullRequestId":1,"title":"t","status":"active"}]}"#
                .to_string(),
        ]);
        let backend =
            AzureDevOpsBackend::with_transport(Some(azure_repo()), Box::new(shared.clone()));
        let query = PullRequestListQuery::first_page_with_scope(
            azure_repo(),
            30,
            PullRequestListScope::Open,
        );
        backend.list_pull_requests(query).unwrap();
        let calls = shared.0.calls.lock().unwrap();
        // Open scope: a single list call, no connectionData lookup, no filter.
        assert_eq!(calls.len(), 1);
        assert!(
            calls[0]
                .1
                .contains("/pullRequests?searchCriteria.status=active")
        );
        assert!(!calls[0].1.contains("reviewerId"));
    }

    #[test]
    fn list_requested_scope_filters_by_reviewer_and_calls_connectiondata_unversioned() {
        let shared = SharedHttp::new(vec![
            r#"{"authenticatedUser":{"id":"user-guid"}}"#.to_string(),
            r#"{"count":1,"value":[{"pullRequestId":1433,"title":"t","status":"active"}]}"#
                .to_string(),
        ]);
        let backend =
            AzureDevOpsBackend::with_transport(Some(azure_repo()), Box::new(shared.clone()));
        let query = PullRequestListQuery::first_page_with_scope(
            azure_repo(),
            30,
            PullRequestListScope::ReviewRequested,
        );
        let page = backend.list_pull_requests(query).unwrap();
        assert_eq!(page.pull_requests.len(), 1);

        let calls = shared.0.calls.lock().unwrap();
        let conn = calls
            .iter()
            .find(|c| c.1.contains("/_apis/connectionData"))
            .expect("connectionData lookup");
        assert!(
            !conn.1.contains("api-version"),
            "connectionData must be version-less, got: {}",
            conn.1
        );
        let list = calls
            .iter()
            .find(|c| c.1.contains("/pullRequests?"))
            .expect("list call");
        assert!(
            list.1.contains("searchCriteria.reviewerId=user-guid"),
            "expected reviewer filter, got: {}",
            list.1
        );
    }

    #[cfg(unix)]
    #[test]
    fn should_keep_unix_backslashes_in_fetch_and_submit_paths() {
        // given
        let shared = SharedHttp::new(vec!["text".to_string(), r#"{"id": 1}"#.to_string()]);
        let backend =
            AzureDevOpsBackend::with_transport(Some(azure_repo()), Box::new(shared.clone()));
        let mut comment = inline(1, GhSide::Right);
        comment.path = PathBuf::from("src/a\\b.rs");
        let request = ForgeFileLinesRequest {
            repository: azure_repo(),
            base_sha: "base000".to_string(),
            head_sha: "head111".to_string(),
            path: PathBuf::from("src/a\\b.rs"),
            status: crate::model::FileStatus::Modified,
            side: crate::forge::traits::ForgeFileSide::Head,
            start_line: 0,
            end_line: 0,
        };
        // when
        backend.fetch_file_content(request).unwrap();
        backend
            .create_review(
                &pr_details(),
                CreateReviewRequest {
                    event: SubmitEvent::Comment,
                    commit_id: "head111",
                    base_commit_id: None,
                    body: "",
                    comments: &[comment],
                },
            )
            .unwrap();
        // then
        let calls = shared.0.calls.lock().unwrap();
        assert!(calls[0].1.contains("a\\b.rs"), "fetch: {}", calls[0].1);
        assert_eq!(
            body_json(&calls[1])["threadContext"]["filePath"],
            "/src/a\\b.rs"
        );
        assert_eq!(
            body_json(&calls[1])["pullRequestThreadContext"]["changeTrackingId"],
            9
        );
    }

    #[test]
    fn create_review_reports_posted_threads_when_a_later_post_fails() {
        // given — the second thread POST fails
        let http = RecordingHttp {
            calls: Mutex::new(Vec::new()),
            lookups: Mutex::new(Vec::new()),
            iterations: ITERATIONS.to_string(),
            responses: Mutex::new(vec![
                Ok(r#"{"id": 1}"#.to_string()),
                Err(AzHttpError::Failed {
                    status: Some(500),
                    body: "boom".to_string(),
                }),
            ]),
            continuation_tokens: Mutex::new(Vec::new()),
        };
        let backend = AzureDevOpsBackend::with_transport(Some(azure_repo()), Box::new(http));
        let mut second = inline(11, GhSide::Right);
        second.comment_id = "c2".to_string();
        let comments = [inline(10, GhSide::Right), second];
        let request = CreateReviewRequest {
            event: SubmitEvent::Comment,
            commit_id: "head111",
            base_commit_id: None,
            body: "",
            comments: &comments,
        };
        // when
        let err = backend.create_review(&pr_details(), request).unwrap_err();
        // then — the first thread is reported as posted
        match err {
            TuicrError::PartialSubmit { receipts, .. } => {
                assert_eq!(receipts.comment_ids, vec!["c1".to_string()]);
                assert!(!receipts.body_posted);
            }
            other => panic!("expected PartialSubmit, got {other:?}"),
        }
    }

    #[test]
    fn create_review_reports_the_body_as_posted_when_a_comment_fails() {
        // given the body thread posts, then the first inline thread fails
        let http = RecordingHttp {
            calls: Mutex::new(Vec::new()),
            lookups: Mutex::new(Vec::new()),
            iterations: ITERATIONS.to_string(),
            responses: Mutex::new(vec![
                Ok(r#"{"id": 1}"#.to_string()),
                Err(AzHttpError::Failed {
                    status: Some(500),
                    body: "boom".to_string(),
                }),
            ]),
            continuation_tokens: Mutex::new(Vec::new()),
        };
        let backend = AzureDevOpsBackend::with_transport(Some(azure_repo()), Box::new(http));
        let comments = [inline(10, GhSide::Right)];
        let request = CreateReviewRequest {
            event: SubmitEvent::Comment,
            commit_id: "head111",
            base_commit_id: None,
            body: "summary",
            comments: &comments,
        };
        // when
        let err = backend.create_review(&pr_details(), request).unwrap_err();
        // then
        match err {
            TuicrError::PartialSubmit { receipts, .. } => {
                assert!(receipts.body_posted);
                assert!(receipts.comment_ids.is_empty());
            }
            other => panic!("expected PartialSubmit, got {other:?}"),
        }
    }

    #[test]
    fn create_review_resolves_the_voter_before_posting_any_thread() {
        // given the identity lookup fails
        let shared = SharedHttp(std::sync::Arc::new(RecordingHttp {
            calls: Mutex::new(Vec::new()),
            lookups: Mutex::new(Vec::new()),
            iterations: ITERATIONS.to_string(),
            responses: Mutex::new(vec![Err(AzHttpError::Failed {
                status: Some(500),
                body: "boom".to_string(),
            })]),
            continuation_tokens: Mutex::new(Vec::new()),
        }));
        let backend =
            AzureDevOpsBackend::with_transport(Some(azure_repo()), Box::new(shared.clone()));
        let comments = [inline(10, GhSide::Right)];
        let request = CreateReviewRequest {
            event: SubmitEvent::Approve,
            commit_id: "head111",
            base_commit_id: None,
            body: "summary",
            comments: &comments,
        };
        // when
        let err = backend.create_review(&pr_details(), request).unwrap_err();
        // then nothing was posted and the error is not a partial submit
        assert!(!matches!(err, TuicrError::PartialSubmit { .. }), "{err:?}");
        let calls = shared.0.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert!(calls[0].1.contains("connectionData"));
    }

    // ---- set_draft_state ----

    fn set_draft_with(
        draft: bool,
        response_is_draft: bool,
    ) -> (Result<Option<String>>, SharedHttp) {
        let shared = SharedHttp::new(vec![
            json!({ "pullRequestId": 42, "isDraft": response_is_draft }).to_string(),
        ]);
        let backend =
            AzureDevOpsBackend::with_transport(Some(azure_repo()), Box::new(shared.clone()));
        (backend.set_draft_state(&pr_details(), draft), shared)
    }

    #[test]
    fn should_patch_is_draft_false_when_marking_ready() {
        let (result, shared) = set_draft_with(false, false);
        result.unwrap();
        let calls = shared.0.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method, url, body) = &calls[0];
        assert_eq!(method, "PATCH");
        assert_eq!(
            url,
            "https://dev.azure.com/myorg/myproject/_apis/git/repositories/myrepo/pullRequests/42?api-version=7.1"
        );
        let body: serde_json::Value = serde_json::from_str(body.as_deref().unwrap()).unwrap();
        assert_eq!(body, json!({ "isDraft": false }));
    }

    #[test]
    fn should_patch_is_draft_true_when_converting_to_draft() {
        let (result, shared) = set_draft_with(true, true);
        result.unwrap();
        let calls = shared.0.calls.lock().unwrap();
        let body: serde_json::Value = serde_json::from_str(calls[0].2.as_deref().unwrap()).unwrap();
        assert_eq!(body, json!({ "isDraft": true }));
    }

    #[test]
    fn should_report_when_azure_leaves_the_draft_state_unchanged() {
        let (result, _) = set_draft_with(false, true);
        let err = result.unwrap_err();
        assert!(err.to_string().contains("did not change"), "{err}");
    }

    fn set_draft_failing_with(error: AzHttpError) -> TuicrError {
        struct Failing(AzHttpError);
        impl AzHttp for Failing {
            fn request(&self, _: &str, _: &str, _: Option<&str>) -> AzHttpResult<String> {
                Err(self.0.clone())
            }
        }
        let backend =
            AzureDevOpsBackend::with_transport(Some(azure_repo()), Box::new(Failing(error)));
        backend.set_draft_state(&pr_details(), false).unwrap_err()
    }

    #[test]
    fn should_report_missing_permission_when_azure_forbids_the_draft_change() {
        let err = set_draft_failing_with(AzHttpError::Forbidden("TF401027".to_string()));
        assert!(err.to_string().contains("you lack permission"), "{err}");
    }

    #[test]
    fn should_blame_credentials_when_azure_rejects_the_draft_change_as_unauthorized() {
        let err = set_draft_failing_with(AzHttpError::Auth("Unauthorized".to_string()));
        let msg = err.to_string();
        assert!(!msg.contains("lack permission"), "{msg}");
        assert!(msg.contains("PAT"), "{msg}");
    }

    #[test]
    fn should_classify_a_forbidden_az_cli_failure_apart_from_auth() {
        let error = CommandOutputError {
            kind: CommandOutputErrorKind::Unsuccessful,
            status: Some(1),
            stderr:
                "ERROR: Forbidden(TF401027: You need the Git 'PullRequestContribute' permission)"
                    .to_string(),
        };
        assert!(matches!(
            AzHttpError::from(error),
            AzHttpError::Forbidden(_)
        ));
    }
}
