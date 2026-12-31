//! Gerrit backend: `ForgeBackend` over the Gerrit REST API.
//!
//! Unlike the other forges, Gerrit ships no companion CLI, so there is nothing
//! to shell out to. The transport is HTTPS via [`ureq`], with the same
//! mockable-runner shape the other backends use ([`GerritHttp`]) so the
//! `ForgeBackend` impl is testable without a server.
//!
//! Auth is Gerrit's HTTP password (Settings → HTTP Credentials), sent as HTTP
//! Basic. Authenticated calls go through Gerrit's `/a/` prefix; without
//! credentials the backend still reads public changes anonymously, but
//! submitting a review needs them.
//!
//! Diffs come from a local clone (`git diff <base>..<head>` after fetching the
//! change's patch-set ref) rather than from `/revisions/{id}/patch`. Gerrit's
//! file list is keyed and sorted by path while its patch output is ordered by
//! git's rename-aware diff queue, so the two cannot be paired positionally the
//! way `pair_metadata_with_patch` requires — and `git diff --raw` gives us
//! authoritative metadata for free. Azure DevOps takes the same local-clone
//! route for the same reason.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde_json::{Map, Value, json};

use crate::error::{Result, TuicrError};
use crate::forge::local_git::{commit_present, read_blob};
use crate::forge::remote_comments::{RemoteReviewSummary, RemoteReviewThread};
use crate::forge::remote_url::{parse_scp_like_remote, strip_scheme, trim_detail};
use crate::forge::submit::{GhSide, InlineComment, SubmitEvent};
use crate::forge::traits::{
    CreateReviewRequest, ForgeBackend, ForgeFileLinesRequest, ForgeKind, ForgeRepository,
    GhCreateReviewResponse, PagedPullRequests, PullRequestCommit, PullRequestDetails,
    PullRequestListQuery, PullRequestListScope, PullRequestTarget, single_branch_match,
};
use crate::forge::{forge_path, percent_encode_component};
use crate::model::FilePatch;
use crate::process::run_command_output;
use crate::vcs::git::raw::run_git_diff;

use super::models::{
    EMPTY_TREE_SHA, GerritChange, GerritComment, PATCHSET_LEVEL, mark_drafts,
    summaries_from_drafts, threads_from_comment_map,
};

/// Gerrit's canonical SSH port. A remote on this port is a Gerrit remote, full
/// stop — it is the strongest signal available for self-hosted instances.
const GERRIT_SSH_PORT: &str = "29418";
/// Base URL of the Gerrit server, e.g. `https://review.example.com/gerrit`.
/// Set it when the hostname does not contain "gerrit", when the web host
/// differs from the git remote's host, or when Gerrit is served under a path
/// prefix or a non-default port. When set it overrides the host inferred from
/// the remote — see [`web_base`].
const URL_ENV_VAR: &str = "GERRIT_URL";
/// Gerrit account name for HTTP Basic auth.
const USER_ENV_VAR: &str = "GERRIT_USERNAME";
/// Gerrit HTTP password (Settings → HTTP Credentials), not the account
/// password.
const PASSWORD_ENV_VAR: &str = "GERRIT_PASSWORD";
/// Label a review vote is cast on. `Code-Review` is Gerrit's out-of-the-box
/// review label and is present on every default install.
const REVIEW_LABEL: &str = "Code-Review";
/// How much of a server error body to keep, in characters. Long enough for a
/// real Gerrit message, short enough not to flood the status line.
/// Gerrit prefixes every JSON response with this XSSI guard.
const MAGIC_PREFIX: &str = ")]}'";

// ---------- Transport ----------

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GerritHttpError {
    /// 401 — missing or rejected credentials.
    Auth(String),
    /// 403 — signed in, but not allowed to do this.
    Forbidden(String),
    /// Any other non-2xx status or transport error.
    Failed { status: Option<u16>, body: String },
}

pub type GerritHttpResult<T> = std::result::Result<T, GerritHttpError>;

/// HTTP transport for the Gerrit REST API. Returns the raw 2xx response body,
/// XSSI prefix included — stripping is the caller's job so non-JSON endpoints
/// (file content) pass through untouched.
pub trait GerritHttp: Send + Sync {
    fn request(&self, method: &str, url: &str, body: Option<&str>) -> GerritHttpResult<String>;
    /// The signed-in username, which Gerrit leaves off the caller's drafts.
    fn username(&self) -> Option<&str>;
    /// Whether this transport carries credentials. Drives the `/a/` prefix and
    /// gates the queries that only mean something for a logged-in user.
    fn is_authenticated(&self) -> bool {
        self.username().is_some()
    }
}

/// Direct REST transport, optionally with HTTP Basic credentials.
pub struct HttpsGerrit {
    auth_header: Option<String>,
    username: Option<String>,
    agent: ureq::Agent,
}

impl HttpsGerrit {
    pub fn new(credentials: Option<(String, String)>) -> Self {
        let username = credentials.as_ref().map(|(user, _)| user.clone());
        let auth_header = credentials.map(|(user, password)| {
            format!("Basic {}", BASE64.encode(format!("{user}:{password}")))
        });
        let config = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(30)))
            .http_status_as_error(false)
            .tls_config(crate::forge::platform_tls_config())
            .build();
        Self {
            auth_header,
            username,
            agent: config.into(),
        }
    }

    /// Refuse to put the HTTP Basic header on a plaintext request.
    ///
    /// A Gerrit HTTP password is a long-lived credential that also authorizes
    /// `git push`, and Basic auth hands it to anything on the path in a
    /// trivially reversible encoding. There is no opt-out: a flag to send it
    /// anyway would be a flag to leak it, and the cases that would reach for
    /// one — a lab instance, a local container — are better served by a
    /// tunnel, or by reading anonymously.
    ///
    /// This only ever fires on a `GERRIT_URL` written as `http://`, since
    /// every other route to a base URL is normalized onto HTTPS. Anonymous
    /// plaintext reads stay allowed: there is no credential to leak.
    fn reject_plaintext_credentials(&self, url: &str) -> GerritHttpResult<()> {
        if self.auth_header.is_none() || !url.starts_with("http://") {
            return Ok(());
        }
        Err(GerritHttpError::Failed {
            status: None,
            body: format!(
                "refusing to send {USER_ENV_VAR}/{PASSWORD_ENV_VAR} over plaintext HTTP to \
                 {url} — a Gerrit HTTP password sent as Basic auth is readable by anything on \
                 the path, and it authorizes `git push` too. Point {URL_ENV_VAR} at an https:// \
                 URL, or unset {USER_ENV_VAR}/{PASSWORD_ENV_VAR} to read anonymously."
            ),
        })
    }

    /// Attach HTTP Basic credentials, when there are any. Gerrit reads public
    /// changes anonymously, so an unauthenticated request is not an error.
    fn authorized<B>(&self, builder: ureq::RequestBuilder<B>) -> ureq::RequestBuilder<B> {
        match self.auth_header.as_deref() {
            Some(auth) => builder.header("Authorization", auth),
            None => builder,
        }
    }
}

impl GerritHttp for HttpsGerrit {
    fn username(&self) -> Option<&str> {
        self.username.as_deref()
    }

    fn request(&self, method: &str, url: &str, body: Option<&str>) -> GerritHttpResult<String> {
        self.reject_plaintext_credentials(url)?;
        // `ureq` gives with-body and without-body builders different types, so
        // the body-carrying methods share one arm and GET gets its own.
        let result = match method.to_ascii_uppercase().as_str() {
            "GET" => self.authorized(self.agent.get(url)).call(),
            "DELETE" => self.authorized(self.agent.delete(url)).call(),
            verb @ ("POST" | "PUT") => {
                let builder = match verb {
                    "POST" => self.agent.post(url),
                    _ => self.agent.put(url),
                };
                self.authorized(builder)
                    .header("Content-Type", "application/json")
                    .send(body.unwrap_or(""))
            }
            other => {
                return Err(GerritHttpError::Failed {
                    status: None,
                    body: format!("unsupported HTTP method {other}"),
                });
            }
        };

        let response = result.map_err(|err| GerritHttpError::Failed {
            status: None,
            body: err.to_string(),
        })?;
        let status = response.status().as_u16();
        let text =
            response
                .into_body()
                .read_to_string()
                .map_err(|err| GerritHttpError::Failed {
                    status: Some(status),
                    body: err.to_string(),
                })?;

        if (200..300).contains(&status) {
            Ok(text)
        } else if status == 401 {
            Err(GerritHttpError::Auth(text))
        } else if status == 403 {
            Err(GerritHttpError::Forbidden(text))
        } else {
            Err(GerritHttpError::Failed {
                status: Some(status),
                body: text,
            })
        }
    }
}

/// Credentials from the environment, when both halves are set.
fn credentials_from_env() -> Option<(String, String)> {
    let user = non_empty_env(USER_ENV_VAR)?;
    let password = non_empty_env(PASSWORD_ENV_VAR)?;
    Some((user, password))
}

fn non_empty_env(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

/// Strip Gerrit's XSSI guard (`)]}'`) from a JSON response body.
fn strip_magic_prefix(body: &str) -> &str {
    body.strip_prefix(MAGIC_PREFIX)
        .map(|rest| rest.trim_start_matches(['\n', '\r']))
        .unwrap_or(body)
}

// ---------- Coordinate helpers ----------

/// Reverse [`ForgeRepository::gerrit`]'s packing back into a project path.
///
/// `owner` holds the project's parent path, or the host when the project is a
/// single segment (an empty owner would break PR slugs).
pub fn gerrit_project(repo: &ForgeRepository) -> String {
    if repo.owner == repo.host || repo.owner.is_empty() {
        repo.name.clone()
    } else {
        format!("{}/{}", repo.owner, repo.name)
    }
}

/// The configured `GERRIT_URL`, normalized to something an HTTP client will
/// accept: no trailing slash, and always an explicit `http(s)` scheme.
///
/// An `http(s)` URL is kept exactly as written — it may carry a port and a
/// path prefix that matter. Anything else is a bare host or an SSH URL pasted
/// out of `git remote -v`; those are normalized onto HTTPS, because the REST
/// API never speaks SSH and a schemeless value is rejected outright (`http:
/// invalid format`). Userinfo is dropped there, and so is a `29418` port —
/// that is Gerrit's *SSH* port and means nothing over HTTPS. Any other port is
/// kept: someone who writes `review.internal:8443` meant that port, and
/// silently discarding it would be worse than the schemeless case this
/// normalization exists to fix.
fn configured_base_url() -> Option<String> {
    let raw = non_empty_env(URL_ENV_VAR)?;
    let trimmed = raw.trim_end_matches('/');
    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        return Some(trimmed.to_string());
    }
    let rest = strip_scheme_and_userinfo(trimmed);
    let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
    let authority = match authority.rsplit_once(':') {
        Some((host, GERRIT_SSH_PORT)) => host,
        _ => authority,
    };
    if authority.is_empty() {
        return None;
    }
    let path = path.trim_matches('/');
    if path.is_empty() {
        Some(format!("https://{authority}"))
    } else {
        Some(format!("https://{authority}/{path}"))
    }
}

/// Hostname of `GERRIT_URL`, when set.
fn configured_host() -> Option<String> {
    let url = configured_base_url()?;
    let authority = strip_scheme_and_userinfo(&url).split('/').next()?;
    Some(split_host_port(authority).0.to_ascii_lowercase())
}

/// The path prefix `GERRIT_URL` carries, when Gerrit is served under a
/// subdirectory (`https://review.internal/gerrit` → `gerrit`).
fn configured_path_prefix() -> Option<String> {
    let base = configured_base_url()?;
    let (_, prefix) = strip_scheme_and_userinfo(&base).split_once('/')?;
    let prefix = prefix.trim_matches('/');
    (!prefix.is_empty()).then(|| prefix.to_string())
}

/// The server root every REST and web URL hangs off.
///
/// `GERRIT_URL` wins whenever it is set. It is the override for deployments a
/// git remote cannot describe: a Gerrit whose web host differs from the SSH
/// gateway in the remote (`ssh://gerrit-ssh.corp.com:29418/proj` served at
/// `https://review.corp.com`), a non-default port, or a path prefix. Requiring
/// it to *match* `repo.host` — as this first did — made exactly the split-host
/// case it exists for silently unfixable.
///
/// Otherwise the remote's own host is assumed to serve Gerrit over HTTPS at
/// `/`, which is the stock layout and needs no configuration.
///
/// The variable is process-global, so it names *one* server. Reviewing on two
/// Gerrits means scoping it per checkout (direnv, a shell wrapper) or leaving
/// it unset where the hostnames already carry the signal.
fn web_base(repo: &ForgeRepository) -> String {
    configured_base_url().unwrap_or_else(|| format!("https://{}", repo.host))
}

/// A project-less legacy target can use a configured checkout only when its
/// web authority matches the server in the link.
pub(crate) fn matches_legacy_change_repository(
    instance: &ForgeRepository,
    repo: &ForgeRepository,
) -> bool {
    if repo.kind != ForgeKind::Gerrit || repo.name.is_empty() {
        return false;
    }
    let base = web_base(repo);
    let authority = strip_scheme_and_userinfo(&base)
        .split('/')
        .next()
        .unwrap_or_default();
    crate::slug::normalized_host(authority) == crate::slug::normalized_host(&instance.host)
}

// ---------- Backend ----------

pub struct GerritBackend {
    default_repository: Option<ForgeRepository>,
    http: Box<dyn GerritHttp>,
    local_checkout: Option<PathBuf>,
}

impl GerritBackend {
    /// Build a backend, reading HTTP credentials from the environment.
    pub fn new(default_repository: Option<ForgeRepository>) -> Self {
        Self {
            default_repository,
            http: Box::new(HttpsGerrit::new(credentials_from_env())),
            local_checkout: None,
        }
    }

    /// Build a backend with an explicit transport (used in tests).
    pub fn with_transport(
        default_repository: Option<ForgeRepository>,
        http: Box<dyn GerritHttp>,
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
        if let Some(instance) = target
            .repository
            .as_ref()
            .filter(|repo| repo.name.is_empty())
        {
            return self.default_repository.as_ref()
                .filter(|repo| matches_legacy_change_repository(instance, repo))
                .cloned()
                .ok_or_else(|| TuicrError::Forge(
                    "This legacy Gerrit link needs a matching Gerrit checkout or a full change URL that includes the project."
                        .to_string(),
                ));
        }
        target
            .repository
            .clone()
            .or_else(|| self.default_repository.clone())
            .ok_or_else(|| {
                TuicrError::Forge(format!(
                    "Gerrit change target `{}` does not include a project",
                    target.original
                ))
            })
    }

    /// Build an API URL. `path` starts with `/` and is appended to the server
    /// root, behind `/a` when the transport carries credentials.
    fn url(&self, repo: &ForgeRepository, path: &str) -> String {
        let prefix = if self.http.is_authenticated() {
            "/a"
        } else {
            ""
        };
        format!("{}{prefix}{path}", web_base(repo))
    }

    fn get(&self, repo: &ForgeRepository, path: &str) -> Result<String> {
        self.http
            .request("GET", &self.url(repo, path), None)
            .map_err(|err| map_http_error(err, &web_base(repo)))
    }

    fn get_json<T: serde::de::DeserializeOwned>(
        &self,
        repo: &ForgeRepository,
        path: &str,
    ) -> Result<T> {
        let output = self.get(repo, path)?;
        Ok(serde_json::from_str(strip_magic_prefix(&output))?)
    }

    fn send(&self, repo: &ForgeRepository, method: &str, path: &str, body: &str) -> Result<String> {
        self.http
            .request(method, &self.url(repo, path), Some(body))
            .map_err(|err| map_http_error(err, &web_base(repo)))
    }

    /// Fetch one change with everything the detail view needs.
    fn fetch_change(&self, repo: &ForgeRepository, number: u64) -> Result<GerritChange> {
        self.get_json(
            repo,
            &format!("/changes/{number}/?o=CURRENT_REVISION&o=CURRENT_COMMIT&o=DETAILED_ACCOUNTS"),
        )
    }

    /// Ensure both ends of the change's diff exist in `root`, fetching the
    /// patch-set ref when they don't. Gerrit changes live under
    /// `refs/changes/*`, which a normal clone does not carry.
    fn ensure_revision_local(&self, root: &Path, pr: &PullRequestDetails) -> bool {
        if revision_present(root, pr) {
            return true;
        }
        let Some(remote) = remote_for_repository(root, &pr.repository) else {
            return false;
        };
        let Some(ref_name) = patch_set_ref(pr) else {
            return false;
        };
        // Bypass the remote's tracking refspecs and tag policy. The rebuilt
        // patch-set ref has no destination, so this only writes FETCH_HEAD.
        let _ = run_command_output(
            "git",
            Some(root),
            [
                "fetch",
                "--quiet",
                "--no-tags",
                "--refmap=",
                "--",
                remote.as_str(),
                ref_name.as_str(),
            ],
        );
        revision_present(root, pr)
    }

    /// File content at the request's revision: local blob first, REST fallback.
    fn file_content(&self, request: &ForgeFileLinesRequest) -> Result<String> {
        if let Some(content) = self
            .local_checkout
            .as_deref()
            .and_then(|root| read_blob(root, request.sha(), request.path.as_path()))
        {
            return Ok(content);
        }
        // The project/commit endpoint, not the change/revision one: a
        // `ForgeFileLinesRequest` carries SHAs but no change number, and this
        // shape addresses either side of the diff by its commit directly.
        let path = format!(
            "/projects/{}/commits/{}/files/{}/content",
            encode_path(&gerrit_project(&request.repository)),
            request.sha(),
            encode_path(&forge_path(&request.path)),
        );
        let encoded = self.get(&request.repository, &path)?;
        let bytes = BASE64.decode(encoded.trim()).map_err(|err| {
            TuicrError::Forge(format!("Gerrit returned unreadable content: {err}"))
        })?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }

    /// `git diff a..b` in the local clone, after making sure both commits are
    /// present.
    fn local_diff(&self, pr: &PullRequestDetails, a: &str, b: &str) -> Result<Vec<FilePatch>> {
        let root = self
            .local_checkout
            .as_deref()
            .ok_or_else(missing_checkout)?;
        if !self.ensure_revision_local(root, pr) {
            let mut message = format!(
                "Could not find {}..{} in the local checkout.",
                short(a),
                short(b)
            );
            if let Some(patch_set) = patch_set_ref(pr) {
                message.push_str(&format!(
                    " Fetch the change's patch set (`git fetch --no-tags --refmap= origin {patch_set}`) and retry."
                ));
            }
            return Err(TuicrError::Forge(message));
        }
        run_git_diff(root, &[format!("{a}..{b}").as_str()])
    }

    /// Post every inline comment, plus the review body, as *draft* comments.
    /// Gerrit drafts are per-comment rather than per-review, and the body has
    /// a home of its own: the `/PATCHSET_LEVEL` magic path.
    ///
    /// One `PUT` per comment, because that is all Gerrit offers: `Create
    /// Draft` takes a single `CommentInput`, and `ReviewInput`'s `drafts`
    /// field only decides what happens to drafts *already* stored. So the
    /// sequence is not atomic, and a failure part-way leaves the drafts before
    /// it on the server while tuicr keeps every comment locally. Nothing is
    /// lost — but a resubmit re-posts the ones that landed, so the error says
    /// how far it got rather than leaving the split state invisible. Drafts
    /// are private and deletable in Gerrit's web UI, which is what keeps this
    /// worth a message instead of a dedupe pass over the existing drafts.
    fn create_drafts(
        &self,
        pr: &PullRequestDetails,
        request: &CreateReviewRequest<'_>,
    ) -> Result<()> {
        let path = format!("/changes/{}/revisions/{}/drafts", pr.number, pr.head_sha);
        let review_body = (!request.body.is_empty())
            .then(|| json!({ "path": PATCHSET_LEVEL, "message": request.body }));
        let inline = request.comments.iter().map(|comment| {
            let mut payload = comment_input(comment);
            payload.insert("path".to_string(), json!(comment_path_key(comment)));
            Value::Object(payload)
        });
        let payloads: Vec<Value> = review_body.into_iter().chain(inline).collect();
        let total = payloads.len();
        for (stored, payload) in payloads.iter().enumerate() {
            self.send(
                &pr.repository,
                "PUT",
                &path,
                &serde_json::to_string(payload)?,
            )
            .map_err(|err| partial_draft_error(err, stored, total))?;
        }
        Ok(())
    }

    /// The caller's unpublished drafts, keyed by path like `/comments`, which
    /// returns published comments only. Anonymous readers have no drafts (the
    /// endpoint would answer 403), so they skip the request.
    fn fetch_drafts(
        &self,
        pr: &PullRequestDetails,
    ) -> Result<BTreeMap<String, Vec<GerritComment>>> {
        let Some(username) = self.http.username() else {
            return Ok(BTreeMap::new());
        };
        let mut drafts: BTreeMap<String, Vec<GerritComment>> =
            self.get_json(&pr.repository, &format!("/changes/{}/drafts", pr.number))?;
        mark_drafts(&mut drafts, username);
        Ok(drafts)
    }
}

impl ForgeBackend for GerritBackend {
    fn list_pull_requests(&self, query: PullRequestListQuery) -> Result<PagedPullRequests> {
        let page_size = query.page_size.max(1);
        let project = gerrit_project(&query.repository);
        let mut terms = format!("status:open+project:{}", encode_query_term(&project));
        // The attention set, not `reviewer:self`. `reviewer:self` matches every
        // open change you are a reviewer on, including the ones you already
        // voted on and handed back to the author — which is the opposite of
        // "needs my review". The attention set is Gerrit's own "it's your turn"
        // signal (what the dashboard's *Your Turn* section renders), so it is
        // the only query that makes this toggle mean anything here.
        //
        // `-owner:self` because the attention set also holds *your* changes
        // that a reviewer just replied to — your turn to answer as the author,
        // not to review. Needs Gerrit 3.3+, which introduced the attention set;
        // older servers reject the operator rather than silently mis-filtering.
        //
        // Both operators need a logged-in user, so an anonymous session falls
        // back to every open change rather than erroring.
        // `PersonallyRequested` is not in Gerrit's scope cycle.
        if matches!(
            query.scope,
            PullRequestListScope::ReviewRequested | PullRequestListScope::PersonallyRequested
        ) && self.http.is_authenticated()
        {
            terms.push_str("+attention:self+-owner:self");
        }
        // Fetch one extra to detect a further page, the same probe the Azure
        // backend uses. Gerrit's own `_more_changes` flag would also answer
        // this, but only by riding on the last element — an empty page carries
        // no element, and so no answer.
        let path = format!(
            "/changes/?q={terms}&n={}&S={}&o=CURRENT_REVISION&o=DETAILED_ACCOUNTS",
            page_size + 1,
            query.already_loaded,
        );
        let changes: Vec<GerritChange> = self.get_json(&query.repository, &path)?;
        let has_more = changes.len() > page_size;
        let base = web_base(&query.repository);
        let pull_requests = changes
            .into_iter()
            .take(page_size)
            .map(|change| change.into_summary(&query.repository, &base))
            .collect::<Vec<_>>();
        let total_loaded = query.already_loaded + pull_requests.len();
        Ok(PagedPullRequests {
            pull_requests,
            has_more,
            total_loaded,
        })
    }

    /// Gerrit ties a change to the `Change-Id` trailer of the commit, not to a
    /// branch name (`head_ref_name` is `refs/changes/..`), so the lookup reads
    /// the trailer from the checkout's `HEAD`.
    fn find_pull_request_for_branch(
        &self,
        repository: &ForgeRepository,
        branch: &str,
    ) -> Result<u64> {
        let root = self
            .local_checkout
            .as_deref()
            .ok_or_else(missing_checkout)?;
        let message =
            run_command_output("git", Some(root), ["log", "-1", "--format=%B"]).map_err(|err| {
                TuicrError::Forge(format!(
                    "Cannot read the HEAD commit: {}",
                    err.stderr.trim()
                ))
            })?;
        let change_id = change_id_from_message(&message).ok_or_else(|| {
            TuicrError::Forge(
                "The HEAD commit has no Change-Id trailer, so its Gerrit change cannot be \
                 found. Pass a target: tuicr pr <number>."
                    .to_string(),
            )
        })?;
        let project = gerrit_project(repository);
        let path = format!(
            "/changes/?q=change:{change_id}+project:{}+status:open&n=10",
            encode_query_term(&project)
        );
        let changes: Vec<GerritChange> = self.get_json(repository, &path)?;
        let numbers = changes.into_iter().map(|change| change.number).collect();
        single_branch_match(repository, branch, numbers)
    }

    fn get_pull_request(&self, target: PullRequestTarget) -> Result<PullRequestDetails> {
        let repository = self.resolve_repository(&target)?;
        let change = self.fetch_change(&repository, target.number)?;
        if target
            .repository
            .as_ref()
            .is_some_and(|repo| repo.name.is_empty())
            && change.project != gerrit_project(&repository)
        {
            return Err(TuicrError::Forge(
                "This legacy Gerrit link names a change in a different project. Use a full change URL that includes the project."
                    .to_string(),
            ));
        }
        let base = web_base(&repository);
        Ok(change.into_details(&repository, &base))
    }

    fn get_pull_request_diff(&self, pr: &PullRequestDetails) -> Result<Vec<FilePatch>> {
        // A Gerrit change is a single commit, so its diff is exactly
        // `parent..revision` — no merge-base walk needed.
        self.local_diff(pr, &pr.base_sha, &pr.head_sha)
    }

    fn get_pull_request_commit_range_diff(
        &self,
        pr: &PullRequestDetails,
        start_sha: &str,
        end_sha: &str,
    ) -> Result<Vec<FilePatch>> {
        self.local_diff(pr, start_sha, end_sha)
    }

    fn local_checkout_path(&self) -> Option<PathBuf> {
        self.local_checkout.clone()
    }

    fn fetch_file_content(&self, request: ForgeFileLinesRequest) -> Result<String> {
        self.file_content(&request)
    }

    fn line_count_batch_size(&self) -> usize {
        1
    }

    fn file_line_count(&self, request: ForgeFileLinesRequest) -> Result<u32> {
        let content = self.file_content(&request)?;
        Ok(content.lines().count() as u32)
    }

    fn list_review_threads(&self, pr: &PullRequestDetails) -> Result<Vec<RemoteReviewThread>> {
        // The change-level endpoint returns every published comment across all
        // patch sets, so threads from earlier patch sets still render (marked
        // outdated) instead of disappearing on the next push.
        let mut comments: BTreeMap<String, Vec<GerritComment>> =
            self.get_json(&pr.repository, &format!("/changes/{}/comments", pr.number))?;
        // Merged in before threading, so a draft reply joins the published
        // thread it answers rather than opening one of its own.
        for (path, drafts) in self.fetch_drafts(pr)? {
            comments.entry(path).or_default().extend(drafts);
        }
        Ok(threads_from_comment_map(
            comments,
            &pr.url,
            patch_set_from_ref(&pr.head_ref_name),
        ))
    }

    fn list_review_summaries(&self, pr: &PullRequestDetails) -> Result<Vec<RemoteReviewSummary>> {
        Ok(summaries_from_drafts(self.fetch_drafts(pr)?, &pr.url))
    }

    fn can_delete_draft_comments(&self) -> bool {
        true
    }

    fn delete_draft_comment(&self, pr: &PullRequestDetails, comment_id: &str) -> Result<()> {
        if !self.http.is_authenticated() {
            return Err(TuicrError::Forge(format!(
                "Deleting a Gerrit draft needs credentials. Set {USER_ENV_VAR} and \
                 {PASSWORD_ENV_VAR} (Settings → HTTP Credentials in Gerrit)."
            )));
        }
        // Gerrit addresses a draft by the patch set it was written on, which
        // can be older than the one on screen. Reading it back from the
        // caller's own drafts also means a published comment's id, or a draft
        // that is already gone, stops here instead of reaching the DELETE.
        let drafts = self.fetch_drafts(pr)?;
        let draft = drafts
            .values()
            .flatten()
            .find(|comment| comment.id == comment_id)
            .ok_or_else(|| {
                TuicrError::Forge(format!(
                    "Gerrit has no draft comment {comment_id} on change {}. \
                     It may already be deleted or published; reload with :e.",
                    pr.number
                ))
            })?;
        let revision = match draft.patch_set {
            0 => pr.head_sha.clone(),
            patch_set => patch_set.to_string(),
        };
        let path = format!(
            "/changes/{}/revisions/{revision}/drafts/{}",
            pr.number,
            encode_path(comment_id)
        );
        self.send(&pr.repository, "DELETE", &path, "")?;
        Ok(())
    }

    fn can_set_draft_state(&self) -> bool {
        true
    }

    /// Gerrit's draft is work in progress (WIP), toggled by `/wip` and `/ready`.
    fn set_draft_state(&self, pr: &PullRequestDetails, draft: bool) -> Result<Option<String>> {
        if !self.http.is_authenticated() {
            return Err(TuicrError::Forge(format!(
                "Changing a Gerrit change's work-in-progress state needs credentials. Set \
                 {USER_ENV_VAR} and {PASSWORD_ENV_VAR} (Settings → HTTP Credentials in Gerrit)."
            )));
        }
        let action = if draft { "wip" } else { "ready" };
        let path = format!("/changes/{}/{action}", pr.number);
        self.http
            .request("POST", &self.url(&pr.repository, &path), Some("{}"))
            .map_err(|err| match err {
                GerritHttpError::Forbidden(detail) => TuicrError::Forge(format!(
                    "Cannot change draft state: Gerrit lets only the change owner (or a user \
                     with the Toggle Work In Progress permission) do this.\n{}",
                    trim_detail(&detail)
                )),
                err => map_http_error(err, &web_base(&pr.repository)),
            })?;
        Ok(None)
    }

    fn list_pull_request_commits(&self, pr: &PullRequestDetails) -> Result<Vec<PullRequestCommit>> {
        // A Gerrit change is one commit per patch set, and the pinned details
        // already describe it, so there is nothing to refetch.
        if pr.head_sha.is_empty() {
            return Ok(Vec::new());
        }
        Ok(vec![PullRequestCommit {
            oid: pr.head_sha.clone(),
            short_oid: pr.head_sha.chars().take(8).collect(),
            summary: pr.title.clone(),
            body: Some(pr.body.clone()).filter(|body| !body.is_empty()),
            author: pr.author.clone().unwrap_or_default(),
            timestamp: pr.updated_at,
        }])
    }

    fn create_review(
        &self,
        pr: &PullRequestDetails,
        request: CreateReviewRequest<'_>,
    ) -> Result<GhCreateReviewResponse> {
        if !self.http.is_authenticated() {
            return Err(TuicrError::Forge(format!(
                "Submitting to Gerrit needs credentials. Set {USER_ENV_VAR} and \
                 {PASSWORD_ENV_VAR} (Settings → HTTP Credentials in Gerrit)."
            )));
        }

        if request.event == SubmitEvent::Draft {
            self.create_drafts(pr, &request)?;
            return Ok(GhCreateReviewResponse {
                id: pr.number,
                html_url: pr.url.clone(),
                state: "PENDING".to_string(),
            });
        }

        // Gerrit takes the whole review — message, vote, and every inline
        // comment — in a single POST, keyed by file path.
        let mut by_path: BTreeMap<String, Vec<Value>> = BTreeMap::new();
        for comment in request.comments {
            by_path
                .entry(comment_path_key(comment))
                .or_default()
                .push(Value::Object(comment_input(comment)));
        }

        let mut payload = Map::new();
        if !request.body.is_empty() {
            payload.insert("message".to_string(), json!(request.body));
        }
        if !by_path.is_empty() {
            payload.insert("comments".to_string(), json!(by_path));
        }
        if let Some(vote) = review_vote(request.event) {
            payload.insert("labels".to_string(), json!({ REVIEW_LABEL: vote }));
        }
        // Publishing a review would otherwise sweep up unrelated drafts the
        // user left in the Gerrit web UI.
        payload.insert("drafts".to_string(), Value::String("KEEP".to_string()));
        // Make a resubmit safe. This POST is atomic on the server, but its
        // *response* is not guaranteed to arrive: a dropped connection or a
        // timeout after Gerrit has committed shows an error for a review that
        // actually landed, and the obvious next move is to submit again.
        // Gerrit then drops any input comment matching one already published
        // on the change — same file, patch set, line, side, range, and message
        // — so the retry adds nothing twice. The review message is not covered
        // (a second one can still appear); the vote is, being the same value
        // on the same label. The cost is that deliberately posting the same
        // text twice on one line silently posts it once.
        payload.insert("omit_duplicate_comments".to_string(), Value::Bool(true));

        self.send(
            &pr.repository,
            "POST",
            &format!("/changes/{}/revisions/{}/review", pr.number, pr.head_sha),
            &serde_json::to_string(&Value::Object(payload))?,
        )?;

        Ok(GhCreateReviewResponse {
            id: pr.number,
            html_url: pr.url.clone(),
            state: match request.event {
                SubmitEvent::Approve => "APPROVED",
                SubmitEvent::RequestChanges => "CHANGES_REQUESTED",
                SubmitEvent::Comment | SubmitEvent::Draft => "COMMENTED",
            }
            .to_string(),
        })
    }
}

/// Name how much of a draft submit survived a mid-sequence failure.
///
/// `stored` drafts are already on the server; the rest are not. Saying so
/// turns "the submit failed" into something the reader can act on, since a
/// resubmit will duplicate exactly those `stored` drafts and Gerrit's web UI
/// is where they get cleaned up. A failure on the very first `PUT` split
/// nothing, so it passes through untouched.
fn partial_draft_error(error: TuicrError, stored: usize, total: usize) -> TuicrError {
    if stored == 0 {
        return error;
    }
    TuicrError::Forge(format!(
        "Gerrit stored {stored} of {total} draft comments before failing; the rest were not \
         saved. Submitting again re-posts the {stored} that landed — delete them in Gerrit \
         first, or publish from there. {error}"
    ))
}

/// The patch-set ref to fetch for `pr`, rebuilt from its own digits.
///
/// `head_ref_name` comes from the Gerrit server and lands in `git fetch`'s
/// refspec position, which is dangerous in two separate ways: git still reads
/// option-shaped values there (`--upload-pack=…`), and a `<src>:<dst>` pair
/// updates a local ref. So "FETCH_HEAD only" has to be enforced here rather
/// than assumed.
///
/// Rebuilding beats validating, and beats an argument separator. The ref is
/// parsed into the two numbers Gerrit composes it from and formatted back out
/// of them, so what reaches git is digits and slashes by construction — no
/// `:`, no leading `-`, nothing left to inspect for. (`--end-of-options` would
/// only cover the option half; a `<src>:<dst>` refspec still moves a local ref
/// behind it.) The change number has to be the change being fetched, and the
/// shard has to be the one Gerrit derives from it.
///
/// `None` for anything else — including the patch-set-less fallback ref
/// `GerritChange::head_ref` produces when revisions were not requested, which
/// is not fetchable anyway.
fn patch_set_ref(pr: &PullRequestDetails) -> Option<String> {
    let (change, patch_set) = parse_patch_set_ref(&pr.head_ref_name)?;
    (change == pr.number).then(|| format!("refs/changes/{:02}/{change}/{patch_set}", change % 100))
}

fn parse_patch_set_ref(head_ref: &str) -> Option<(u64, u64)> {
    let mut parts = head_ref.strip_prefix("refs/changes/")?.split('/');
    let shard = parts.next()?;
    let change = positive_number(parts.next()?)?;
    let patch_set = positive_number(parts.next()?)?;
    let expected_shard = format!("{:02}", change % 100);
    if parts.next().is_some() || shard != expected_shard {
        return None;
    }
    Some((change, patch_set))
}

/// Patch-set number carried by a change ref (`refs/changes/65/3965/2` → 2).
///
/// Cheaper than re-fetching the change just to learn which patch set is
/// current; `0` (no patch set) when the ref has an unexpected shape, which
/// leaves every thread marked current rather than falsely outdated.
fn patch_set_from_ref(head_ref: &str) -> u32 {
    parse_patch_set_ref(head_ref)
        .and_then(|(_, patch_set)| u32::try_from(patch_set).ok())
        .unwrap_or(0)
}

/// The `Code-Review` vote a submit event casts, if any.
///
/// `+2` is Gerrit's "approved, may be submitted" and `-1` its "prefer this is
/// not merged as is" — `-2` is a hard veto, which is stronger than what
/// "request changes" means on the other forges.
fn review_vote(event: SubmitEvent) -> Option<i32> {
    match event {
        SubmitEvent::Approve => Some(2),
        SubmitEvent::RequestChanges => Some(-1),
        SubmitEvent::Comment | SubmitEvent::Draft => None,
    }
}

/// The path a comment files under. Gerrit keys base-side comments by the
/// pre-rename path.
fn comment_path(comment: &InlineComment) -> &Path {
    match (comment.side, comment.old_path.as_ref()) {
        (GhSide::Left, Some(old)) => old.as_path(),
        _ => comment.path.as_path(),
    }
}

/// That path as the JSON string Gerrit keys comments by — the map key when
/// reviewing, a field when drafting.
fn comment_path_key(comment: &InlineComment) -> String {
    comment_path(comment).to_string_lossy().into_owned()
}

/// Build Gerrit's `CommentInput` for one inline comment, minus the path.
fn comment_input(comment: &InlineComment) -> Map<String, Value> {
    let side = match comment.side {
        GhSide::Left => "PARENT",
        GhSide::Right => "REVISION",
    };
    let mut input = Map::new();
    input.insert("line".to_string(), json!(comment.line));
    input.insert("message".to_string(), json!(comment.body));
    input.insert("side".to_string(), json!(side));
    input.insert("unresolved".to_string(), json!(true));
    // Gerrit requires `line == range.end_line`, so only a real multi-line
    // selection gets a range.
    if let Some(start) = comment.start_line.filter(|start| *start < comment.line) {
        input.insert(
            "range".to_string(),
            json!({
                "start_line": start,
                "start_character": 0,
                "end_line": comment.line,
                "end_character": 0,
            }),
        );
    }
    input
}

// ---------- Local git helpers ----------

/// Both ends of the change's diff are available. A root change's base is the
/// empty tree, which git knows without storing it, so it bypasses the
/// commit check (the empty tree is a tree, not a commit).
fn revision_present(root: &Path, pr: &PullRequestDetails) -> bool {
    (pr.base_sha == EMPTY_TREE_SHA || commit_present(root, &pr.base_sha))
        && commit_present(root, &pr.head_sha)
}

/// Name of the remote in `root` that points at `repo`, preferring `origin`.
/// The `Change-Id` trailer Gerrit's commit-msg hook adds: `I` plus 40 hex
/// digits. The last trailer wins, and anything else is rejected because the
/// value goes into a query string.
fn change_id_from_message(message: &str) -> Option<String> {
    message
        .lines()
        .rev()
        .find_map(|line| {
            let (key, value) = line.split_once(':')?;
            key.trim()
                .eq_ignore_ascii_case("Change-Id")
                .then(|| value.trim())
        })
        .filter(|id| {
            id.len() == 41 && id.starts_with('I') && id[1..].bytes().all(|b| b.is_ascii_hexdigit())
        })
        .map(str::to_string)
}

fn remote_for_repository(root: &Path, repo: &ForgeRepository) -> Option<String> {
    crate::forge::remotes(root)
        .into_iter()
        .find(|(_, url)| parse_gerrit_remote_url(url).is_some_and(|parsed| &parsed == repo))
        .map(|(name, _)| name)
}

fn missing_checkout() -> TuicrError {
    TuicrError::Forge(
        "Reviewing a Gerrit change needs a local clone of the project (Gerrit's patch endpoint \
         cannot be paired with authoritative file metadata). Run tuicr from inside a clone."
            .to_string(),
    )
}

fn short(sha: &str) -> String {
    sha.chars().take(8).collect()
}

/// `server` is the base URL actually contacted, not `repo.host` — `GERRIT_URL`
/// can point them at different hosts, and naming the remote's host in a
/// failure from the configured server sends the reader to the wrong place.
fn map_http_error(error: GerritHttpError, server: &str) -> TuicrError {
    match error {
        GerritHttpError::Auth(detail) => {
            let hint = if credentials_from_env().is_some() {
                format!(
                    "Gerrit rejected the credentials in {USER_ENV_VAR}/{PASSWORD_ENV_VAR}. \
                     {PASSWORD_ENV_VAR} must hold the HTTP password from Settings → HTTP \
                     Credentials, not your account password."
                )
            } else {
                format!(
                    "Gerrit needs authentication for this request. Set {USER_ENV_VAR} and \
                     {PASSWORD_ENV_VAR} (Settings → HTTP Credentials in Gerrit)."
                )
            };
            TuicrError::Forge(format!("{hint}\n{}", trim_detail(&detail)))
        }
        // Anonymous callers get 403 for some writes, so only blame
        // permissions when credentials were sent.
        GerritHttpError::Forbidden(detail) if credentials_from_env().is_none() => {
            map_http_error(GerritHttpError::Auth(detail), server)
        }
        GerritHttpError::Forbidden(detail) => TuicrError::Forge(format!(
            "Gerrit denied the request (HTTP 403): your account lacks permission for it.\n{}",
            trim_detail(&detail)
        )),
        GerritHttpError::Failed { status, body } => {
            let status = status.map(|s| format!(" (HTTP {s})")).unwrap_or_default();
            TuicrError::Forge(format!(
                "Gerrit request to {server} failed{status}: {}",
                trim_detail(&body)
            ))
        }
    }
}

/// Percent-encode a file path for a Gerrit URL path segment. Gerrit expects
/// the whole path in one segment, so `/` is encoded too.
fn encode_path(path: &str) -> String {
    percent_encode_component(path)
}

/// Encode a value used inside a `q=` query term. Gerrit reads `/` literally in
/// project names, so only the characters that would break the URL are escaped.
fn encode_query_term(value: &str) -> String {
    value
        .replace('%', "%25")
        .replace(' ', "%20")
        .replace('+', "%2B")
        .replace('&', "%26")
        .replace('#', "%23")
        .replace('?', "%3F")
}

// ---------- URL & target parsing ----------

/// True when a remote points at a Gerrit instance.
///
/// Self-hosted Gerrit has no reserved domain, so detection leans on three
/// signals, in order of confidence: the canonical SSH port `29418`, a
/// `GERRIT_URL` naming this host, and a hostname containing "gerrit" (the
/// convention most deployments follow, and the same heuristic the GitLab
/// backend uses for self-hosted instances).
fn is_gerrit_remote(host: &str, port: Option<&str>) -> bool {
    if port == Some(GERRIT_SSH_PORT) {
        return true;
    }
    let host = host.to_ascii_lowercase();
    configured_host().is_some_and(|known| known == host) || host.contains("gerrit")
}

/// Parse a Gerrit remote (git) URL into a `ForgeRepository`.
///
/// Accepts `ssh://user@host:29418/project/path`, `https://host/project/path`,
/// and the `https://host/a/project` form Gerrit serves for authenticated
/// clones. Returns `None` for hosts that don't look like Gerrit.
pub fn parse_gerrit_remote_url(remote_url: &str) -> Option<ForgeRepository> {
    let trimmed = trim_url_suffix(remote_url.trim());
    if trimmed.is_empty() {
        return None;
    }

    // SCP-like SSH: `user@host:project`. There is no port to key on, so this
    // form relies on the hostname or `GERRIT_URL`.
    if let Some((host, path)) = parse_scp_like_remote(trimmed) {
        if !is_gerrit_remote(host, None) {
            return None;
        }
        return repository_from_path(host, path);
    }

    let (host_port, path) = strip_scheme_and_userinfo(trimmed).split_once('/')?;
    let (host, port) = split_host_port(host_port);
    if !is_gerrit_remote(host, port) {
        return None;
    }
    // The prefix is an HTTP(S) concept; an SSH path is the bare project name.
    let path = if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        let path = strip_configured_path_prefix(path);
        path.strip_prefix("a/").unwrap_or(path)
    } else {
        path
    };
    repository_from_path(host, path)
}

/// Drop the `GERRIT_URL` path prefix from a remote's path. When Gerrit is
/// served under a subdirectory that prefix belongs to the server URL, not to
/// the project name. Only whole path segments match (`gerrit` is not a prefix
/// of `gerrit-tools/x`).
fn strip_configured_path_prefix(path: &str) -> &str {
    let Some(prefix) = configured_path_prefix() else {
        return path;
    };
    match path.strip_prefix(prefix.as_str()) {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => rest.trim_start_matches('/'),
        _ => path,
    }
}

fn repository_from_path(host: &str, path: &str) -> Option<ForgeRepository> {
    let project = strip_git_suffix(path.trim_matches('/'));
    if project.is_empty() {
        return None;
    }
    Some(ForgeRepository::gerrit(host.to_ascii_lowercase(), project))
}

/// Parse a change target: a bare number or a Gerrit change URL.
///
/// Handles the modern `/c/<project>/+/<number>` shape and the legacy
/// `/#/c/<number>` one, with an optional trailing patch-set segment.
pub fn parse_pull_request_target_gerrit(input: &str) -> Result<PullRequestTarget> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return malformed_target(input);
    }
    if let Some(number) = positive_number(trimmed) {
        return Ok(PullRequestTarget::number(number, trimmed));
    }
    if let Some(target) = parse_gerrit_url_target(trimmed) {
        return Ok(target);
    }
    malformed_target(input)
}

fn parse_gerrit_url_target(target: &str) -> Option<PullRequestTarget> {
    // A change target must be a URL; a scheme-less value is not one.
    strip_scheme(target)?;
    let (host_port, path) = strip_scheme_and_userinfo(target).split_once('/')?;
    let (host, port) = split_host_port(host_port);
    if !is_gerrit_remote(host, port) {
        return None;
    }

    let path = trim_url_suffix(path);
    // Drop a trailing fragment (`#message-…`), but keep the legacy `/#/c/<n>`
    // hash route, whose fragment is the path.
    let path = match path.split_once('#') {
        Some((head, fragment)) if !fragment.starts_with('/') => head,
        _ => path,
    };
    let path = strip_configured_path_prefix(path);
    let segments: Vec<&str> = path
        .split('/')
        .filter(|segment| !segment.is_empty() && *segment != "#")
        .collect();
    let change_at = segments.iter().position(|segment| *segment == "c")?;
    // Modern: c/<project…>/+/<n>. Legacy: c/<n> (project omitted).
    let (project, number) = match segments.iter().position(|segment| *segment == "+") {
        Some(plus) if plus > change_at => (
            segments[change_at + 1..plus].join("/"),
            positive_number(segments.get(plus + 1)?)?,
        ),
        _ => (
            String::new(),
            positive_number(segments.get(change_at + 1)?)?,
        ),
    };

    if project.is_empty() {
        Some(PullRequestTarget::with_repository(
            ForgeRepository::gerrit(host_port.to_ascii_lowercase(), ""),
            number,
            target,
        ))
    } else {
        Some(PullRequestTarget::with_repository(
            ForgeRepository::gerrit(host.to_ascii_lowercase(), project),
            number,
            target,
        ))
    }
}

fn positive_number(value: &str) -> Option<u64> {
    if !value.chars().all(|ch| ch.is_ascii_digit()) {
        return None;
    }
    value.parse::<u64>().ok().filter(|number| *number > 0)
}

fn malformed_target<T>(input: &str) -> Result<T> {
    Err(TuicrError::Forge(format!(
        "Malformed Gerrit change target: `{input}`"
    )))
}

// ---------- Small URL helpers (mirror az) ----------

/// Reduce a URL to `host[:port]/path…` by dropping the scheme and any
/// `user@` / `user:password@` userinfo. Both are optional, so a bare
/// `host/path` passes through untouched.
fn strip_scheme_and_userinfo(value: &str) -> &str {
    let without_scheme = strip_scheme(value).unwrap_or(value);
    let authority_end = without_scheme.find('/').unwrap_or(without_scheme.len());
    match without_scheme[..authority_end].rfind('@') {
        Some(at) => &without_scheme[at + 1..],
        None => without_scheme,
    }
}

/// Split an authority into its host and its port, if it carries a numeric one.
/// `host:notaport` is left whole — a colon alone does not make a port.
fn split_host_port(authority: &str) -> (&str, Option<&str>) {
    match authority.rsplit_once(':') {
        Some((host, port)) if !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) => {
            (host, Some(port))
        }
        _ => (authority, None),
    }
}

fn trim_url_suffix(value: &str) -> &str {
    let without_query = value.split_once('?').map_or(value, |(head, _)| head);
    without_query.trim_end_matches('/')
}

fn strip_git_suffix(value: &str) -> &str {
    value.strip_suffix(".git").unwrap_or(value)
}

#[cfg(test)]
mod tests {
    use crate::forge::remote_url::MAX_DETAIL_CHARS;
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::forge::remote_comments::RemoteReviewState;

    /// RAII guard for `GERRIT_URL` that serializes env access across modules
    /// and restores the previous value even if a test panics.
    struct GerritUrlGuard {
        _lock: std::sync::MutexGuard<'static, ()>,
        saved: Option<std::ffi::OsString>,
    }

    impl GerritUrlGuard {
        fn set(value: &str) -> Self {
            let lock = crate::TEST_ENV_LOCK
                .lock()
                .unwrap_or_else(|err| err.into_inner());
            let saved = std::env::var_os(URL_ENV_VAR);
            unsafe { std::env::set_var(URL_ENV_VAR, value) };
            Self { _lock: lock, saved }
        }

        fn unset() -> Self {
            let lock = crate::TEST_ENV_LOCK
                .lock()
                .unwrap_or_else(|err| err.into_inner());
            let saved = std::env::var_os(URL_ENV_VAR);
            unsafe { std::env::remove_var(URL_ENV_VAR) };
            Self { _lock: lock, saved }
        }
    }

    impl Drop for GerritUrlGuard {
        fn drop(&mut self) {
            unsafe {
                match &self.saved {
                    Some(v) => std::env::set_var(URL_ENV_VAR, v),
                    None => std::env::remove_var(URL_ENV_VAR),
                }
            }
        }
    }

    #[cfg(unix)]
    struct SshEnvGuard {
        _lock: std::sync::MutexGuard<'static, ()>,
        saved: [(&'static str, Option<std::ffi::OsString>); 2],
    }

    #[cfg(unix)]
    impl SshEnvGuard {
        fn set(stub: &Path) -> Self {
            let lock = crate::forge::GIT_SSH_ENV_LOCK
                .lock()
                .unwrap_or_else(|err| err.into_inner());
            let saved = ["GIT_SSH_COMMAND", "GIT_SSH_VARIANT"].map(|k| (k, std::env::var_os(k)));
            unsafe {
                std::env::set_var("GIT_SSH_COMMAND", stub);
                std::env::set_var("GIT_SSH_VARIANT", "ssh");
            }
            Self { _lock: lock, saved }
        }
    }

    #[cfg(unix)]
    impl Drop for SshEnvGuard {
        fn drop(&mut self) {
            for (key, value) in &self.saved {
                unsafe {
                    match value {
                        Some(v) => std::env::set_var(key, v),
                        None => std::env::remove_var(key),
                    }
                }
            }
        }
    }

    fn gerrit_repo() -> ForgeRepository {
        ForgeRepository::gerrit("gerrit.example.com", "platform/base")
    }

    // ---- Coordinate packing ----

    #[test]
    fn should_round_trip_multi_segment_projects_through_owner_packing() {
        // given/when
        let repo = ForgeRepository::gerrit("gerrit.example.com", "platform/frameworks/base");
        // then
        assert_eq!(repo.owner, "platform/frameworks");
        assert_eq!(repo.name, "base");
        assert_eq!(gerrit_project(&repo), "platform/frameworks/base");
    }

    #[test]
    fn should_fall_back_to_the_host_as_owner_for_single_segment_projects() {
        // given/when — an empty owner would make `ge:/myrepo/pr/1` unparseable
        let repo = ForgeRepository::gerrit("gerrit.example.com", "myrepo");
        // then
        assert_eq!(repo.owner, "gerrit.example.com");
        assert_eq!(gerrit_project(&repo), "myrepo");
        assert_eq!(repo.display_name(), "gerrit.example.com/myrepo");
    }

    // ---- URL parsing ----

    #[test]
    fn should_parse_ssh_remotes_on_the_canonical_gerrit_port() {
        let _guard = GerritUrlGuard::unset();
        // given/when — the host says nothing; port 29418 does
        let repo = parse_gerrit_remote_url("ssh://jdoe@review.internal:29418/platform/base");
        // then
        assert_eq!(
            repo,
            Some(ForgeRepository::gerrit("review.internal", "platform/base"))
        );
    }

    #[test]
    fn should_parse_https_remotes_on_a_gerrit_hostname() {
        let _guard = GerritUrlGuard::unset();
        for url in [
            "https://gerrit.example.com/platform/base",
            "https://gerrit.example.com/platform/base.git",
            "https://jdoe@gerrit.example.com/a/platform/base",
        ] {
            assert_eq!(
                parse_gerrit_remote_url(url),
                Some(gerrit_repo()),
                "{url} should parse"
            );
        }
    }

    #[test]
    fn should_preserve_at_sign_in_gerrit_project_paths() {
        let expected = ForgeRepository::gerrit("gerrit.example.com", "team@org/repo");
        for url in [
            "https://gerrit.example.com/team@org/repo",
            "https://jdoe@gerrit.example.com/a/team@org/repo.git",
        ] {
            assert_eq!(
                parse_gerrit_remote_url(url),
                Some(expected.clone()),
                "{url} should parse"
            );
        }

        let target =
            parse_pull_request_target_gerrit("https://gerrit.example.com/c/team@org/repo/+/42")
                .unwrap();
        assert_eq!(target.number, 42);
        assert_eq!(target.repository, Some(expected));
    }

    #[test]
    fn should_find_gerrit_remote_in_a_repo_libgit2_cannot_open() {
        let _guard = GerritUrlGuard::unset();
        let dir = std::env::temp_dir().join(format!("tuicr-gerrit-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let git = |args: &[&str]| {
            std::process::Command::new("git")
                .current_dir(&dir)
                .args(args)
                .output()
                .unwrap()
        };
        git(&["init", "-q", "--ref-format=reftable"]);
        if !dir.join(".git/reftable").exists() {
            return; // this git has no reftable support
        }
        git(&[
            "remote",
            "add",
            "origin",
            "https://gerrit.example.com/platform/base",
        ]);
        assert_eq!(
            remote_for_repository(&dir, &gerrit_repo()),
            Some("origin".to_string())
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn should_reject_remotes_that_do_not_look_like_gerrit() {
        let _guard = GerritUrlGuard::unset();
        assert_eq!(
            parse_gerrit_remote_url("https://github.com/agavra/tuicr"),
            None
        );
        assert_eq!(
            parse_gerrit_remote_url("git@bitbucket.org:workspace/repo.git"),
            None
        );
    }

    #[test]
    fn should_recognize_a_configured_host_and_strip_its_path_prefix() {
        // given — Gerrit served under a subdirectory on a neutral hostname
        let _guard = GerritUrlGuard::set("https://review.internal/gerrit/");
        // when
        let repo = parse_gerrit_remote_url("https://review.internal/gerrit/platform/base");
        // then — the prefix belongs to the server URL, not the project
        assert_eq!(
            repo,
            Some(ForgeRepository::gerrit("review.internal", "platform/base"))
        );
        assert_eq!(
            web_base(&repo.expect("parsed")),
            "https://review.internal/gerrit"
        );
    }

    #[test]
    fn should_strip_the_configured_prefix_only_on_a_segment_boundary_and_not_for_ssh() {
        // given
        let _guard = GerritUrlGuard::set("https://review.internal/gerrit/");
        // when/then — `gerrit-tools` is a project, not the prefix plus `-tools`
        assert_eq!(
            parse_gerrit_remote_url("https://review.internal/gerrit-tools/base"),
            Some(ForgeRepository::gerrit(
                "review.internal",
                "gerrit-tools/base"
            ))
        );
        // an SSH path is the project name itself
        assert_eq!(
            parse_gerrit_remote_url("ssh://jdoe@review.internal:29418/gerrit/base"),
            Some(ForgeRepository::gerrit("review.internal", "gerrit/base"))
        );
    }

    #[test]
    fn should_parse_change_targets_with_fragments_and_a_prefix_containing_c() {
        // given
        let _guard = GerritUrlGuard::set("https://review.internal/tools/c/");
        let repo = ForgeRepository::gerrit("review.internal", "platform/base");
        // when/then
        for url in [
            "https://review.internal/tools/c/c/platform/base/+/3965",
            "https://review.internal/tools/c/c/platform/base/+/3965#message-123",
            "https://review.internal/tools/c/c/platform/base/+/3965/2?tab=x#message-1",
        ] {
            let target = parse_pull_request_target_gerrit(url).expect(url);
            assert_eq!(target.number, 3965, "{url}");
            assert_eq!(target.repository, Some(repo.clone()), "{url}");
        }
        // the legacy hash route still works
        let legacy = parse_pull_request_target_gerrit("https://review.internal/#/c/3965/").unwrap();
        assert_eq!(legacy.number, 3965);
    }

    #[test]
    fn should_default_a_schemeless_gerrit_url_to_https() {
        // given — a bare host used to reach the HTTP client verbatim, which
        // rejected it with `http: invalid format`
        let _guard = GerritUrlGuard::set("review.internal/gerrit/");
        // when/then
        assert_eq!(
            configured_base_url().as_deref(),
            Some("https://review.internal/gerrit")
        );
    }

    #[test]
    fn should_normalize_an_ssh_gerrit_url_onto_https_without_its_port() {
        // given — an SSH URL pasted from `git remote -v`; 29418 is the SSH
        // port and must not be carried onto HTTPS
        let _guard = GerritUrlGuard::set("ssh://jdoe@review.internal:29418");
        // when/then
        assert_eq!(
            configured_base_url().as_deref(),
            Some("https://review.internal")
        );
    }

    #[test]
    fn should_keep_a_deliberate_port_on_a_schemeless_gerrit_url() {
        // given — only Gerrit's SSH port is meaningless over HTTPS; dropping
        // every port silently turned `127.0.0.1:8731` into `https://127.0.0.1`
        let _guard = GerritUrlGuard::set("review.internal:8443/gerrit");
        // when/then
        assert_eq!(
            configured_base_url().as_deref(),
            Some("https://review.internal:8443/gerrit")
        );
    }

    #[test]
    fn should_keep_an_explicit_http_url_with_its_port_and_prefix() {
        let _guard = GerritUrlGuard::set("http://review.internal:8080/gerrit");
        assert_eq!(
            configured_base_url().as_deref(),
            Some("http://review.internal:8080/gerrit")
        );
    }

    #[test]
    fn should_use_gerrit_url_when_the_web_host_differs_from_the_git_remote_host() {
        // given — the SSH gateway in the remote is not the web host, the one
        // deployment shape a remote URL cannot describe
        let _guard = GerritUrlGuard::set("https://review.corp.com");
        let repo = parse_gerrit_remote_url("ssh://jdoe@gerrit-ssh.corp.com:29418/platform/base")
            .expect("parsed");
        // when/then — identity still follows the remote, but requests go to
        // the configured server
        assert_eq!(repo.host, "gerrit-ssh.corp.com");
        assert_eq!(web_base(&repo), "https://review.corp.com");
    }

    // ---- Target parsing ----

    #[test]
    fn should_parse_a_bare_change_number() {
        // given/when
        let target = parse_pull_request_target_gerrit("3965").expect("parse");
        // then
        assert_eq!(target.number, 3965);
        assert_eq!(target.repository, None);
    }

    #[test]
    fn should_parse_a_modern_change_url_with_its_project() {
        // given/when
        let target =
            parse_pull_request_target_gerrit("https://gerrit.example.com/c/platform/base/+/3965")
                .expect("parse");
        // then
        assert_eq!(target.number, 3965);
        assert_eq!(target.repository, Some(gerrit_repo()));
    }

    #[test]
    fn should_parse_a_legacy_change_url_without_a_project() {
        // given/when
        let target = parse_pull_request_target_gerrit("https://gerrit.example.com/#/c/3965/")
            .expect("parse");
        // then
        assert_eq!(target.number, 3965);
        assert_eq!(
            target.repository,
            Some(ForgeRepository::gerrit("gerrit.example.com", ""))
        );
    }

    #[test]
    fn should_reject_targets_that_are_not_gerrit_changes() {
        for target in ["", "not-a-change", "https://github.com/agavra/tuicr/pull/5"] {
            assert!(
                parse_pull_request_target_gerrit(target).is_err(),
                "{target} should not parse"
            );
        }
    }

    // ---- Transport plumbing ----

    #[test]
    fn should_strip_the_xssi_prefix_before_parsing_json() {
        assert_eq!(strip_magic_prefix(")]}'\n[]"), "[]");
        assert_eq!(strip_magic_prefix("[]"), "[]");
    }

    #[test]
    fn should_cap_error_detail_without_splitting_a_multi_byte_character() {
        // given — a body whose 400th *byte* falls inside a 3-byte character.
        // Capping by byte offset panicked here, so a long non-ASCII error
        // page from Gerrit took the whole TUI down instead of reporting.
        let detail = format!("{}{}", "a".repeat(399), "€".repeat(10));
        // when
        let trimmed = trim_detail(&detail);
        // then — 400 characters kept, plus the ellipsis
        assert_eq!(trimmed.chars().count(), MAX_DETAIL_CHARS + 1);
        assert!(trimmed.ends_with("a€…"), "unexpected tail: {trimmed}");
    }

    #[test]
    fn should_leave_short_detail_untrimmed_and_collapse_its_whitespace() {
        assert_eq!(trim_detail("  not\n  found\t "), "not found");
    }

    /// Records every request and replays canned responses in order.
    struct FakeHttp {
        authenticated: bool,
        responses: Mutex<Vec<String>>,
        calls: Mutex<Vec<(String, String, Option<String>)>>,
        /// Number of requests to serve before every later one fails, standing
        /// in for a connection dropped part-way through a sequence.
        succeed_first: Option<usize>,
    }

    impl FakeHttp {
        fn new(authenticated: bool, responses: Vec<&str>) -> Self {
            Self {
                authenticated,
                responses: Mutex::new(responses.into_iter().rev().map(str::to_string).collect()),
                calls: Mutex::new(Vec::new()),
                succeed_first: None,
            }
        }

        fn failing_after(authenticated: bool, succeed_first: usize) -> Self {
            Self {
                succeed_first: Some(succeed_first),
                ..Self::new(authenticated, Vec::new())
            }
        }
    }

    impl FakeHttp {
        fn calls(&self) -> Vec<(String, String, Option<String>)> {
            self.calls.lock().unwrap().clone()
        }
    }

    // Implemented on the `Arc` so a test can keep a handle on the recorder
    // after handing the transport to the backend.
    impl GerritHttp for Arc<FakeHttp> {
        fn username(&self) -> Option<&str> {
            self.authenticated.then_some("me")
        }

        fn request(&self, method: &str, url: &str, body: Option<&str>) -> GerritHttpResult<String> {
            self.calls.lock().unwrap().push((
                method.to_string(),
                url.to_string(),
                body.map(str::to_string),
            ));
            if self
                .succeed_first
                .is_some_and(|limit| self.calls.lock().unwrap().len() > limit)
            {
                return Err(GerritHttpError::Failed {
                    status: None,
                    body: "connection closed".to_string(),
                });
            }
            Ok(self.responses.lock().unwrap().pop().unwrap_or_default())
        }
    }

    /// A backend wired to a fresh recording transport, plus the recorder.
    fn backend_with(authenticated: bool, responses: Vec<&str>) -> (GerritBackend, Arc<FakeHttp>) {
        let fake = Arc::new(FakeHttp::new(authenticated, responses));
        let backend =
            GerritBackend::with_transport(Some(gerrit_repo()), Box::new(Arc::clone(&fake)));
        (backend, fake)
    }

    fn inline_comment(line: u32, start_line: Option<u32>, side: GhSide) -> InlineComment {
        InlineComment {
            path: PathBuf::from("src/main.rs"),
            line,
            side,
            counterpart_line: None,
            start_line,
            start_side: None,
            range_anchors: None,
            old_path: None,
            body: "looks wrong".to_string(),
            comment_id: "local-1".to_string(),
        }
    }

    fn details() -> PullRequestDetails {
        PullRequestDetails {
            repository: gerrit_repo(),
            number: 3965,
            title: "Implement feature X".to_string(),
            url: "https://gerrit.example.com/c/platform/base/+/3965".to_string(),
            state: "OPEN".to_string(),
            is_draft: false,
            author: None,
            head_ref_name: "refs/changes/65/3965/2".to_string(),
            base_ref_name: "main".to_string(),
            head_sha: "abc1234".to_string(),
            base_sha: "def5678".to_string(),
            body: String::new(),
            updated_at: None,
            closed: false,
            merged_at: None,
            diff_start_sha: None,
        }
    }

    #[test]
    fn should_prefix_authenticated_requests_with_the_gerrit_a_path() {
        // given
        let _guard = GerritUrlGuard::unset();
        let (backend, http) = backend_with(true, vec![")]}'\n[]"]);
        // when
        let _ = backend.list_pull_requests(PullRequestListQuery::first_page(gerrit_repo(), 10));
        // then
        let url = &http.calls()[0].1;
        assert!(
            url.starts_with("https://gerrit.example.com/a/changes/?q="),
            "unexpected url: {url}"
        );
        assert!(
            url.contains("project:platform/base"),
            "unexpected url: {url}"
        );
    }

    #[test]
    fn should_scope_the_requested_list_to_the_signed_in_users_attention_set() {
        // given
        let _guard = GerritUrlGuard::unset();
        let (backend, http) = backend_with(true, vec![")]}'\n[]"]);
        // when
        let _ = backend.list_pull_requests(PullRequestListQuery::first_page_with_scope(
            gerrit_repo(),
            10,
            PullRequestListScope::ReviewRequested,
        ));
        // then — the attention set, minus changes the user owns
        let url = &http.calls()[0].1;
        assert!(url.contains("attention:self"), "unexpected url: {url}");
        assert!(url.contains("-owner:self"), "unexpected url: {url}");
        assert!(
            !url.contains("reviewer:self"),
            "reviewer:self would also match changes already handed back to the author"
        );
    }

    #[test]
    fn should_omit_the_attention_filter_when_anonymous() {
        // given — `attention:self` is meaningless without a session
        let _guard = GerritUrlGuard::unset();
        let (backend, http) = backend_with(false, vec![")]}'\n[]"]);
        // when
        let _ = backend.list_pull_requests(PullRequestListQuery::first_page_with_scope(
            gerrit_repo(),
            10,
            PullRequestListScope::ReviewRequested,
        ));
        // then
        let url = &http.calls()[0].1;
        assert!(!url.contains("attention:self"), "unexpected url: {url}");
        assert!(
            url.starts_with("https://gerrit.example.com/changes/?q="),
            "anonymous calls skip the /a prefix, got: {url}"
        );
    }

    #[test]
    fn should_post_one_review_carrying_the_message_vote_and_comments() {
        // given
        let _guard = GerritUrlGuard::unset();
        let (backend, http) = backend_with(true, vec![")]}'\n{}"]);
        let comments = vec![
            inline_comment(12, None, GhSide::Right),
            inline_comment(20, Some(18), GhSide::Left),
        ];
        // when
        let response = backend
            .create_review(
                &details(),
                CreateReviewRequest {
                    event: SubmitEvent::Approve,
                    commit_id: "abc1234",
                    base_commit_id: None,
                    body: "LGTM",
                    comments: &comments,
                },
            )
            .expect("review");
        // then
        let calls = http.calls();
        assert_eq!(calls.len(), 1, "the whole review is one POST");
        assert_eq!(calls[0].0, "POST");
        assert_eq!(
            calls[0].1,
            "https://gerrit.example.com/a/changes/3965/revisions/abc1234/review"
        );
        let payload: Value = serde_json::from_str(calls[0].2.as_deref().expect("body")).unwrap();
        assert_eq!(payload["message"], "LGTM");
        assert_eq!(payload["labels"]["Code-Review"], 2);
        assert_eq!(payload["drafts"], "KEEP");
        assert_eq!(
            payload["omit_duplicate_comments"], true,
            "a resubmit after a lost response must not double-post comments"
        );
        let file = &payload["comments"]["src/main.rs"];
        assert_eq!(file[0]["line"], 12);
        assert_eq!(file[0]["side"], "REVISION");
        assert!(
            file[0]["range"].is_null(),
            "single-line comments carry no range"
        );
        assert_eq!(file[1]["side"], "PARENT");
        assert_eq!(file[1]["range"]["start_line"], 18);
        assert_eq!(file[1]["range"]["end_line"], 20);
        assert_eq!(response.state, "APPROVED");
        assert_eq!(response.html_url, details().url);
    }

    #[test]
    fn should_vote_minus_one_rather_than_veto_when_requesting_changes() {
        // given — -2 is a hard block, stronger than "request changes" elsewhere
        assert_eq!(review_vote(SubmitEvent::RequestChanges), Some(-1));
        assert_eq!(review_vote(SubmitEvent::Approve), Some(2));
        assert_eq!(review_vote(SubmitEvent::Comment), None);
    }

    // ---- Patch-set ref hardening ----

    #[test]
    fn should_rebuild_the_patch_set_ref_from_its_own_digits() {
        // given/when — the shard, change, and patch set round-trip
        let ref_name = patch_set_ref(&details());
        // then
        assert_eq!(ref_name.as_deref(), Some("refs/changes/65/3965/2"));
    }

    #[test]
    fn should_reject_patch_set_refs_that_could_reach_git_as_options_or_refspecs() {
        // given — every shape that would make `git fetch` do more than write
        // FETCH_HEAD, plus the patch-set-less fallback ref
        for hostile in [
            "--upload-pack=touch /tmp/pwned",
            "refs/changes/65/3965/2:refs/heads/main",
            "refs/changes/65/3965/2:master",
            "-refs/changes/65/3965/2",
            "refs/changes/65/3965",
            "refs/changes/65/3965/2/3",
            "refs/heads/main",
            // a different change than the one being fetched
            "refs/changes/66/3966/2",
            // a shard Gerrit would never derive from 3965
            "refs/changes/01/3965/2",
            "",
        ] {
            // when
            let pr = PullRequestDetails {
                head_ref_name: hostile.to_string(),
                ..details()
            };
            // then
            assert_eq!(patch_set_ref(&pr), None, "{hostile} should be rejected");
        }
    }

    // ---- Plaintext credentials ----

    #[test]
    fn should_refuse_to_send_credentials_over_plaintext_http() {
        // given
        let http = HttpsGerrit::new(Some(("jdoe".to_string(), "s3cret".to_string())));
        // when — no request is made; the guard fires first
        let result = http.request(
            "GET",
            "http://review.internal/a/changes/?q=status:open",
            None,
        );
        // then
        let GerritHttpError::Failed { status, body } = result.expect_err("refused") else {
            panic!("plaintext credentials should not read as an auth failure");
        };
        assert_eq!(status, None);
        assert!(body.contains("plaintext HTTP"), "{body}");
        assert!(
            !body.contains("s3cret") && !body.contains("czNjcmV0"),
            "the refusal must not echo the credential: {body}"
        );
    }

    #[test]
    fn should_allow_plaintext_when_there_are_no_credentials_to_leak() {
        // given — anonymous reads over http:// stay usable
        let http = HttpsGerrit::new(None);
        // when
        let refused = http
            .reject_plaintext_credentials("http://review.internal/changes/")
            .is_err();
        // then
        assert!(!refused);
    }

    #[test]
    fn should_allow_credentials_over_https() {
        // given
        let http = HttpsGerrit::new(Some(("jdoe".to_string(), "s3cret".to_string())));
        // when/then
        assert!(
            http.reject_plaintext_credentials("https://review.internal/a/changes/")
                .is_ok()
        );
    }

    #[test]
    fn should_send_draft_reviews_to_the_gerrit_drafts_endpoint() {
        // given
        let _guard = GerritUrlGuard::unset();
        let (backend, http) = backend_with(true, vec![")]}'\n{}", ")]}'\n{}"]);
        let comments = vec![inline_comment(12, None, GhSide::Right)];
        // when
        let response = backend
            .create_review(
                &details(),
                CreateReviewRequest {
                    event: SubmitEvent::Draft,
                    commit_id: "abc1234",
                    base_commit_id: None,
                    body: "still thinking",
                    comments: &comments,
                },
            )
            .expect("draft");
        // then — one draft for the review body, one per inline comment
        let calls = http.calls();
        assert_eq!(calls.len(), 2);
        assert!(calls.iter().all(|(method, url, _)| {
            method == "PUT"
                && url == "https://gerrit.example.com/a/changes/3965/revisions/abc1234/drafts"
        }));
        let body: Value = serde_json::from_str(calls[0].2.as_deref().expect("body")).unwrap();
        assert_eq!(body["path"], "/PATCHSET_LEVEL");
        assert_eq!(body["message"], "still thinking");
        let inline: Value = serde_json::from_str(calls[1].2.as_deref().expect("body")).unwrap();
        assert_eq!(inline["path"], "src/main.rs");
        assert_eq!(inline["line"], 12);
        assert_eq!(response.state, "PENDING");
    }

    #[test]
    fn should_name_how_many_drafts_landed_when_the_sequence_fails_part_way() {
        // given — the body and the first comment store, then the link drops
        let _guard = GerritUrlGuard::unset();
        let fake = Arc::new(FakeHttp::failing_after(true, 2));
        let backend =
            GerritBackend::with_transport(Some(gerrit_repo()), Box::new(Arc::clone(&fake)));
        let comments = vec![
            inline_comment(12, None, GhSide::Right),
            inline_comment(20, Some(18), GhSide::Left),
        ];
        // when
        let error = backend
            .create_review(
                &details(),
                CreateReviewRequest {
                    event: SubmitEvent::Draft,
                    commit_id: "abc1234",
                    base_commit_id: None,
                    body: "still thinking",
                    comments: &comments,
                },
            )
            .expect_err("the third PUT fails");
        // then — the split state is named, not swallowed
        let message = error.to_string();
        assert!(
            message.contains("stored 2 of 3 draft comments"),
            "{message}"
        );
        assert!(message.contains("re-posts the 2 that landed"), "{message}");
    }

    #[test]
    fn should_pass_through_a_failure_on_the_very_first_draft_untouched() {
        // given — nothing landed, so there is no partial state to describe
        let _guard = GerritUrlGuard::unset();
        let fake = Arc::new(FakeHttp::failing_after(true, 0));
        let backend =
            GerritBackend::with_transport(Some(gerrit_repo()), Box::new(Arc::clone(&fake)));
        // when
        let error = backend
            .create_review(
                &details(),
                CreateReviewRequest {
                    event: SubmitEvent::Draft,
                    commit_id: "abc1234",
                    base_commit_id: None,
                    body: "still thinking",
                    comments: &[],
                },
            )
            .expect_err("the first PUT fails");
        // then
        let message = error.to_string();
        assert!(!message.contains("stored"), "{message}");
        assert!(message.contains("connection closed"), "{message}");
    }

    #[test]
    fn should_read_review_threads_from_the_change_level_comments_endpoint() {
        // given — a comment left on patch set 1 while the change is on 2
        let _guard = GerritUrlGuard::unset();
        let (backend, http) = backend_with(
            true,
            vec![
                r#")]}'
                {"src/main.rs": [{"id": "c1", "line": 7, "message": "nit", "patch_set": 1,
                                  "updated": "2013-02-21 11:00:00.000000000"}]}"#,
                ")]}'\n{}",
            ],
        );
        // when
        let threads = backend.list_review_threads(&details()).expect("threads");
        // then — published comments, then drafts, and no change lookup: the
        // patch set comes from the change ref
        let calls = http.calls();
        let urls: Vec<&str> = calls.iter().map(|call| call.1.as_str()).collect();
        assert_eq!(
            urls,
            [
                "https://gerrit.example.com/a/changes/3965/comments",
                "https://gerrit.example.com/a/changes/3965/drafts",
            ],
            "the patch set is read from head_ref_name"
        );
        assert_eq!(threads.len(), 1);
        assert_eq!(threads[0].path, "src/main.rs");
        assert!(
            threads[0].is_outdated,
            "patch set 1 is behind the change's current 2"
        );
    }

    #[test]
    fn should_show_the_callers_drafts_as_threads_after_a_draft_submit() {
        // given — one published thread and two drafts: a reply to it, and a
        // fresh comment of the kind `:submit draft` leaves behind
        let _guard = GerritUrlGuard::unset();
        let (backend, _http) = backend_with(
            true,
            vec![
                r#")]}'
                {"src/main.rs": [{"id": "pub", "line": 7, "message": "why?", "unresolved": true,
                                  "patch_set": 2, "author": {"username": "alice"},
                                  "updated": "2013-02-21 11:00:00.000000000"}]}"#,
                r#")]}'
                {"src/main.rs": [
                    {"id": "reply", "in_reply_to": "pub", "line": 7, "message": "because",
                     "unresolved": true, "patch_set": 2, "updated": "2013-02-21 12:00:00.000000000"},
                    {"id": "fresh", "line": 12, "message": "[ISSUE] looks wrong",
                     "unresolved": true, "patch_set": 2,
                     "updated": "2013-02-21 12:30:00.000000000"}
                ]}"#,
            ],
        );
        // when
        let threads = backend.list_review_threads(&details()).expect("threads");
        // then — the reply joins the published thread, the fresh draft opens
        // its own, and both carry the signed-in user and the draft flag
        assert_eq!(threads.len(), 2);
        let published = &threads[0];
        assert_eq!(published.id, "pub");
        assert_eq!(published.comments.len(), 2);
        assert!(!published.comments[0].is_draft);
        assert!(published.comments[1].is_draft);
        assert_eq!(published.comments[1].author.as_deref(), Some("me"));
        let fresh = &threads[1];
        assert_eq!(fresh.id, "fresh");
        assert_eq!(fresh.line, Some(12));
        assert!(fresh.is_active(), "an unresolved draft shows by default");
        assert!(fresh.comments[0].is_draft);
        assert_eq!(fresh.comments[0].author.as_deref(), Some("me"));
    }

    const TWO_DRAFTS: &str = r#")]}'
        {"src/main.rs": [
            {"id": "older", "line": 7, "message": "nit", "patch_set": 1,
             "updated": "2013-02-21 12:00:00.000000000"},
            {"id": "a/b c", "line": 12, "message": "[ISSUE] looks wrong", "patch_set": 2,
             "updated": "2013-02-21 12:30:00.000000000"}
        ]}"#;

    #[test]
    fn should_delete_a_draft_on_the_patch_set_it_was_written_on() {
        // given — the caller has two drafts, one on an earlier patch set
        let _guard = GerritUrlGuard::unset();
        let (backend, http) = backend_with(true, vec![TWO_DRAFTS, ""]);
        // when
        backend
            .delete_draft_comment(&details(), "older")
            .expect("delete");
        // then — the drafts are read once, then the draft is deleted by its own
        // patch set number, not the head
        let calls = http.calls();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].0, "GET");
        assert_eq!(
            calls[0].1,
            "https://gerrit.example.com/a/changes/3965/drafts"
        );
        assert_eq!(calls[1].0, "DELETE");
        assert_eq!(
            calls[1].1,
            "https://gerrit.example.com/a/changes/3965/revisions/1/drafts/older"
        );
    }

    #[test]
    fn should_percent_encode_the_draft_id_in_the_delete_url() {
        // given
        let _guard = GerritUrlGuard::unset();
        let (backend, http) = backend_with(true, vec![TWO_DRAFTS, ""]);
        // when
        backend
            .delete_draft_comment(&details(), "a/b c")
            .expect("delete");
        // then
        assert_eq!(
            http.calls()[1].1,
            "https://gerrit.example.com/a/changes/3965/revisions/2/drafts/a%2Fb%20c"
        );
    }

    #[test]
    fn should_not_delete_an_id_that_is_not_one_of_the_callers_drafts() {
        // given — a published comment's id is not in the drafts listing
        let _guard = GerritUrlGuard::unset();
        let (backend, http) = backend_with(true, vec![TWO_DRAFTS]);
        // when
        let err = backend
            .delete_draft_comment(&details(), "published")
            .expect_err("a published comment is not deletable");
        // then — nothing but the read went out
        assert!(err.to_string().contains("no draft comment published"));
        assert_eq!(http.calls().len(), 1);
        assert_eq!(http.calls()[0].0, "GET");
    }

    #[test]
    fn should_ask_for_credentials_before_deleting_a_draft_anonymously() {
        // given
        let _guard = GerritUrlGuard::unset();
        let (backend, http) = backend_with(false, vec![]);
        // when
        let err = backend
            .delete_draft_comment(&details(), "older")
            .expect_err("anonymous");
        // then
        assert!(err.to_string().contains(USER_ENV_VAR));
        assert!(http.calls().is_empty());
    }

    #[test]
    fn should_surface_a_failed_delete_and_report_the_capability() {
        // given — the DELETE itself is refused after the drafts were read
        let _guard = GerritUrlGuard::unset();
        let fake = Arc::new(FakeHttp::failing_after(true, 1));
        fake.responses.lock().unwrap().push(TWO_DRAFTS.to_string());
        let backend =
            GerritBackend::with_transport(Some(gerrit_repo()), Box::new(Arc::clone(&fake)));
        // when
        let err = backend
            .delete_draft_comment(&details(), "older")
            .expect_err("delete fails");
        // then
        assert!(err.to_string().contains("connection closed"));
        assert!(backend.can_delete_draft_comments());
    }

    #[test]
    fn should_build_the_only_commit_from_the_details_without_a_request() {
        // given
        let (backend, http) = backend_with(true, vec![]);
        let mut pr = details();
        pr.title = "Implement feature X".to_string();
        pr.body = "Longer rationale.".to_string();
        pr.author = Some("alice".to_string());
        // when
        let commits = backend.list_pull_request_commits(&pr).expect("commits");
        // then
        assert!(http.calls().is_empty(), "details already describe it");
        assert_eq!(commits.len(), 1);
        assert_eq!(commits[0].oid, "abc1234");
        assert_eq!(commits[0].summary, "Implement feature X");
        assert_eq!(commits[0].body.as_deref(), Some("Longer rationale."));
        assert_eq!(commits[0].author, "alice");
        // and a subject-only message has no body, an unknown head no commit
        pr.body.clear();
        let commits = backend.list_pull_request_commits(&pr).expect("commits");
        assert_eq!(commits[0].body, None);
        pr.head_sha.clear();
        assert!(backend.list_pull_request_commits(&pr).unwrap().is_empty());
    }

    #[test]
    fn should_diff_a_root_change_against_the_empty_tree() {
        // given — a checkout whose only commit has no parent
        let dir = tempfile::tempdir().expect("tempdir");
        let git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .current_dir(dir.path())
                .args(["-c", "user.name=t", "-c", "user.email=t@t"])
                .args(args)
                .output()
                .expect("git");
            assert!(out.status.success(), "{args:?}");
            String::from_utf8(out.stdout).unwrap()
        };
        git(&["init", "-q"]);
        std::fs::write(dir.path().join("a.txt"), "one\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-q", "-m", "root"]);
        let mut pr = details();
        pr.head_sha = git(&["rev-parse", "HEAD"]).trim().to_string();
        pr.base_sha = EMPTY_TREE_SHA.to_string();
        let (backend, _http) = backend_with(true, vec![]);
        let backend = backend.with_local_checkout(Some(dir.path().to_path_buf()));
        // when
        let patches = backend.get_pull_request_diff(&pr).expect("diff");
        // then
        assert_eq!(patches.len(), 1);
        assert_eq!(patches[0].new_path.as_deref(), Some(Path::new("a.txt")));
        assert_eq!(patches[0].status, crate::model::FileStatus::Added);
    }

    #[test]
    #[cfg(unix)]
    fn should_fetch_a_root_change_ref_and_accept_the_empty_tree_base() {
        // given — a "server" whose only commit is a root, published under the
        // change ref, and a checkout that has never seen it
        let server = tempfile::tempdir().expect("tempdir");
        let checkout = tempfile::tempdir().expect("tempdir");
        let git = |dir: &Path, args: &[&str]| {
            let out = std::process::Command::new("git")
                .current_dir(dir)
                .args(["-c", "user.name=t", "-c", "user.email=t@t"])
                .args(args)
                .output()
                .expect("git");
            assert!(out.status.success(), "{args:?}");
            String::from_utf8(out.stdout).unwrap()
        };
        git(server.path(), &["init", "-q"]);
        std::fs::write(server.path().join("a.txt"), "one\n").unwrap();
        git(server.path(), &["add", "."]);
        git(server.path(), &["commit", "-q", "-m", "root"]);
        let head = git(server.path(), &["rev-parse", "HEAD"])
            .trim()
            .to_string();
        git(
            server.path(),
            &["update-ref", "refs/changes/65/3965/2", head.as_str()],
        );
        // The remote URL is a Gerrit SSH URL (so it is recognised). Its
        // transport is a stub that serves the command from the local "server"
        // directory, so nothing touches a network. (`url.<x>.insteadOf` is no
        // use: libgit2 reports the rewritten URL, which no longer parses.)
        git(checkout.path(), &["init", "-q"]);
        git(
            checkout.path(),
            &[
                "remote",
                "add",
                "origin",
                "ssh://gerrit.example.com:29418/platform/base",
            ],
        );
        let stub = server.path().join("stub-ssh.sh");
        std::fs::write(
            &stub,
            format!(
                "#!/bin/sh\nfor last; do :; done\n\
                 exec sh -c \"$(printf '%s' \"$last\" | sed \"s#/platform/base#{}/.git#\")\"\n",
                server.path().display()
            ),
        )
        .unwrap();
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let _ssh_guard = SshEnvGuard::set(&stub);
        let mut pr = details();
        pr.head_sha = head;
        pr.base_sha = EMPTY_TREE_SHA.to_string();
        let (backend, _http) = backend_with(true, vec![]);
        let backend = backend.with_local_checkout(Some(checkout.path().to_path_buf()));
        // when
        let patches = backend.get_pull_request_diff(&pr).expect("diff");
        // then — the fetch ran and the root base did not make it fail
        assert_eq!(patches.len(), 1);
        assert_eq!(patches[0].new_path.as_deref(), Some(Path::new("a.txt")));
    }

    #[test]
    fn should_not_ask_for_drafts_when_reading_anonymously() {
        // given
        let _guard = GerritUrlGuard::unset();
        let (backend, http) = backend_with(false, vec![")]}'\n{}"]);
        // when
        let threads = backend.list_review_threads(&details()).expect("threads");
        let summaries = backend
            .list_review_summaries(&details())
            .expect("summaries");
        // then — an anonymous reader has no drafts, and Gerrit would say 403
        assert!(threads.is_empty());
        assert!(summaries.is_empty());
        let calls = http.calls();
        assert_eq!(calls.len(), 1);
        assert_eq!(
            calls[0].1,
            "https://gerrit.example.com/changes/3965/comments"
        );
    }

    #[test]
    fn should_show_a_patch_set_level_draft_as_a_pending_review_summary() {
        // given — where `:submit draft` puts the review body
        let _guard = GerritUrlGuard::unset();
        let (backend, http) = backend_with(
            true,
            vec![
                r#")]}'
                {"/PATCHSET_LEVEL": [{"id": "body", "message": "Overall fine", "patch_set": 2,
                                      "updated": "2013-02-21 12:00:00.000000000"}],
                 "src/main.rs": [{"id": "inline", "line": 3, "message": "nit", "patch_set": 2,
                                  "updated": "2013-02-21 12:00:00.000000000"}]}"#,
            ],
        );
        // when
        let summaries = backend
            .list_review_summaries(&details())
            .expect("summaries");
        // then — only the patch-set-level draft; inline ones are threads
        assert_eq!(
            http.calls()[0].1,
            "https://gerrit.example.com/a/changes/3965/drafts"
        );
        assert_eq!(summaries.len(), 1);
        assert_eq!(summaries[0].id, "body");
        assert_eq!(summaries[0].body, "Overall fine");
        assert_eq!(summaries[0].author.as_deref(), Some("me"));
        assert_eq!(summaries[0].state, RemoteReviewState::Pending);
    }

    #[test]
    fn should_read_patch_set_numbers_off_the_change_ref() {
        assert_eq!(patch_set_from_ref("refs/changes/65/3965/2"), 2);
        assert_eq!(patch_set_from_ref("refs/changes/65/3965"), 0);
        assert_eq!(patch_set_from_ref("refs/changes/01/3965/2"), 0);
        assert_eq!(patch_set_from_ref("main"), 0);
    }

    #[test]
    fn should_fetch_file_content_by_project_and_commit() {
        // given — a request with no local checkout to read the blob from
        let _guard = GerritUrlGuard::unset();
        let (backend, http) = backend_with(true, vec![&BASE64.encode("one\ntwo\nthree\n")]);
        let request = ForgeFileLinesRequest {
            repository: gerrit_repo(),
            base_sha: "def5678".to_string(),
            head_sha: "abc1234".to_string(),
            path: PathBuf::from("src/deep/main.rs"),
            status: crate::model::FileStatus::Modified,
            side: crate::forge::traits::ForgeFileSide::Head,
            start_line: 1,
            end_line: 2,
        };
        // when
        let lines = backend.fetch_file_lines(request).expect("lines");
        // then — the project/commit shape, with both paths fully encoded
        assert_eq!(
            http.calls()[0].1,
            "https://gerrit.example.com/a/projects/platform%2Fbase/commits/abc1234\
             /files/src%2Fdeep%2Fmain.rs/content"
        );
        assert_eq!(lines.len(), 2);
    }

    #[test]
    fn backend_is_send_and_sync() {
        // `fetch_pr_data` shares the backend across scoped threads.
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<GerritBackend>();
    }

    #[test]
    fn should_refuse_to_submit_without_credentials() {
        // given
        let (backend, _http) = backend_with(false, vec![]);
        // when
        let error = backend
            .create_review(
                &details(),
                CreateReviewRequest {
                    event: SubmitEvent::Comment,
                    commit_id: "abc1234",
                    base_commit_id: None,
                    body: "hi",
                    comments: &[],
                },
            )
            .expect_err("should refuse");
        // then
        assert!(
            error.to_string().contains(USER_ENV_VAR),
            "unexpected error: {error}"
        );
    }

    #[test]
    fn should_read_file_content_through_the_trait_byte_faithfully() {
        // given — the editor calls `fetch_file_content`, not `fetch_file_lines`
        let _guard = GerritUrlGuard::unset();
        let (backend, http) = backend_with(true, vec![&BASE64.encode("a\tb\n\tc\n")]);
        let request = ForgeFileLinesRequest {
            repository: gerrit_repo(),
            base_sha: "def5678".to_string(),
            head_sha: "abc1234".to_string(),
            path: PathBuf::from("src/a.rs"),
            status: crate::model::FileStatus::Modified,
            side: crate::forge::traits::ForgeFileSide::Head,
            start_line: 0,
            end_line: 0,
        };
        let backend: &dyn ForgeBackend = &backend;
        // when
        let content = backend.fetch_file_content(request).expect("content");
        // then — tabs are not expanded
        assert_eq!(content, "a\tb\n\tc\n");
        assert_eq!(http.calls().len(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn should_encode_a_unix_backslash_in_a_gerrit_path() {
        assert_eq!(encode_path("src/a\\b.rs"), "src%2Fa%5Cb.rs");
        assert_eq!(
            forge_path(Path::new("src/a\\b.rs")),
            "src/a\\b.rs".to_string()
        );
    }

    // ---- tuicr pr with no target ----

    const CHANGE_ID: &str = "I8473b95934b5732ac55d26311a706c9c2bde9940";

    #[test]
    fn should_read_the_last_change_id_trailer() {
        let message = format!(
            "Fix it\n\nbody\n\nChange-Id: Iaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\nChange-Id: {CHANGE_ID}\n"
        );
        assert_eq!(change_id_from_message(&message).as_deref(), Some(CHANGE_ID));
    }

    #[test]
    fn should_reject_missing_or_malformed_change_ids() {
        for message in [
            "Fix it\n",
            "Fix it\n\nChange-Id: nope\n",
            "Fix it\n\nChange-Id: I8473b95934b5732ac55d26311a706c9c2bde994\n",
            "Fix it\n\nChange-Id: I8473b95934b5732ac55d26311a706c9c2bde99zz+x\n",
        ] {
            assert_eq!(change_id_from_message(message), None, "{message:?}");
        }
    }

    fn checkout_with_head_message(message: &str) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for args in [
            vec!["init", "-q"],
            vec![
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.com",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                message,
            ],
        ] {
            let status = std::process::Command::new("git")
                .args(&args)
                .current_dir(dir.path())
                .status()
                .unwrap();
            assert!(status.success(), "git {args:?}");
        }
        dir
    }

    #[test]
    fn should_find_the_change_for_the_head_change_id() {
        let checkout = checkout_with_head_message(&format!("Fix it\n\nChange-Id: {CHANGE_ID}"));
        let (backend, fake) = backend_with(true, vec![r#"[{"_number": 3965}]"#]);
        let backend = backend.with_local_checkout(Some(checkout.path().to_path_buf()));

        let number = backend
            .find_pull_request_for_branch(&gerrit_repo(), "topic")
            .unwrap();

        assert_eq!(number, 3965);
        let calls = fake.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert!(
            calls[0].1.contains(&format!(
                "/changes/?q=change:{CHANGE_ID}+project:platform/base+status:open"
            )),
            "{}",
            calls[0].1
        );
    }

    #[test]
    fn should_error_when_no_open_change_has_the_head_change_id() {
        let checkout = checkout_with_head_message(&format!("Fix it\n\nChange-Id: {CHANGE_ID}"));
        let (backend, _fake) = backend_with(true, vec!["[]"]);
        let backend = backend.with_local_checkout(Some(checkout.path().to_path_buf()));

        let err = backend
            .find_pull_request_for_branch(&gerrit_repo(), "topic")
            .unwrap_err()
            .to_string();
        assert!(err.contains("No open pull request found"), "{err}");
    }

    #[test]
    fn should_explain_a_head_commit_without_a_change_id() {
        let checkout = checkout_with_head_message("No trailer here");
        let (backend, fake) = backend_with(true, vec![]);
        let backend = backend.with_local_checkout(Some(checkout.path().to_path_buf()));

        let err = backend
            .find_pull_request_for_branch(&gerrit_repo(), "topic")
            .unwrap_err()
            .to_string();
        assert!(err.contains("no Change-Id trailer"), "{err}");
        assert!(fake.calls.lock().unwrap().is_empty());
    }

    #[test]
    fn should_need_a_checkout_to_find_the_change() {
        let (backend, _fake) = backend_with(true, vec![]);
        let err = backend
            .find_pull_request_for_branch(&gerrit_repo(), "topic")
            .unwrap_err()
            .to_string();
        assert!(err.contains("local clone"), "{err}");
    }

    // ---- set_draft_state ----

    #[test]
    fn should_post_ready_when_marking_a_wip_change_ready() {
        let (backend, fake) = backend_with(true, vec![""]);
        backend.set_draft_state(&details(), false).unwrap();
        let calls = fake.calls();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].0, "POST");
        assert!(
            calls[0].1.ends_with("/a/changes/3965/ready"),
            "{}",
            calls[0].1
        );
    }

    #[test]
    fn should_post_wip_when_converting_to_draft() {
        let (backend, fake) = backend_with(true, vec![""]);
        backend.set_draft_state(&details(), true).unwrap();
        assert!(fake.calls()[0].1.ends_with("/a/changes/3965/wip"));
    }

    #[test]
    fn should_require_credentials_to_change_wip_state() {
        let (backend, fake) = backend_with(false, vec![]);
        let err = backend.set_draft_state(&details(), false).unwrap_err();
        assert!(err.to_string().contains("needs credentials"), "{err}");
        assert!(fake.calls().is_empty());
    }

    #[test]
    fn should_explain_owner_only_when_gerrit_forbids_the_toggle() {
        struct Forbidden;
        impl GerritHttp for Forbidden {
            fn username(&self) -> Option<&str> {
                Some("me")
            }
            fn request(&self, _: &str, _: &str, _: Option<&str>) -> GerritHttpResult<String> {
                Err(GerritHttpError::Forbidden(
                    "not permitted: toggle work in progress state".to_string(),
                ))
            }
        }
        let backend = GerritBackend::with_transport(Some(gerrit_repo()), Box::new(Forbidden));
        let err = backend.set_draft_state(&details(), false).unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("only the change owner"), "{msg}");
        assert!(msg.contains("not permitted"), "{msg}");
    }

    #[test]
    fn should_blame_credentials_not_ownership_when_gerrit_rejects_them() {
        struct Unauthorized;
        impl GerritHttp for Unauthorized {
            fn username(&self) -> Option<&str> {
                Some("me")
            }
            fn request(&self, _: &str, _: &str, _: Option<&str>) -> GerritHttpResult<String> {
                Err(GerritHttpError::Auth("Unauthorized".to_string()))
            }
        }
        let backend = GerritBackend::with_transport(Some(gerrit_repo()), Box::new(Unauthorized));
        let err = backend.set_draft_state(&details(), false).unwrap_err();
        let msg = err.to_string();
        assert!(!msg.contains("change owner"), "{msg}");
        assert!(msg.contains("HTTP Credentials"), "{msg}");
    }
}
