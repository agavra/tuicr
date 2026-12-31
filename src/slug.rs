//! Deterministic identifiers for review targets.
//!
//! A `Slug` is the agent-facing identity for a review session. Repository and
//! pull-request slugs are human-readable. A single-file review encodes its
//! canonical local path as a stable, fixed-width token that fits the slug
//! grammar.
//!
//! Grammar:
//!
//! - Local: `[<owner>/]<repo>@<anchor>/<source>`
//! - PR:    `gh:<owner>/<repo>/pr/<number>`
//!
//! `<owner>` may itself contain `/`, because some forges put a multi-segment
//! namespace there: Azure DevOps repos live under
//! `organization/project/repository`, so their owner is `org/project` (the
//! packing [`crate::forge::traits::ForgeRepository::azure`] uses), and GitLab
//! groups nest. In both grammars the repo is the last segment before `@` /
//! `/pr/`.
//!
//! Where `<anchor>` is either a sanitized branch/bookmark name (no `/`) or
//! `~<short-token>` for detached, anonymous, or synthetic targets, and
//! `<source>` is one of the diff-source variants (`worktree/<head>`,
//! `staged/<head>`, `unstaged/<head>`, `staged-and-unstaged/<head>`,
//! `pristine`, `file/<target-hash>`, `commits/<base>..<head>`, etc.).
//!
//! The "live" working-tree sources (`worktree`, `staged`, `unstaged`,
//! `staged-and-unstaged`) embed the short SHA of the current HEAD so that a
//! new commit on the same branch produces a fresh session instead of
//! resurrecting stale comments tied to the previous HEAD.

use std::fmt;
use std::path::Path;
use std::str::FromStr;

use git2::Repository;

use crate::forge::parse_any_remote_url_by_hostname;
use crate::forge::traits::{ForgeKind, PrSessionKey};
use crate::model::review::SessionDiffSource;

const SHORT_SHA_LEN: usize = 7;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Slug {
    Local(LocalSlug),
    Pr(PrSlug),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct LocalSlug {
    pub owner: Option<String>,
    pub repo: String,
    pub anchor: SlugAnchor,
    pub source: SlugSource,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PrSlug {
    pub forge: ForgeKind,
    pub owner: String,
    pub repo: String,
    pub number: u64,
    /// Normalized forge host, present only when it is not the forge's default
    /// host (always for Gerrit). Rendered as a trailing `@<host>` so the same
    /// `owner/repo#N` on two hosts never shares a slug.
    pub host: Option<String>,
}

impl PrSlug {
    /// The slug as legacy (host-unaware) sessions are keyed.
    pub fn hostless(&self) -> PrSlug {
        PrSlug {
            host: None,
            ..self.clone()
        }
    }
}

/// The ONLY host normalizer for session identity: lowercase, trailing dots
/// trimmed, any port kept verbatim. `www.github.com` is not aliased.
pub fn normalized_host(host: &str) -> String {
    host.to_ascii_lowercase().trim_end_matches('.').to_string()
}

/// The forge's public default host, which keeps unqualified slugs.
pub fn default_host(kind: ForgeKind) -> Option<&'static str> {
    match kind {
        ForgeKind::GitHub => Some("github.com"),
        ForgeKind::GitLab => Some("gitlab.com"),
        ForgeKind::Gitea => Some("gitea.com"),
        ForgeKind::Bitbucket => Some("bitbucket.org"),
        ForgeKind::AzureDevOps => Some("dev.azure.com"),
        ForgeKind::Gerrit => None,
    }
}

/// Short forge code used in slugs (`gh`, `gl`, ...).
pub fn forge_code(kind: ForgeKind) -> &'static str {
    match kind {
        ForgeKind::GitHub => "gh",
        ForgeKind::GitLab => "gl",
        ForgeKind::Gitea => "gt",
        ForgeKind::Bitbucket => "bb",
        ForgeKind::AzureDevOps => "az",
        ForgeKind::Gerrit => "ge",
    }
}

/// Two keys name the same pull request (head ignored) when forge, owner, repo,
/// number and the normalized host agree. Never compare raw
/// `ForgeRepository`s for identity: persisted hosts keep their raw bytes.
pub fn same_pr_identity(a: &PrSessionKey, b: &PrSessionKey) -> bool {
    a.number == b.number
        && a.repository.kind == b.repository.kind
        && a.repository.owner == b.repository.owner
        && a.repository.name == b.repository.name
        && normalized_host(&a.repository.host) == normalized_host(&b.repository.host)
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum SlugAnchor {
    /// Named branch/bookmark. Slashes are sanitized to `-` at construction
    /// time so the anchor segment never contains `/`.
    Branch(String),
    /// Unnamed target token. A short commit/change identifier for VCS reviews,
    /// or a short synthetic identity for file reviews, without the leading
    /// `~`.
    Anonymous(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum SlugSource {
    /// Live working-tree diff. Carries the short SHA of HEAD so committing
    /// produces a new slug (and therefore a new persisted session).
    Worktree(String),
    Staged(String),
    Unstaged(String),
    StagedAndUnstaged(String),
    File(String),
    Pristine,
    Commits(CommitRange),
    WorktreeAndCommits(CommitRange),
    StagedUnstagedAndCommits(CommitRange),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CommitRange {
    pub base: String,
    pub head: String,
}

// ----- Display -----

impl fmt::Display for Slug {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Slug::Local(s) => s.fmt(f),
            Slug::Pr(s) => s.fmt(f),
        }
    }
}

impl fmt::Display for LocalSlug {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(owner) = &self.owner {
            write!(f, "{}/{}@{}/{}", owner, self.repo, self.anchor, self.source)
        } else {
            write!(f, "{}@{}/{}", self.repo, self.anchor, self.source)
        }
    }
}

impl fmt::Display for PrSlug {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}:{}/{}/pr/{}",
            forge_code(self.forge),
            self.owner,
            self.repo,
            self.number
        )?;
        if let Some(host) = &self.host {
            write!(f, "@{host}")?;
        }
        Ok(())
    }
}

impl fmt::Display for SlugAnchor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SlugAnchor::Branch(name) => f.write_str(name),
            SlugAnchor::Anonymous(token) => write!(f, "~{token}"),
        }
    }
}

impl fmt::Display for SlugSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SlugSource::Worktree(head) => write!(f, "worktree/{head}"),
            SlugSource::Staged(head) => write!(f, "staged/{head}"),
            SlugSource::Unstaged(head) => write!(f, "unstaged/{head}"),
            SlugSource::StagedAndUnstaged(head) => write!(f, "staged-and-unstaged/{head}"),
            SlugSource::File(identity) => write!(f, "file/{identity}"),
            SlugSource::Pristine => f.write_str("pristine"),
            SlugSource::Commits(r) => write!(f, "commits/{}..{}", r.base, r.head),
            SlugSource::WorktreeAndCommits(r) => {
                write!(f, "worktree-and-commits/{}..{}", r.base, r.head)
            }
            SlugSource::StagedUnstagedAndCommits(r) => {
                write!(f, "staged-and-unstaged-and-commits/{}..{}", r.base, r.head)
            }
        }
    }
}

// ----- Parsing -----

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum SlugParseError {
    #[error("empty slug")]
    Empty,
    #[error("invalid slug shape: {0}")]
    InvalidShape(String),
    #[error("unknown diff source: {0}")]
    UnknownSource(String),
    #[error("invalid PR number: {0}")]
    InvalidPrNumber(String),
    #[error("unknown forge kind: {0}")]
    UnknownForge(String),
    #[error("missing or malformed commit range")]
    MissingRange,
}

impl FromStr for Slug {
    type Err = SlugParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        if s.is_empty() {
            return Err(SlugParseError::Empty);
        }
        // Valid local slugs can contain colons in a checkout name or anchor.
        // A PR slug with a host suffix has no source after the suffix.
        if let Some((kind, rest)) = s.split_once(':') {
            if let Ok(local) = parse_local(s) {
                return Ok(Slug::Local(local));
            }
            let forge = match kind {
                "gh" => ForgeKind::GitHub,
                "gl" => ForgeKind::GitLab,
                "gt" => ForgeKind::Gitea,
                "bb" => ForgeKind::Bitbucket,
                "az" => ForgeKind::AzureDevOps,
                "ge" => ForgeKind::Gerrit,
                other => return Err(SlugParseError::UnknownForge(other.to_string())),
            };
            return parse_pr(forge, rest).map(Slug::Pr);
        }
        parse_local(s).map(Slug::Local)
    }
}

fn parse_pr(forge: ForgeKind, rest: &str) -> Result<PrSlug, SlugParseError> {
    // Shape: `<owner>/<repo>/pr/<number>`. `<owner>` may itself contain
    // slashes (GitLab subgroups, Azure DevOps `org/project`), so anchor on the
    // trailing `pr/<number>` and treat everything before `<repo>` as the owner.
    let parts: Vec<&str> = rest.split('/').collect();
    let n = parts.len();
    if n < 4 || parts[n - 2] != "pr" {
        return Err(SlugParseError::InvalidShape(rest.to_string()));
    }
    // A host suffix (`42@ghe.internal:443`) may hold `:` or `[::1]`; hosts
    // cannot contain `/`, so only the last segment carries it.
    let (number_text, host) = match parts[n - 1].split_once('@') {
        Some((number, host)) if !host.is_empty() => (number, Some(normalized_host(host))),
        Some(_) => return Err(SlugParseError::InvalidShape(rest.to_string())),
        None => (parts[n - 1], None),
    };
    let number: u64 = number_text
        .parse()
        .map_err(|_| SlugParseError::InvalidPrNumber(number_text.to_string()))?;
    let repo = parts[n - 3];
    let owner = parts[..n - 3].join("/");
    if owner.is_empty() || repo.is_empty() {
        return Err(SlugParseError::InvalidShape(rest.to_string()));
    }
    Ok(PrSlug {
        forge,
        owner,
        repo: repo.to_string(),
        number,
        host,
    })
}

fn parse_local(s: &str) -> Result<LocalSlug, SlugParseError> {
    let (project, rest) = s
        .split_once('@')
        .ok_or_else(|| SlugParseError::InvalidShape(s.to_string()))?;

    let RepoCoordinate { owner, repo } = RepoCoordinate::from_local_project(project)
        .ok_or_else(|| SlugParseError::InvalidShape(s.to_string()))?;

    let (anchor_str, source_str) = rest
        .split_once('/')
        .ok_or_else(|| SlugParseError::InvalidShape(s.to_string()))?;

    let anchor = if let Some(sha) = anchor_str.strip_prefix('~') {
        if sha.is_empty() {
            return Err(SlugParseError::InvalidShape(s.to_string()));
        }
        SlugAnchor::Anonymous(sha.to_string())
    } else {
        if anchor_str.is_empty() {
            return Err(SlugParseError::InvalidShape(s.to_string()));
        }
        SlugAnchor::Branch(anchor_str.to_string())
    };

    let source = parse_source(source_str)?;

    Ok(LocalSlug {
        owner,
        repo,
        anchor,
        source,
    })
}

fn parse_source(s: &str) -> Result<SlugSource, SlugParseError> {
    // The compound `*-and-commits/<range>` sources must be matched before the
    // simple `worktree/<head>` / `staged-and-unstaged/<head>` variants because
    // their prefixes overlap (e.g. `staged-and-unstaged-and-commits/` starts
    // with `staged-and-unstaged/`).
    if let Some(range) = s.strip_prefix("commits/") {
        return Ok(SlugSource::Commits(parse_range(range)?));
    }
    if let Some(range) = s.strip_prefix("worktree-and-commits/") {
        return Ok(SlugSource::WorktreeAndCommits(parse_range(range)?));
    }
    if let Some(range) = s.strip_prefix("staged-and-unstaged-and-commits/") {
        return Ok(SlugSource::StagedUnstagedAndCommits(parse_range(range)?));
    }
    if s == "pristine" {
        return Ok(SlugSource::Pristine);
    }
    if let Some(identity) = s.strip_prefix("file/") {
        return live_source(identity, s, SlugSource::File);
    }
    if let Some(head) = s.strip_prefix("worktree/") {
        return live_source(head, s, SlugSource::Worktree);
    }
    if let Some(head) = s.strip_prefix("staged-and-unstaged/") {
        return live_source(head, s, SlugSource::StagedAndUnstaged);
    }
    if let Some(head) = s.strip_prefix("staged/") {
        return live_source(head, s, SlugSource::Staged);
    }
    if let Some(head) = s.strip_prefix("unstaged/") {
        return live_source(head, s, SlugSource::Unstaged);
    }
    Err(SlugParseError::UnknownSource(s.to_string()))
}

fn live_source(
    head: &str,
    full: &str,
    ctor: fn(String) -> SlugSource,
) -> Result<SlugSource, SlugParseError> {
    if head.is_empty() || head.contains('/') {
        return Err(SlugParseError::UnknownSource(full.to_string()));
    }
    Ok(ctor(head.to_string()))
}

fn parse_range(s: &str) -> Result<CommitRange, SlugParseError> {
    let (base, head) = s.split_once("..").ok_or(SlugParseError::MissingRange)?;
    if base.is_empty() || head.is_empty() {
        return Err(SlugParseError::MissingRange);
    }
    Ok(CommitRange {
        base: base.to_string(),
        head: head.to_string(),
    })
}

// ----- Helpers -----

/// Sanitize a branch/bookmark name for use as a slug anchor segment. Replaces
/// `/` with `-`. Lossy: `feature/login` and `feature-login` collapse to the
/// same anchor; in practice collisions are rare.
pub fn sanitize_ref(name: &str) -> String {
    name.replace('/', "-")
}

/// Take the first `SHORT_SHA_LEN` chars of a SHA. Shorter inputs pass through.
pub fn short_sha(sha: &str) -> String {
    sha.chars().take(SHORT_SHA_LEN).collect()
}

// ----- Derivation from a PR session key -----

impl From<&PrSessionKey> for Slug {
    fn from(key: &PrSessionKey) -> Self {
        Slug::Pr(PrSlug {
            forge: key.repository.kind,
            owner: key.repository.owner.clone(),
            repo: key.repository.name.clone(),
            number: key.number,
            host: Some(normalized_host(&key.repository.host))
                .filter(|host| Some(host.as_str()) != default_host(key.repository.kind)),
        })
    }
}

// ----- Repository coordinate -----

/// The repository half of a session identity: `owner/repo`, with the owner
/// optional for local checkouts that have no `origin` remote.
///
/// This is the unit `tuicr review list --repo` matches on. Because every slug
/// — local or PR — carries the same coordinate, one selector pulls in both a
/// checkout's local sessions and the forge PR sessions for the same repo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoCoordinate {
    pub owner: Option<String>,
    pub repo: String,
}

impl RepoCoordinate {
    /// The coordinate a slug belongs to.
    pub fn from_slug(slug: &Slug) -> Self {
        match slug {
            Slug::Local(local) => Self {
                owner: local.owner.clone(),
                repo: local.repo.clone(),
            },
            Slug::Pr(pr) => Self {
                owner: Some(pr.owner.clone()),
                repo: pr.repo.clone(),
            },
        }
    }

    // The saved anchor disambiguates legacy slugs: both the project and the
    // branch can contain @. The project keeps the name it had at save time.
    pub(crate) fn from_local_slug(slug: &str, anchor: &str) -> Option<Self> {
        let marker = format!("@{anchor}/");
        let (project, source) = slug.rsplit_once(&marker)?;
        parse_source(source).ok()?;
        Self::from_local_project(project)
    }

    fn from_local_project(project: &str) -> Option<Self> {
        // The owner can span several path segments. The final segment is the repo.
        let (owner, repo) = match project.rsplit_once('/') {
            Some((owner, repo)) if !owner.is_empty() => (Some(owner.to_string()), repo),
            Some(_) => return None,
            None => (None, project),
        };
        (!repo.is_empty()).then(|| Self {
            owner,
            repo: repo.to_string(),
        })
    }

    /// The coordinate of a local checkout, from its `origin` remote (falling
    /// back to the directory name with no owner).
    pub fn from_repo_path(repo_path: &Path) -> Option<Self> {
        let (owner, repo) = resolve_owner_repo(repo_path).ok()?;
        Some(Self { owner, repo })
    }

    /// Parse a user-supplied repo selector: `owner/repo`, `host/owner/repo`,
    /// `forge:host/owner/repo`, or an HTTPS / SSH / SCP URL. The last two path
    /// segments become `owner/repo`; a lone segment yields a repo with no
    /// owner. A trailing `.git` is stripped.
    ///
    /// A selector whose host a forge parser recognizes keeps that forge's whole
    /// multi-segment owner instead, so `dev.azure.com/org/project/_git/repo`
    /// matches that repo's `az:` PR sessions. The bare `org/project/repo` form
    /// is indistinguishable from `host/owner/repo` and falls back to the
    /// generic rule.
    pub fn parse(input: &str) -> Option<Self> {
        let trimmed = input.trim();
        let without_forge = trimmed.strip_prefix("forge:").unwrap_or(trimmed);
        // `forge:<host>/<owner…>/<repo>` is the path tuicr itself writes for a
        // PR session, and the owner may span several segments (Azure
        // `org/project`, GitLab subgroups, nested Gerrit projects).
        // Tried first: hostname parsers would strip e.g. Gerrit's `a/` prefix.
        if without_forge.len() < trimmed.len()
            && !without_forge.contains("/_git/")
            && let Some(coord) = Self::parse_forge_path(without_forge)
        {
            return Some(coord);
        }
        let scp_repo = scp_repository_selector(without_forge);
        if !without_forge.contains('/') && scp_repo.is_none() {
            let repo = without_forge.strip_suffix(".git").unwrap_or(without_forge);
            return (!repo.is_empty()).then(|| Self {
                owner: None,
                repo: repo.to_string(),
            });
        }
        if let Some(repo) = parse_any_remote_url_by_hostname(without_forge) {
            return Some(Self {
                owner: Some(repo.owner),
                repo: repo.name,
            });
        }
        let normalized = if let Some((host, path)) = scp_repo {
            format!("{host}/{path}")
        } else if let Some((_, url)) = without_forge.split_once("://") {
            let (authority, path) = url.split_once('/')?;
            let host = authority
                .rsplit_once('@')
                .map_or(authority, |(_, host)| host);
            format!("{host}/{path}")
        } else {
            without_forge.to_string()
        };
        let segments: Vec<&str> = normalized
            .trim_matches('/')
            .split('/')
            .filter(|seg| !seg.is_empty())
            .collect();
        let repo_raw = segments.last()?;
        let repo = repo_raw.strip_suffix(".git").unwrap_or(repo_raw);
        if repo.is_empty() {
            return None;
        }
        let owner = (segments.len() >= 2).then(|| segments[segments.len() - 2].to_string());
        Some(Self {
            owner,
            repo: repo.to_string(),
        })
    }

    fn parse_forge_path(path: &str) -> Option<Self> {
        let segments: Vec<&str> = path.split('/').filter(|seg| !seg.is_empty()).collect();
        if segments.len() < 3 || path.contains("://") {
            return None;
        }
        let repo = segments[segments.len() - 1];
        let repo = repo.strip_suffix(".git").unwrap_or(repo);
        if repo.is_empty() {
            return None;
        }
        Some(Self {
            owner: Some(segments[1..segments.len() - 1].join("/")),
            repo: repo.to_string(),
        })
    }

    /// Whether `candidate` belongs to the repo this coordinate names. Repo
    /// names compare case-insensitively; owners are compared only when both
    /// sides have one, so a checkout without a remote still matches an
    /// `owner/repo` selector by repo name.
    pub fn matches(&self, candidate: &RepoCoordinate) -> bool {
        if !self.repo.eq_ignore_ascii_case(&candidate.repo) {
            return false;
        }
        match (self.owner.as_deref(), candidate.owner.as_deref()) {
            (Some(target), Some(actual)) => target.eq_ignore_ascii_case(actual),
            _ => true,
        }
    }
}

// ----- Derivation from local session inputs -----

#[derive(Debug, thiserror::Error)]
pub enum SlugDeriveError {
    #[error("cannot determine repo name from path {0}")]
    NoRepoName(String),
    #[error("commit range required for diff source {0:?} but missing")]
    MissingCommitRange(SessionDiffSource),
    #[error("PullRequest diff source has no local slug")]
    PullRequestNotLocal,
}

/// Resolve the `(owner, repo)` pair for a local repo from its remote `origin`
/// URL. Falls back to the directory name (no owner) when the origin URL is
/// missing or unparseable.
pub fn resolve_owner_repo(repo_path: &Path) -> Result<(Option<String>, String), SlugDeriveError> {
    if let Ok(repo) = Repository::discover(repo_path)
        && let Some((owner, name)) = origin_owner_repo(&repo)
    {
        return Ok((Some(owner), name));
    }
    let name = repo_path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .ok_or_else(|| SlugDeriveError::NoRepoName(repo_path.display().to_string()))?;
    Ok((None, name))
}

// A lone segment with a colon can be a checkout name. An SSH user or
// a repository path with slashes makes the SCP form explicit.
pub(crate) fn scp_repository_selector(input: &str) -> Option<(&str, &str)> {
    let (host, path) = crate::forge::remote_url::parse_scp_like_remote(input)?;
    let (authority, _) = input.split_once(':')?;
    (authority.contains('@') || path.contains('/')).then_some((host, path))
}

fn origin_owner_repo(repo: &Repository) -> Option<(String, String)> {
    let remote = repo.find_remote("origin").ok()?;
    let url = remote.url()?;
    parse_remote_owner_repo(url)
}

/// Remote-URL parser. Handles HTTPS, SCP-style SSH (`git@host:path`), and SSH
/// scheme URLs. Takes the last two path segments as `owner/repo` unless a
/// forge's own parser recognizes the host and knows better. Strips a trailing
/// `.git`.
fn parse_remote_owner_repo(remote_url: &str) -> Option<(String, String)> {
    // Some forges put a multi-segment namespace in the owner, which the
    // last-two-segments rule below truncates: an Azure DevOps remote is
    // `host/org/project/_git/repo` (HTTPS) or `v3/org/project/repo` (SSH), so
    // it would yield `_git` / `project`. Ask the forge layer first — it packs
    // the owner exactly as PR sessions do; otherwise the two halves of a
    // session identity disagree and `review list` in such a checkout hides
    // that repo's PR sessions.
    if let Some(repo) = parse_any_remote_url_by_hostname(remote_url) {
        return Some((repo.owner, repo.name));
    }

    let url = remote_url.trim();
    if let Some(rest) = url.strip_prefix("https://") {
        parse_path_segments(rest)
    } else if let Some(rest) = url.strip_prefix("http://") {
        parse_path_segments(rest)
    } else if let Some(rest) = url.strip_prefix("ssh://") {
        parse_path_segments(rest)
    } else if let Some((_, rest)) = url.split_once('@') {
        let normalized = rest.replacen(':', "/", 1);
        parse_path_segments(&normalized)
    } else {
        parse_path_segments(url)
    }
}

fn parse_path_segments(s: &str) -> Option<(String, String)> {
    let (_, path) = s.split_once('/')?;
    let mut segments: Vec<&str> = path
        .trim_matches('/')
        .split('/')
        .filter(|seg| !seg.is_empty())
        .collect();
    let repo_seg = segments.pop()?;
    let owner_seg = segments.pop()?;
    let repo = repo_seg.strip_suffix(".git").unwrap_or(repo_seg);
    if owner_seg.is_empty() || repo.is_empty() {
        return None;
    }
    Some((owner_seg.to_string(), repo.to_string()))
}

/// Build a `LocalSlug` from session inputs. The `owner_repo` pair is taken
/// pre-resolved (see [`resolve_owner_repo`]) so that the build step itself is
/// pure and testable without git I/O.
pub fn build_local_slug(
    owner_repo: (Option<String>, String),
    branch_name: Option<&str>,
    head_commit: &str,
    diff_source: SessionDiffSource,
    commit_range: Option<&[String]>,
) -> Result<LocalSlug, SlugDeriveError> {
    let (owner, repo) = owner_repo;
    let anchor = match branch_name {
        Some(name) => SlugAnchor::Branch(sanitize_ref(name)),
        None => SlugAnchor::Anonymous(short_sha(head_commit)),
    };
    let source = build_source(diff_source, head_commit, commit_range)?;
    Ok(LocalSlug {
        owner,
        repo,
        anchor,
        source,
    })
}

fn build_source(
    diff_source: SessionDiffSource,
    head_commit: &str,
    commit_range: Option<&[String]>,
) -> Result<SlugSource, SlugDeriveError> {
    let live_head = || live_head_token(head_commit);
    match diff_source {
        SessionDiffSource::WorkingTree => Ok(SlugSource::Worktree(live_head())),
        SessionDiffSource::Staged => Ok(SlugSource::Staged(live_head())),
        SessionDiffSource::Unstaged => Ok(SlugSource::Unstaged(live_head())),
        SessionDiffSource::StagedAndUnstaged => Ok(SlugSource::StagedAndUnstaged(live_head())),
        SessionDiffSource::File => Ok(SlugSource::File(head_commit.to_string())),
        SessionDiffSource::Pristine => Ok(SlugSource::Pristine),
        SessionDiffSource::CommitRange => {
            Ok(SlugSource::Commits(range_from(commit_range, diff_source)?))
        }
        SessionDiffSource::WorkingTreeAndCommits => Ok(SlugSource::WorktreeAndCommits(range_from(
            commit_range,
            diff_source,
        )?)),
        SessionDiffSource::StagedUnstagedAndCommits => Ok(SlugSource::StagedUnstagedAndCommits(
            range_from(commit_range, diff_source)?,
        )),
        SessionDiffSource::PullRequest => Err(SlugDeriveError::PullRequestNotLocal),
    }
}

/// Token used in the slug source segment to identify HEAD for live diff
/// sources. Short SHA when available; `none` for an unborn HEAD (empty
/// commit) so the slug remains well-formed.
fn live_head_token(head_commit: &str) -> String {
    let short = short_sha(head_commit);
    if short.is_empty() {
        "none".to_string()
    } else {
        short
    }
}

fn range_from(
    commit_range: Option<&[String]>,
    diff_source: SessionDiffSource,
) -> Result<CommitRange, SlugDeriveError> {
    let range = commit_range.ok_or(SlugDeriveError::MissingCommitRange(diff_source))?;
    if range.is_empty() {
        return Err(SlugDeriveError::MissingCommitRange(diff_source));
    }
    // `commit_range` is stored newest-first by the App layer.
    let head = short_sha(&range[0]);
    let base = short_sha(&range[range.len() - 1]);
    Ok(CommitRange { base, head })
}

#[cfg(test)]
mod tests {
    // T9: the default-host table keeps ordinary slugs; every other host and
    // Gerrit are qualified; ports and IPv6 hosts round-trip.
    #[test]
    fn should_qualify_only_non_default_hosts_in_pr_slugs() {
        let cases = [
            (
                ForgeRepository::github("github.com", "o", "r"),
                "gh:o/r/pr/7",
            ),
            (
                ForgeRepository::gitlab("gitlab.com", "o", "r"),
                "gl:o/r/pr/7",
            ),
            (ForgeRepository::gitea("gitea.com", "o", "r"), "gt:o/r/pr/7"),
            (
                ForgeRepository::bitbucket("bitbucket.org", "o", "r"),
                "bb:o/r/pr/7",
            ),
            (
                ForgeRepository::azure("dev.azure.com", "o", "r"),
                "az:o/r/pr/7",
            ),
            (
                ForgeRepository::gitlab("gl.corp", "o", "r"),
                "gl:o/r/pr/7@gl.corp",
            ),
            (
                ForgeRepository::gerrit("review.corp", "proj"),
                "ge:review.corp/proj/pr/7@review.corp",
            ),
            (
                ForgeRepository::github("ghe.corp:8443", "o", "r"),
                "gh:o/r/pr/7@ghe.corp:8443",
            ),
            (
                ForgeRepository::github("[::1]:443", "o", "r"),
                "gh:o/r/pr/7@[::1]:443",
            ),
        ];
        for (repository, expected) in cases {
            let slug = Slug::from(&PrSessionKey::new(repository, 7, "abc"));
            assert_eq!(slug.to_string(), expected);
            assert_eq!(expected.parse::<Slug>().unwrap(), slug);
        }
    }

    #[test]
    fn should_normalize_host_when_parsing_slug_suffix() {
        let parsed: Slug = "gh:o/r/pr/7@GHE.Internal.".parse().unwrap();
        assert_eq!(parsed.to_string(), "gh:o/r/pr/7@ghe.internal");
    }

    #[test]
    fn should_not_treat_other_pr_fields_as_same_identity() {
        let base = PrSessionKey::new(ForgeRepository::github("h", "o", "r"), 1, "a");
        for other in [
            PrSessionKey::new(ForgeRepository::github("h", "p", "r"), 1, "a"),
            PrSessionKey::new(ForgeRepository::github("h", "o", "q"), 1, "a"),
            PrSessionKey::new(ForgeRepository::github("h", "o", "r"), 2, "a"),
            PrSessionKey::new(ForgeRepository::gitlab("h", "o", "r"), 1, "a"),
        ] {
            assert!(!same_pr_identity(&base, &other));
        }
    }

    #[test]
    fn should_reject_empty_host_suffix() {
        assert!("gh:o/r/pr/7@".parse::<Slug>().is_err());
    }

    #[test]
    fn should_normalize_hosts_in_one_place() {
        assert_eq!(normalized_host("GHE.Internal."), "ghe.internal");
        assert_eq!(normalized_host("Ghe.Internal:443"), "ghe.internal:443");
        assert_eq!(normalized_host("www.github.com"), "www.github.com");
        let a = PrSessionKey::new(ForgeRepository::github("GHE.x", "o", "r"), 1, "a");
        let b = PrSessionKey::new(ForgeRepository::github("ghe.x.", "o", "r"), 1, "b");
        let c = PrSessionKey::new(ForgeRepository::github("ghe.y", "o", "r"), 1, "a");
        assert!(same_pr_identity(&a, &b));
        assert!(!same_pr_identity(&a, &c));
    }

    use super::*;
    use crate::forge::traits::ForgeRepository;

    // ---------- Display ----------

    #[test]
    fn should_render_local_slug_with_owner() {
        let slug = LocalSlug {
            owner: Some("agavra".to_string()),
            repo: "tuicr".to_string(),
            anchor: SlugAnchor::Branch("main".to_string()),
            source: SlugSource::Worktree("abc1234".to_string()),
        };
        assert_eq!(slug.to_string(), "agavra/tuicr@main/worktree/abc1234");
    }

    #[test]
    fn should_render_local_slug_without_owner() {
        let slug = LocalSlug {
            owner: None,
            repo: "tuicr".to_string(),
            anchor: SlugAnchor::Branch("main".to_string()),
            source: SlugSource::Worktree("abc1234".to_string()),
        };
        assert_eq!(slug.to_string(), "tuicr@main/worktree/abc1234");
    }

    #[test]
    fn should_render_anonymous_anchor() {
        let slug = LocalSlug {
            owner: Some("agavra".to_string()),
            repo: "tuicr".to_string(),
            anchor: SlugAnchor::Anonymous("abc1234".to_string()),
            source: SlugSource::Worktree("abc1234".to_string()),
        };
        assert_eq!(slug.to_string(), "agavra/tuicr@~abc1234/worktree/abc1234");
    }

    #[test]
    fn should_render_commits_source() {
        let slug = LocalSlug {
            owner: Some("agavra".to_string()),
            repo: "tuicr".to_string(),
            anchor: SlugAnchor::Branch("main".to_string()),
            source: SlugSource::Commits(CommitRange {
                base: "abc1234".to_string(),
                head: "def5678".to_string(),
            }),
        };
        assert_eq!(
            slug.to_string(),
            "agavra/tuicr@main/commits/abc1234..def5678"
        );
    }

    #[test]
    fn should_render_pr_slug_github() {
        let slug = PrSlug {
            forge: ForgeKind::GitHub,
            owner: "agavra".to_string(),
            repo: "tuicr".to_string(),
            number: 125,
            host: None,
        };
        assert_eq!(slug.to_string(), "gh:agavra/tuicr/pr/125");
    }

    // ---------- Round-trip ----------

    fn assert_roundtrip(s: &str) {
        let parsed: Slug = s.parse().expect(s);
        assert_eq!(parsed.to_string(), s, "round-trip failed for {s}");
    }

    #[test]
    fn should_roundtrip_local_slug_variants() {
        assert_roundtrip("agavra/tuicr@main/worktree/abc1234");
        assert_roundtrip("agavra/tuicr@main/staged/abc1234");
        assert_roundtrip("agavra/tuicr@main/unstaged/abc1234");
        assert_roundtrip("agavra/tuicr@feature-login/staged-and-unstaged/abc1234");
        assert_roundtrip("agavra/tuicr@main/pristine");
        assert_roundtrip("agavra/tuicr@~abc1234/worktree/abc1234");
        assert_roundtrip("agavra/tuicr@main/commits/abc1234..def5678");
        assert_roundtrip("agavra/tuicr@main/worktree-and-commits/abc1234..def5678");
        assert_roundtrip("agavra/tuicr@main/staged-and-unstaged-and-commits/abc1234..def5678");
        assert_roundtrip("tuicr@main/worktree/abc1234");
    }

    #[test]
    fn should_roundtrip_pr_slug() {
        assert_roundtrip("gh:agavra/tuicr/pr/125");
        assert_roundtrip("gh:org/svc/pr/9999");
    }

    #[test]
    fn should_roundtrip_azure_pr_slug_with_org_project_owner() {
        // Azure packs `org/project` into the owner, so the PR slug carries an
        // extra `/`. parse_pr must anchor on the trailing `pr/<n>`.
        assert_roundtrip("az:myorg/myproject/myrepo/pr/42");
        let parsed: Slug = "az:myorg/myproject/myrepo/pr/42".parse().unwrap();
        match parsed {
            Slug::Pr(pr) => {
                assert_eq!(pr.forge, ForgeKind::AzureDevOps);
                assert_eq!(pr.owner, "myorg/myproject");
                assert_eq!(pr.repo, "myrepo");
                assert_eq!(pr.number, 42);
            }
            other => panic!("expected PR slug, got {other:?}"),
        }
    }

    #[test]
    fn should_roundtrip_gerrit_pr_slug_with_a_nested_project_path() {
        // Gerrit projects are paths, so the parent segments land in the owner
        // exactly like Azure's `org/project`.
        assert_roundtrip("ge:platform/frameworks/base/pr/3965");
        let parsed: Slug = "ge:platform/frameworks/base/pr/3965".parse().unwrap();
        match parsed {
            Slug::Pr(pr) => {
                assert_eq!(pr.forge, ForgeKind::Gerrit);
                assert_eq!(pr.owner, "platform/frameworks");
                assert_eq!(pr.repo, "base");
                assert_eq!(pr.number, 3965);
            }
            other => panic!("expected PR slug, got {other:?}"),
        }
    }

    #[test]
    fn should_roundtrip_azure_local_slug_with_org_project_owner() {
        // Azure packs `org/project` into the owner, so a local slug carries an
        // extra `/`. parse_local must treat the repo as the last segment.
        assert_roundtrip("myorg/myproject/myrepo@main/worktree/abc1234");
        let parsed: Slug = "myorg/myproject/myrepo@main/worktree/abc1234"
            .parse()
            .unwrap();
        match parsed {
            Slug::Local(local) => {
                assert_eq!(local.owner.as_deref(), Some("myorg/myproject"));
                assert_eq!(local.repo, "myrepo");
                assert_eq!(local.anchor, SlugAnchor::Branch("main".to_string()));
            }
            other => panic!("expected local slug, got {other:?}"),
        }
    }

    // ---------- Parse errors ----------

    #[test]
    fn should_reject_empty_slug() {
        assert_eq!("".parse::<Slug>().unwrap_err(), SlugParseError::Empty);
    }

    #[test]
    fn should_reject_pr_slug_with_non_numeric_number() {
        let err = "gh:agavra/tuicr/pr/notanumber".parse::<Slug>().unwrap_err();
        assert!(matches!(err, SlugParseError::InvalidPrNumber(_)));
    }

    #[test]
    fn should_reject_unknown_forge_prefix() {
        let err = "xy:agavra/tuicr/pr/1".parse::<Slug>().unwrap_err();
        assert!(matches!(err, SlugParseError::UnknownForge(_)));
    }

    #[test]
    fn should_reject_pr_slug_missing_pr_keyword() {
        assert!("gh:agavra/tuicr/notpr/1".parse::<Slug>().is_err());
    }

    #[test]
    fn should_reject_local_slug_without_at_separator() {
        assert!("agavra/tuicr/worktree/abc1234".parse::<Slug>().is_err());
    }

    #[test]
    fn should_reject_unknown_diff_source() {
        let err = "agavra/tuicr@main/blarghhh".parse::<Slug>().unwrap_err();
        assert!(matches!(err, SlugParseError::UnknownSource(_)));
    }

    #[test]
    fn should_reject_empty_anchor() {
        assert!("agavra/tuicr@/worktree/abc1234".parse::<Slug>().is_err());
    }

    #[test]
    fn should_reject_empty_anonymous_anchor() {
        assert!("agavra/tuicr@~/worktree/abc1234".parse::<Slug>().is_err());
    }

    #[test]
    fn should_reject_live_source_without_head() {
        // Bare `worktree` (no head segment) is no longer a valid slug — every
        // live diff source must encode the HEAD it was opened against.
        assert!("agavra/tuicr@main/worktree".parse::<Slug>().is_err());
        assert!("agavra/tuicr@main/staged".parse::<Slug>().is_err());
        assert!("agavra/tuicr@main/unstaged".parse::<Slug>().is_err());
        assert!(
            "agavra/tuicr@main/staged-and-unstaged"
                .parse::<Slug>()
                .is_err()
        );
        assert!("agavra/tuicr@main/worktree/".parse::<Slug>().is_err());
    }

    #[test]
    fn should_reject_commits_source_missing_range() {
        assert!("agavra/tuicr@main/commits/".parse::<Slug>().is_err());
        assert!("agavra/tuicr@main/commits/abc1234".parse::<Slug>().is_err());
        assert!(
            "agavra/tuicr@main/commits/..abc1234"
                .parse::<Slug>()
                .is_err()
        );
    }

    // ---------- Sanitization ----------

    #[test]
    fn should_replace_slashes_in_branch_with_dashes() {
        assert_eq!(sanitize_ref("feature/login"), "feature-login");
        assert_eq!(sanitize_ref("dependabot/foo/bar"), "dependabot-foo-bar");
        assert_eq!(sanitize_ref("main"), "main");
    }

    #[test]
    fn should_truncate_to_short_sha_length() {
        assert_eq!(short_sha("abcdef1234567890"), "abcdef1");
        assert_eq!(short_sha("abc"), "abc");
    }

    // ---------- From PrSessionKey ----------

    #[test]
    fn should_derive_slug_from_pr_session_key() {
        let key = PrSessionKey::new(
            ForgeRepository::github("github.com", "agavra", "tuicr"),
            125,
            "abcdef0123456789".to_string(),
        );
        let slug: Slug = (&key).into();
        assert_eq!(slug.to_string(), "gh:agavra/tuicr/pr/125");
    }

    // ---------- Remote URL parser ----------

    #[test]
    fn should_parse_https_remote_url() {
        assert_eq!(
            parse_remote_owner_repo("https://github.com/agavra/tuicr.git"),
            Some(("agavra".to_string(), "tuicr".to_string()))
        );
    }

    #[test]
    fn should_parse_https_remote_url_without_dot_git_suffix() {
        assert_eq!(
            parse_remote_owner_repo("https://github.com/agavra/tuicr"),
            Some(("agavra".to_string(), "tuicr".to_string()))
        );
    }

    #[test]
    fn should_parse_scp_like_ssh_remote_url() {
        assert_eq!(
            parse_remote_owner_repo("git@github.com:agavra/tuicr.git"),
            Some(("agavra".to_string(), "tuicr".to_string()))
        );
    }

    #[test]
    fn should_parse_ssh_scheme_remote_url() {
        assert_eq!(
            parse_remote_owner_repo("ssh://git@github.com/agavra/tuicr.git"),
            Some(("agavra".to_string(), "tuicr".to_string()))
        );
    }

    #[test]
    fn should_keep_the_whole_namespace_for_nested_gitlab_groups() {
        for url in [
            "git@gitlab.com:org/team/svc.git",
            "https://gitlab.com/org/team/svc",
            "https://gitlab.com/org/team/svc.git",
            "https://oauth2:token@gitlab.com/org/team/svc.git",
            "ssh://git@gitlab.com:2222/org/team/svc.git",
            "https://gitlab.example.com/org/team/svc",
        ] {
            assert_eq!(
                parse_remote_owner_repo(url),
                Some(("org/team".to_string(), "svc".to_string())),
                "parsing {url}"
            );
        }
    }

    #[test]
    fn should_keep_deeply_nested_gitlab_groups() {
        assert_eq!(
            parse_remote_owner_repo("git@gitlab.com:org/team/sub/svc.git"),
            Some(("org/team/sub".to_string(), "svc".to_string()))
        );
    }

    #[test]
    fn should_pick_last_two_segments_for_nested_unrecognized_hosts() {
        // Only a forge's own parser knows a leading segment is a namespace
        // rather than a host, so unknown hosts keep degrading to the last two.
        assert_eq!(
            parse_remote_owner_repo("git@example.com:org/team/svc.git"),
            Some(("team".to_string(), "svc".to_string()))
        );
    }

    #[test]
    fn should_parse_azure_remote_urls_with_org_project_owner() {
        // Regression for #639: the last-two-segments rule yields `_git` (HTTPS)
        // or the project (SSH) as the owner, which never matches the
        // `org/project` owner an `az:` PR slug carries.
        let expected = Some(("myorg/myproject".to_string(), "myrepo".to_string()));
        for url in [
            "https://dev.azure.com/myorg/myproject/_git/myrepo",
            "https://myorg@dev.azure.com/myorg/myproject/_git/myrepo.git",
            "https://myorg.visualstudio.com/myproject/_git/myrepo",
            "https://myorg.visualstudio.com/DefaultCollection/myproject/_git/myrepo",
            "git@ssh.dev.azure.com:v3/myorg/myproject/myrepo",
        ] {
            assert_eq!(parse_remote_owner_repo(url), expected, "parsing {url}");
        }
    }

    #[test]
    fn should_parse_gerrit_remote_urls_with_a_nested_project_path() {
        // The last-two-segments rule would call `frameworks` the owner, which
        // never matches the `platform/frameworks` owner a `ge:` PR slug
        // carries.
        let expected = Some(("platform/frameworks".to_string(), "base".to_string()));
        for url in [
            "https://gerrit.example.com/platform/frameworks/base",
            "https://jdoe@gerrit.example.com/a/platform/frameworks/base.git",
            "ssh://jdoe@review.internal:29418/platform/frameworks/base",
        ] {
            assert_eq!(parse_remote_owner_repo(url), expected, "parsing {url}");
        }
    }

    #[test]
    fn should_return_none_for_unparseable_remote() {
        assert_eq!(parse_remote_owner_repo("not-a-url"), None);
        assert_eq!(parse_remote_owner_repo(""), None);
    }

    // ---------- build_local_slug ----------

    #[test]
    fn should_build_worktree_slug_from_branch() {
        let slug = build_local_slug(
            (Some("agavra".to_string()), "tuicr".to_string()),
            Some("main"),
            "abcdef0123",
            SessionDiffSource::WorkingTree,
            None,
        )
        .unwrap();
        assert_eq!(slug.to_string(), "agavra/tuicr@main/worktree/abcdef0");
    }

    #[test]
    fn saved_local_anchor_distinguishes_repo_and_branch_punctuation() {
        let coordinate = RepoCoordinate::from_local_slug(
            "group/a:b@v2@topic@alice/staged/abcdef0",
            "topic@alice",
        )
        .unwrap();
        assert_eq!(coordinate.owner.as_deref(), Some("group"));
        assert_eq!(coordinate.repo, "a:b@v2");
        assert_eq!(RepoCoordinate::parse("a:b@v2").unwrap().repo, "a:b@v2");
        assert!(
            RepoCoordinate::from_local_slug("proj@topic@alice/staged/abcdef0", "missing").is_none()
        );
    }

    #[test]
    fn should_sanitize_branch_at_build_time() {
        let slug = build_local_slug(
            (Some("agavra".to_string()), "tuicr".to_string()),
            Some("feature/login"),
            "abcdef0123",
            SessionDiffSource::WorkingTree,
            None,
        )
        .unwrap();
        assert_eq!(
            slug.to_string(),
            "agavra/tuicr@feature-login/worktree/abcdef0"
        );
    }

    #[test]
    fn should_use_anonymous_anchor_when_branch_is_none() {
        let slug = build_local_slug(
            (Some("agavra".to_string()), "tuicr".to_string()),
            None,
            "abcdef0123456789",
            SessionDiffSource::WorkingTree,
            None,
        )
        .unwrap();
        assert_eq!(slug.to_string(), "agavra/tuicr@~abcdef0/worktree/abcdef0");
    }

    #[test]
    fn should_keep_full_single_file_identity_in_slug() {
        let slug = build_local_slug(
            (None, "files".to_string()),
            None,
            "0123456789abcdef",
            SessionDiffSource::File,
            None,
        )
        .unwrap();

        assert_eq!(slug.to_string(), "files@~0123456/file/0123456789abcdef");
        assert_eq!(Slug::from_str(&slug.to_string()), Ok(Slug::Local(slug)));
    }

    #[test]
    fn should_change_slug_when_head_advances_for_live_source() {
        // Regression for #378: two `tuicr -w` runs on the same branch but
        // different HEADs must produce distinct slugs so the persisted
        // session from the previous HEAD does not leak its comments into
        // the new run.
        let before = build_local_slug(
            (Some("agavra".to_string()), "tuicr".to_string()),
            Some("main"),
            "abcdef0123",
            SessionDiffSource::WorkingTree,
            None,
        )
        .unwrap();
        let after = build_local_slug(
            (Some("agavra".to_string()), "tuicr".to_string()),
            Some("main"),
            "9999999aaa",
            SessionDiffSource::WorkingTree,
            None,
        )
        .unwrap();
        assert_ne!(before.to_string(), after.to_string());
        assert_eq!(before.to_string(), "agavra/tuicr@main/worktree/abcdef0");
        assert_eq!(after.to_string(), "agavra/tuicr@main/worktree/9999999");
    }

    #[test]
    fn should_use_none_token_for_unborn_head_in_live_source() {
        let slug = build_local_slug(
            (None, "tuicr".to_string()),
            Some("main"),
            "",
            SessionDiffSource::WorkingTree,
            None,
        )
        .unwrap();
        assert_eq!(slug.to_string(), "tuicr@main/worktree/none");
    }

    #[test]
    fn should_build_commits_slug_from_range() {
        let range = vec![
            "def5678aaa".to_string(),
            "intermediate".to_string(),
            "abc1234bbb".to_string(),
        ];
        let slug = build_local_slug(
            (Some("agavra".to_string()), "tuicr".to_string()),
            Some("main"),
            "def5678",
            SessionDiffSource::CommitRange,
            Some(&range),
        )
        .unwrap();
        // commit_range is newest-first: head = first, base = last (short SHAs)
        assert_eq!(
            slug.to_string(),
            "agavra/tuicr@main/commits/abc1234..def5678"
        );
    }

    #[test]
    fn should_reject_build_for_commit_range_without_range() {
        let err = build_local_slug(
            (Some("agavra".to_string()), "tuicr".to_string()),
            Some("main"),
            "def5678",
            SessionDiffSource::CommitRange,
            None,
        )
        .unwrap_err();
        assert!(matches!(err, SlugDeriveError::MissingCommitRange(_)));
    }

    #[test]
    fn should_reject_build_for_pull_request_diff_source() {
        let err = build_local_slug(
            (Some("agavra".to_string()), "tuicr".to_string()),
            Some("main"),
            "def5678",
            SessionDiffSource::PullRequest,
            None,
        )
        .unwrap_err();
        assert!(matches!(err, SlugDeriveError::PullRequestNotLocal));
    }

    // ---------- RepoCoordinate ----------

    fn coord(owner: Option<&str>, repo: &str) -> RepoCoordinate {
        RepoCoordinate {
            owner: owner.map(str::to_string),
            repo: repo.to_string(),
        }
    }

    #[test]
    fn should_parse_repo_coordinate_forms() {
        for input in [
            "slatedb/slatedb",
            "github.com/slatedb/slatedb",
            "forge:github.com/slatedb/slatedb",
            "https://github.com/slatedb/slatedb.git",
            "git@github.com:slatedb/slatedb.git",
            "ssh://git@github.com/slatedb/slatedb",
        ] {
            assert_eq!(
                RepoCoordinate::parse(input),
                Some(coord(Some("slatedb"), "slatedb")),
                "parsing {input}"
            );
        }
    }

    #[test]
    fn should_parse_bare_repo_name_without_owner() {
        assert_eq!(
            RepoCoordinate::parse("slatedb"),
            Some(coord(None, "slatedb"))
        );
    }

    #[test]
    fn should_parse_nested_gitlab_group_coordinate_forms() {
        for input in [
            "gitlab.com/org/team/svc",
            "forge:gitlab.com/org/team/svc",
            "https://gitlab.com/org/team/svc.git",
            "git@gitlab.com:org/team/svc.git",
            "ssh://git@gitlab.com/org/team/svc",
            "gitlab.example.com/org/team/svc",
        ] {
            assert_eq!(
                RepoCoordinate::parse(input),
                Some(coord(Some("org/team"), "svc")),
                "parsing {input}"
            );
        }
    }

    #[test]
    fn should_take_last_two_segments_for_a_hostless_nested_coordinate() {
        // `org/team/svc` is indistinguishable from `host/owner/repo`, so it
        // stays ambiguous — users name a nested repo by its URL.
        assert_eq!(
            RepoCoordinate::parse("org/team/svc"),
            Some(coord(Some("team"), "svc"))
        );
    }

    #[test]
    fn should_parse_azure_repo_coordinate_forms() {
        for input in [
            "dev.azure.com/myorg/myproject/_git/myrepo",
            "https://dev.azure.com/myorg/myproject/_git/myrepo",
            "https://myorg@dev.azure.com/myorg/myproject/_git/myrepo.git",
            "forge:dev.azure.com/myorg/myproject/_git/myrepo",
            "myorg.visualstudio.com/myproject/_git/myrepo",
            "git@ssh.dev.azure.com:v3/myorg/myproject/myrepo",
        ] {
            assert_eq!(
                RepoCoordinate::parse(input),
                Some(coord(Some("myorg/myproject"), "myrepo")),
                "parsing {input}"
            );
        }
    }

    #[test]
    fn should_parse_forge_path_written_for_pr_sessions_with_multi_segment_owner() {
        for (host, owner, name) in [
            ("dev.azure.com", "myorg/myproject", "myrepo"),
            ("git.corp.example", "org/team", "svc"),
            ("review.example.org", "platform/build", "tools"),
        ] {
            let path = format!("forge:{host}/{owner}/{name}");
            assert_eq!(
                RepoCoordinate::parse(&path),
                Some(coord(Some(owner), name)),
                "{path}"
            );
        }
        assert_eq!(RepoCoordinate::parse("forge:host/owner/.git"), None);
    }

    #[test]
    fn should_reject_dot_git_only_repo_segment() {
        assert_eq!(
            parse_remote_owner_repo("https://github.com/owner/.git"),
            None
        );
    }

    #[test]
    fn should_keep_gerrit_a_prefix_owner_in_forge_path() {
        let c = RepoCoordinate::parse("forge:gerrit.example.org/a/tools").unwrap();
        assert_eq!(c.owner.as_deref(), Some("a"));
        assert_eq!(c.repo, "tools");
    }

    #[test]
    fn should_reject_empty_repo_coordinate() {
        assert_eq!(RepoCoordinate::parse(""), None);
        assert_eq!(RepoCoordinate::parse("forge:"), None);
    }

    #[test]
    fn should_derive_coordinate_from_local_and_pr_slugs() {
        let local: Slug = "agavra/tuicr@main/worktree/abc1234".parse().unwrap();
        assert_eq!(
            RepoCoordinate::from_slug(&local),
            coord(Some("agavra"), "tuicr")
        );
        let pr: Slug = "gh:slatedb/slatedb/pr/1745".parse().unwrap();
        assert_eq!(
            RepoCoordinate::from_slug(&pr),
            coord(Some("slatedb"), "slatedb")
        );
    }

    #[test]
    fn should_match_coordinate_case_insensitively() {
        assert!(coord(Some("SlateDB"), "SlateDB").matches(&coord(Some("slatedb"), "slatedb")));
    }

    #[test]
    fn should_match_when_either_side_has_no_owner() {
        // A no-remote checkout (no owner) still matches an owner/repo selector.
        assert!(coord(Some("slatedb"), "slatedb").matches(&coord(None, "slatedb")));
        assert!(coord(None, "slatedb").matches(&coord(Some("slatedb"), "slatedb")));
    }

    #[test]
    fn should_match_multi_segment_owner_both_directions() {
        // An Azure checkout's coordinate and its `az:` PR slug's coordinate must
        // agree, in either argument position.
        let azure: Slug = "az:myorg/myproject/myrepo/pr/42".parse().unwrap();
        let selector = coord(Some("myorg/myproject"), "myrepo");
        assert!(selector.matches(&RepoCoordinate::from_slug(&azure)));
        assert!(RepoCoordinate::from_slug(&azure).matches(&selector));
        assert!(!selector.matches(&coord(Some("myproject"), "myrepo")));
    }

    #[test]
    fn should_not_match_different_owner_or_repo() {
        assert!(!coord(Some("a"), "repo").matches(&coord(Some("b"), "repo")));
        assert!(!coord(Some("a"), "repo").matches(&coord(Some("a"), "other")));
    }
}
