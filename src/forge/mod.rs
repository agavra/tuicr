//! Remote forge integration.
//!
//! This module is intentionally transport-focused for the first integration
//! slice. UI and review submission code should depend on the trait shape here
//! instead of shelling out to forge-specific tools directly.

pub mod azure;
pub mod bitbucket;
pub mod canonical;
pub mod context;
pub mod gerrit;
pub mod gitea;
pub mod github;
pub mod gitlab;
pub mod local_git;
#[cfg(test)]
mod offline;
pub mod pr_open;
pub mod remote_comments;
pub mod remote_url;
pub mod selector;
pub mod submit;
pub mod traits;

use std::path::{Path, PathBuf};

use git2::Repository;

use crate::error::{Result, TuicrError};
use crate::forge::azure::AzureDevOpsBackend;
use crate::forge::azure::az::{parse_azure_remote_url, parse_pull_request_target_azure};
use crate::forge::bitbucket::BitbucketBktBackend;
use crate::forge::bitbucket::bkt::{
    parse_bitbucket_remote_url, parse_pull_request_target_bitbucket,
};
use crate::forge::gerrit::GerritBackend;
use crate::forge::gerrit::api::{parse_gerrit_remote_url, parse_pull_request_target_gerrit};
use crate::forge::gitea::GiteaTeaBackend;
use crate::forge::gitea::tea::{parse_gitea_remote_url, parse_pull_request_target_gitea};
use crate::forge::github::gh::{
    GitHubGhBackend, parse_github_remote_url, parse_pull_request_target,
};
use crate::forge::gitlab::GitLabGlabBackend;
use crate::forge::gitlab::glab::{
    parse_gitlab_remote_url, parse_gitlab_remote_url_by_hostname, parse_pull_request_target_gitlab,
};
use crate::forge::traits::{ForgeBackend, ForgeKind, ForgeRepository, PullRequestTarget};
use crate::vcs::VcsBackend;

/// Runner-free canonical repository lookup: core calls these instead of
/// constructing a concrete forge CLI runner.
pub use canonical::{list_repository, pr_target_repository_default};

/// Run two independent forge requests at the same time and return both
/// results in argument order.
///
/// `first` runs on the calling thread and `second` on a scoped thread, so a
/// call costs the slower of the two round trips instead of their sum. Both
/// always run to completion; callers decide which error wins, which keeps
/// error reporting as deterministic as the sequential code it replaces. A
/// panic in `second` is re-raised on the calling thread once `first` returns.
/// A repository-relative path as the forge spells it: `/`-separated. Only
/// Windows paths carry `\\` as a separator; on Unix it is a legal filename byte
/// and must reach the forge untouched.
pub(crate) fn forge_path(path: &Path) -> String {
    let path = path.to_string_lossy();
    if cfg!(windows) {
        path.replace('\\', "/")
    } else {
        path.into_owned()
    }
}

/// Percent-encode a path, keeping `/` intact so a repository-relative path
/// stays a path.
pub(crate) fn percent_encode_path(value: &str) -> String {
    value
        .split('/')
        .map(percent_encode_component)
        .collect::<Vec<_>>()
        .join("/")
}

/// Percent-encode everything but RFC 3986 unreserved bytes (`/` and `%` too).
pub(crate) fn percent_encode_component(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                encoded.push(byte as char);
            }
            _ => encoded.push_str(&format!("%{byte:02X}")),
        }
    }
    encoded
}

pub(crate) fn join<A, B, RA, RB>(first: A, second: B) -> (RA, RB)
where
    A: FnOnce() -> RA,
    B: FnOnce() -> RB + Send,
    RB: Send,
{
    std::thread::scope(|scope| {
        let second = scope.spawn(second);
        let first = first();
        let second = second
            .join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
        (first, second)
    })
}

/// Return `Some(sha)` for `git merge-base <base> <head>` when both commits
/// are present in the checkout at `repo_root`.
///
/// Forge PR diffs are three-dot, so this — not the base branch tip a forge
/// reports — is the revision the patch's old side lives at. Returns `None`
/// when either object is missing or git fails, so callers can fall back to
/// the forge (or leave `base_sha` unrefined). See gotcha F6 in docs/FORGES.md.
pub(crate) fn local_merge_base(repo_root: &Path, base_sha: &str, head_sha: &str) -> Option<String> {
    use std::ffi::OsStr;

    for sha in [base_sha, head_sha] {
        local_git::run_git_probe(
            repo_root,
            ["cat-file", "-e", sha].iter().map(|s| OsStr::new(*s)),
        )
        .ok()?;
    }
    let output = local_git::run_git_probe(
        repo_root,
        ["merge-base", base_sha, head_sha]
            .iter()
            .map(|s| OsStr::new(*s)),
    )
    .ok()?;
    let sha = output.trim();
    (!sha.is_empty()).then(|| sha.to_string())
}

/// Return `Some(diff)` for `git diff <start>..<end>` when both SHAs exist in
/// the checkout at `repo_root`; `None` lets callers fall back to the forge.
///
/// When the range holds a merge of the base branch into the PR branch, the old
/// side is `start` plus what that merge brought in, so the diff shows only what
/// the PR side changed, as the forge does. `base_sha` is the PR's merge base
/// (or base tip): a merge counts as a base merge only when its second parent
/// is reachable from it.
pub(crate) fn local_range_diff(
    repo_root: &Path,
    base_sha: &str,
    start_sha: &str,
    end_sha: &str,
) -> Option<Vec<crate::model::FilePatch>> {
    local_has_commits(repo_root, start_sha, end_sha)?;
    let diff = match merged_in_old_side(repo_root, base_sha, start_sha, end_sha) {
        Some(old_tree) => {
            crate::vcs::git::raw::run_git_diff(repo_root, &[old_tree.as_str(), end_sha])
        }
        None => {
            let range = format!("{start_sha}..{end_sha}");
            crate::vcs::git::raw::run_git_diff(repo_root, &[range.as_str()])
        }
    };
    diff.ok()
}

/// The tree of `start` merged with every base-side parent that the first-parent
/// merges of `start..end` brought in, or `None` when there is no such merge
/// (a merge whose other parent is not reachable from `base_sha` is a `git pull`
/// merge of two PR lines), `base_sha` is not an object id, or git cannot merge
/// (git older than 2.38 has no `merge-tree --write-tree`). Callers then use the
/// plain range diff. A `base_sha` that is stale or not fetched locally leaves
/// the base files in the diff.
///
/// A conflicted merge still yields a tree (with conflict markers), so the
/// resolution shows up in the diff, like `git show --remerge-diff`.
fn merged_in_old_side(
    repo_root: &Path,
    base_sha: &str,
    start_sha: &str,
    end_sha: &str,
) -> Option<String> {
    if !local_git::is_hex_object_id(base_sha) {
        return None;
    }
    let range = format!("{start_sha}..{end_sha}");
    let merges = local_git::run_git_probe(
        repo_root,
        [
            "rev-list",
            "--first-parent",
            "--merges",
            "--reverse",
            "--parents",
            range.as_str(),
        ],
    )
    .ok()?;
    let mut base_parents = Vec::new();
    for line in merges.lines() {
        // "<merge> <first parent> <other parents>..."
        for parent in line.split_whitespace().skip(2) {
            // Exit 1 (not an ancestor) is an error here, which is the "no" answer.
            let on_base = local_git::run_git_probe(
                repo_root,
                ["merge-base", "--is-ancestor", parent, base_sha],
            )
            .is_ok();
            if on_base {
                base_parents.push(parent.to_string());
            }
        }
    }
    let (last, earlier) = base_parents.split_last()?;
    let mut old = start_sha.to_string();
    for parent in earlier {
        let tree = merge_tree(repo_root, &old, parent)?;
        old = commit_tree(repo_root, &tree, &[old.as_str(), parent.as_str()])?;
    }
    merge_tree(repo_root, &old, last)
}

/// `git merge-tree --write-tree <a> <b>`: the tree id of the merge. Exit 1 is a
/// conflicted merge, whose stdout still starts with the tree id. Stdout is read
/// directly because the probe helper folds stderr into the failure text.
fn merge_tree(repo_root: &Path, a: &str, b: &str) -> Option<String> {
    let out = std::process::Command::new("git")
        .current_dir(repo_root)
        .env("GIT_NO_LAZY_FETCH", "1")
        .args(["merge-tree", "--write-tree", "--no-messages", a, b])
        .output()
        .ok()?;
    if !matches!(out.status.code(), Some(0 | 1)) {
        return None;
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let tree = stdout.lines().next()?;
    local_git::is_hex_object_id(tree).then(|| tree.to_string())
}

/// An unreferenced commit of `tree` over `parents`, so the next merge-tree step
/// can start from it. The identity is fixed: the user's config may have none.
fn commit_tree(repo_root: &Path, tree: &str, parents: &[&str]) -> Option<String> {
    let mut command = std::process::Command::new("git");
    command
        .current_dir(repo_root)
        .env("GIT_AUTHOR_NAME", "tuicr")
        .env("GIT_AUTHOR_EMAIL", "tuicr@localhost")
        .env("GIT_COMMITTER_NAME", "tuicr")
        .env("GIT_COMMITTER_EMAIL", "tuicr@localhost")
        .args([
            "-c",
            "commit.gpgsign=false",
            "commit-tree",
            tree,
            "-m",
            "tuicr",
        ]);
    for parent in parents {
        command.args(["-p", parent]);
    }
    let out = command.output().ok()?;
    let id = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (out.status.success() && local_git::is_hex_object_id(&id)).then_some(id)
}

/// Return `Some(diff)` for `git diff <base>...<head>`, the PR diff a forge
/// shows, when the checkout holds both commits and every blob of the diff.
/// Three dots keep the diff correct when `base_sha` is still the base tip.
pub(crate) fn local_pr_diff(
    repo_root: &Path,
    base_sha: &str,
    head_sha: &str,
) -> Option<Vec<crate::model::FilePatch>> {
    local_has_commits(repo_root, base_sha, head_sha)?;
    let range = format!("{base_sha}...{head_sha}");
    crate::vcs::git::raw::run_git_diff_without_lazy_fetch(repo_root, &[range.as_str()]).ok()
}

fn local_has_commits(repo_root: &Path, first_sha: &str, second_sha: &str) -> Option<()> {
    use std::ffi::OsStr;

    for sha in [first_sha, second_sha] {
        local_git::run_git_probe(
            repo_root,
            ["cat-file", "-e", sha].iter().map(|s| OsStr::new(*s)),
        )
        .ok()?;
    }
    Some(())
}

/// The program to spawn for the forge CLI `name`. Unit tests get a name that
/// does not exist, so host detection and fork lookups see "not installed"
/// instead of the developer's own login.
pub(crate) fn forge_cli(name: &'static str) -> &'static str {
    if cfg!(test) {
        "tuicr-unit-tests-run-no-forge-cli"
    } else {
        name
    }
}

/// TLS settings for agents that talk to forge hosts directly over HTTPS.
///
/// Self-hosted Gerrit and Azure DevOps Server instances are often signed by a
/// corporate CA installed in the OS trust store but absent from the bundled
/// Mozilla roots, so verify against the platform's trust store instead.
pub(crate) fn platform_tls_config() -> ureq::tls::TlsConfig {
    ureq::tls::TlsConfig::builder()
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .build()
}

/// Try to detect a GitHub forge repository for the local checkout at `repo_root`.
///
/// Looks at the `origin` remote first, then falls back to any remote whose URL
/// parses as a GitHub host. Returns `None` when no GitHub remote is configured.
pub fn detect_github_repository(repo_root: &Path) -> Option<ForgeRepository> {
    remote_urls(repo_root)
        .iter()
        .find_map(|url| parse_github_remote_url(url))
}

/// Try to detect a GitLab forge repository for the local checkout at `repo_root`.
///
/// Looks at the `origin` remote first, then falls back to any remote whose URL
/// parses as a GitLab host. Returns `None` when no GitLab remote is configured.
pub fn detect_gitlab_repository(repo_root: &Path) -> Option<ForgeRepository> {
    remote_urls(repo_root)
        .iter()
        .find_map(|url| parse_gitlab_remote_url(url))
}

/// `repo_root`'s remote URLs, `origin` first, then every other remote.
fn remote_urls(repo_root: &Path) -> Vec<String> {
    remotes(repo_root).into_iter().map(|(_, url)| url).collect()
}

/// `repo_root`'s `(name, url)` remotes, `origin` first, each remote once.
pub(crate) fn remotes(repo_root: &Path) -> Vec<(String, String)> {
    let Ok(repo) = Repository::discover(repo_root) else {
        // Local VCS discovery already falls back to Git for repository formats
        // libgit2 cannot open (notably reftable and SHA-256). Remote metadata
        // needs the same fallback; no object access or network is necessary.
        let Ok(names) = crate::process::run_command_output("git", Some(repo_root), ["remote"])
        else {
            return Vec::new();
        };
        let mut names: Vec<_> = names.lines().collect();
        names.sort_by_key(|name| *name != "origin");
        return names
            .into_iter()
            .filter_map(|name| {
                crate::process::run_command_output(
                    "git",
                    Some(repo_root),
                    ["remote", "get-url", "--", name],
                )
                .ok()
                .map(|url| {
                    (
                        name.to_string(),
                        url.trim_end_matches(['\r', '\n']).to_string(),
                    )
                })
            })
            .collect();
    };
    let mut all: Vec<(String, String)> = Vec::new();
    let mut push = |name: &str| {
        if let Ok(remote) = repo.find_remote(name)
            && let Some(url) = remote.url()
        {
            all.push((name.to_string(), url.to_string()));
        }
    };
    push("origin");
    if let Ok(remotes) = repo.remotes() {
        for name in remotes.iter().flatten().filter(|name| *name != "origin") {
            push(name);
        }
    }
    all
}

/// Try to detect an Azure DevOps forge repository for the local checkout at
/// `repo_root`. Looks at `origin` first, then any remote whose URL parses as an
/// Azure DevOps host. Returns `None` when no Azure remote is configured.
pub fn detect_azure_repository(repo_root: &Path) -> Option<ForgeRepository> {
    remote_urls(repo_root)
        .iter()
        .find_map(|url| parse_azure_remote_url(url))
}

/// Parse `url` as a forge remote repository.
///
/// Order matters. Bitbucket and GitLab both gate on the hostname, so trying
/// them first won't claim GitHub Enterprise remotes. Azure next — its parser
/// accepts cloud hosts and the self-hosted hostname explicitly configured via
/// `AZURE_DEVOPS_SERVER_URL`. Gitea/Forgejo then, which
/// recognizes its public hosts by name (`gitea`/`forgejo` in the host, plus
/// `codeberg.org`) and self-hosted ones through the logins configured in
/// `tea`. Gerrit follows: it is always self-hosted, so it
/// gates on the canonical SSH port `29418`, a configured `GERRIT_URL`, or a
/// hostname containing "gerrit". GitHub must stay last because its parser
/// accepts *any* host (covers github.com and GHE hosts whose hostname does not
/// literally contain "github") — it would otherwise swallow every Bitbucket,
/// self-hosted GitLab, Gitea, Azure, and Gerrit remote.
pub fn parse_any_remote_url(url: &str) -> Option<ForgeRepository> {
    parse_bitbucket_remote_url(url)
        .or_else(|| parse_gitlab_remote_url(url))
        .or_else(|| parse_azure_remote_url(url))
        .or_else(|| parse_gitea_remote_url(url))
        .or_else(|| parse_gerrit_remote_url(url))
        .or_else(|| parse_github_remote_url(url))
}

/// Parse `url` using only the forge parsers that decide from the URL alone —
/// no subprocess, no `~/.ssh/config` read — and without the GitHub catch-all.
///
/// For hot paths such as [`crate::slug::resolve_owner_repo`], which runs on
/// every session save, and only where an unrecognized remote has a usable
/// fallback. Prefer [`parse_any_remote_url`] everywhere else: it recognizes
/// more remotes, at the cost of `glab config get` spawns and up to three
/// `~/.ssh/config` reads per call.
///
/// GitHub is excluded on purpose. Its parser accepts any host and reads the
/// *first* two path segments, where `slug.rs`'s generic fallback reads the last
/// two; letting it claim unknown hosts would turn
/// `code.example.com/git/owner/repo` into `git/owner`. Bitbucket is left out
/// because a workspace is always one segment, so the fallback already agrees
/// with it. GitLab enters as its hostname-only variant, which forgoes the
/// `glab` config lookup that would otherwise recognize self-hosted instances on
/// custom domains. Gerrit is included: its project path can be any depth, so the
/// last-two-segments rule would mis-split `gerrit.example.com/platform/frameworks/base`,
/// and its parser only reads the URL plus one env var.
pub fn parse_any_remote_url_by_hostname(url: &str) -> Option<ForgeRepository> {
    parse_gitlab_remote_url_by_hostname(url)
        .or_else(|| parse_azure_remote_url(url))
        .or_else(|| parse_gerrit_remote_url(url))
}

/// Detect the forge repository for the local checkout at `repo_root`.
/// Returns `None` when no remote can be parsed.
pub fn detect_forge_repository(repo_root: &Path) -> Option<ForgeRepository> {
    remote_urls(repo_root)
        .iter()
        .find_map(|url| parse_any_remote_url(url))
}

/// Resolve a VCS remote to a supported forge repository.
pub fn resolve_remote_repository(vcs: &dyn VcsBackend, name: &str) -> Result<ForgeRepository> {
    let url = vcs
        .remote_url(name)
        .map_err(|err| TuicrError::Forge(format!("Failed to resolve remote '{name}': {err}")))?;
    parse_any_remote_url(url.trim()).ok_or_else(|| {
        TuicrError::Forge(format!(
            "Remote '{name}' does not have a recognized forge fetch URL"
        ))
    })
}

/// `root`'s local checkout, but only when one of its remotes — not
/// necessarily `origin` — matches `target_repo`.
pub fn local_checkout_for_repo(root: &Path, target_repo: &ForgeRepository) -> Option<PathBuf> {
    remote_urls(root)
        .iter()
        .any(|url| parse_any_remote_url(url).as_ref() == Some(target_repo))
        .then(|| root.to_path_buf())
}

/// Parse a `tuicr pr` target with every forge's parser, first match wins.
///
/// Bitbucket first: its URL shape (`/pull-requests/<n>`) is distinct, and the
/// GitHub parser would otherwise claim the host. Gitea next: its `/pulls/<n>`
/// URL differs from GitHub's singular `/pull/<n>`, but only the Gitea parser
/// knows which self-hosted hosts are Gitea, and it must see a host-qualified
/// `host/owner/repo#N` before GitHub's parser claims it. GitHub then handles
/// numeric / `owner/repo#N` / GitHub URLs, GitLab handles
/// `/-/merge_requests/<n>`, and the Azure (`/pullrequest/<n>`) and Gerrit
/// (`/c/<project>/+/<n>`) URL shapes fall through last.
pub fn parse_any_pull_request_target(target: &str) -> Result<PullRequestTarget> {
    parse_pull_request_target_bitbucket(target)
        .or_else(|_| parse_pull_request_target_gitea(target))
        .or_else(|_| parse_pull_request_target(target))
        .or_else(|_| parse_pull_request_target_gitlab(target))
        .or_else(|_| parse_pull_request_target_azure(target))
        .or_else(|_| parse_pull_request_target_gerrit(target))
}

/// Settings every forge backend is created with, taken from the config.
///
/// Backends are built in many places, mostly inside background threads, so
/// this travels as one `Copy` value rather than as loose arguments. A backend
/// uses the fields that apply to it and ignores the rest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ForgeBackendOptions {
    /// Whether pull-request CI checks are fetched and rendered.
    pub show_pr_checks: bool,
    /// Whether pull-request conversation comments are fetched and rendered.
    pub show_pr_comments: bool,
    /// `per_page` for GitLab's merge request diff (`[forge]
    /// gitlab_diff_page_size`).
    pub gitlab_diff_page_size: usize,
}

impl Default for ForgeBackendOptions {
    fn default() -> Self {
        Self {
            show_pr_checks: false,
            show_pr_comments: true,
            gitlab_diff_page_size: crate::config::DEFAULT_GITLAB_DIFF_PAGE_SIZE,
        }
    }
}

/// Create a forge backend for the given repository.
/// Routes to the GitHub backend (via `gh`), the GitLab backend (via `glab`),
/// the Gitea backend (via `tea`), the Bitbucket Cloud backend (via `bkt`),
/// the Azure DevOps backend (via `az`), or the Gerrit backend (REST, no CLI)
/// based on `repo.kind`. Unit tests get a backend that refuses every request.
pub fn create_forge_backend(
    repo: &ForgeRepository,
    local_checkout: Option<PathBuf>,
    options: ForgeBackendOptions,
) -> Box<dyn ForgeBackend + Sync> {
    #[cfg(test)]
    let create = |_: &ForgeRepository, local_checkout, _: ForgeBackendOptions| {
        Box::new(offline::OfflineBackend { local_checkout }) as Box<dyn ForgeBackend + Sync>
    };
    #[cfg(not(test))]
    let create = create_live_forge_backend;
    create(repo, local_checkout, options)
}

#[cfg_attr(test, allow(dead_code))]
fn create_live_forge_backend(
    repo: &ForgeRepository,
    local_checkout: Option<PathBuf>,
    options: ForgeBackendOptions,
) -> Box<dyn ForgeBackend + Sync> {
    match repo.kind {
        ForgeKind::GitHub => Box::new(
            GitHubGhBackend::new(Some(repo.clone()))
                .with_local_checkout(local_checkout)
                .with_pr_checks(options.show_pr_checks)
                .with_pr_comments(options.show_pr_comments),
        ),
        ForgeKind::GitLab => Box::new(
            GitLabGlabBackend::new(Some(repo.clone()))
                .with_local_checkout(local_checkout)
                .with_diff_page_size(options.gitlab_diff_page_size),
        ),
        ForgeKind::Gitea => Box::new(
            GiteaTeaBackend::new(Some(repo.clone()))
                .with_local_checkout(local_checkout)
                .with_pr_checks(options.show_pr_checks)
                .with_pr_comments(options.show_pr_comments),
        ),
        ForgeKind::Bitbucket => Box::new(
            BitbucketBktBackend::new(Some(repo.clone())).with_local_checkout(local_checkout),
        ),
        ForgeKind::AzureDevOps => Box::new(
            AzureDevOpsBackend::new(Some(repo.clone())).with_local_checkout(local_checkout),
        ),
        ForgeKind::Gerrit => {
            Box::new(GerritBackend::new(Some(repo.clone())).with_local_checkout(local_checkout))
        }
    }
}

/// Serializes tests that point `GIT_SSH_COMMAND` at a stub transport.
#[cfg(test)]
pub(crate) static GIT_SSH_ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;
    use crate::forge::local_git::test_support::{clone_without_blobs, git, init_repo_with_commit};

    #[test]
    fn unit_tests_never_get_a_live_forge_backend() {
        for repo in [
            ForgeRepository::github("github.com", "o", "r"),
            ForgeRepository::gitlab("gitlab.com", "o", "r"),
            ForgeRepository::gitea("gitea.com", "o", "r"),
            ForgeRepository::bitbucket("bitbucket.org", "o", "r"),
            ForgeRepository::azure("dev.azure.com", "o/p", "r"),
            ForgeRepository::gerrit("gerrit.example.com", "o/r"),
        ] {
            let backend = create_forge_backend(
                &repo,
                Some(PathBuf::from("/checkout")),
                ForgeBackendOptions::default(),
            );
            assert!(
                backend.is_offline_test_backend(),
                "{repo:?}: expected offline test backend before making any request"
            );
            let target = PullRequestTarget::with_repository(repo.clone(), 1, "1");
            let err = backend.get_pull_request(target).unwrap_err();
            assert!(
                err.to_string().contains("never contact a forge"),
                "{repo:?}: {err}"
            );
            assert_eq!(
                backend.local_checkout_path(),
                Some(PathBuf::from("/checkout"))
            );
        }
    }

    #[test]
    fn unit_tests_never_run_an_installed_forge_cli() {
        use crate::forge::gitea::tea::{SystemTeaRunner, TeaCommandError, TeaCommandRunner};
        use crate::forge::github::gh::{GhCommandError, GhCommandRunner, SystemGhRunner};
        use crate::forge::gitlab::glab::{GlabCommandError, GlabCommandRunner, SystemGlabRunner};

        let args = ["--version".to_string()];
        assert!(matches!(
            SystemGhRunner.run(&args),
            Err(GhCommandError::MissingGh)
        ));
        assert!(matches!(
            SystemGlabRunner.run(&args),
            Err(GlabCommandError::MissingGlab)
        ));
        assert!(matches!(
            SystemTeaRunner.run(&args, None),
            Err(TeaCommandError::MissingTea)
        ));
    }

    #[test]
    fn local_merge_base_does_not_lazy_fetch_a_missing_commit() {
        let dir = tempfile::tempdir().unwrap();
        let origin = dir.path().join("origin");
        std::fs::create_dir(&origin).unwrap();
        let first = init_repo_with_commit(&origin, &["one"]);
        let clone = dir.path().join("clone");
        clone_without_blobs(&origin, &clone);

        std::fs::write(origin.join("file.txt"), "three\n").unwrap();
        git(&origin, &["commit", "-qam", "two"]);
        let second = git(&origin, &["rev-parse", "HEAD"]).trim().to_string();

        // Without GIT_NO_LAZY_FETCH=1 the probe fetches `second` from origin,
        // then merge-base returns `first`. The probe must fail fast instead.
        assert_eq!(local_merge_base(&clone, &first, &second), None);
    }

    #[test]
    fn local_pr_diff_does_not_lazy_fetch_missing_blobs() {
        let dir = tempfile::tempdir().unwrap();
        let origin = dir.path().join("origin");
        std::fs::create_dir(&origin).unwrap();
        let base = init_repo_with_commit(&origin, &["one"]);
        std::fs::write(origin.join("file.txt"), "three\n").unwrap();
        git(&origin, &["commit", "-qam", "two"]);
        let head = git(&origin, &["rev-parse", "HEAD"]).trim().to_string();
        let clone = dir.path().join("clone");
        clone_without_blobs(&origin, &clone);

        // The clone holds both commits but no blobs. A lazy fetch would make
        // the diff succeed; it must fail so the caller falls back to the forge.
        assert!(local_pr_diff(&clone, &base, &head).is_none());
        assert!(local_pr_diff(&origin, &base, &head).is_some());
    }

    #[test]
    fn local_pr_diff_ignores_base_branch_commits_after_the_fork_point() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let fork_point = init_repo_with_commit(root, &["one"]);
        git(root, &["checkout", "-qb", "feature"]);
        std::fs::write(root.join("feature.txt"), "feature\n").unwrap();
        git(root, &["add", "feature.txt"]);
        git(root, &["commit", "-qm", "feature"]);
        let head = git(root, &["rev-parse", "HEAD"]).trim().to_string();
        git(root, &["checkout", "-q", &fork_point]);
        std::fs::write(root.join("base.txt"), "base\n").unwrap();
        git(root, &["add", "base.txt"]);
        git(root, &["commit", "-qm", "base moved"]);
        let base_tip = git(root, &["rev-parse", "HEAD"]).trim().to_string();

        // With two dots, `base.txt` would show as a deletion in the PR.
        let patches = local_pr_diff(root, &base_tip, &head).expect("both shas exist");
        assert_eq!(patches.len(), 1);
        assert_eq!(
            patches[0].new_path.as_deref(),
            Some(Path::new("feature.txt"))
        );
    }

    #[test]
    fn local_range_diff_needs_both_shas_in_the_checkout() {
        let dir = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .args(args)
                .current_dir(dir.path())
                .output()
                .unwrap();
            assert!(out.status.success(), "git {args:?}");
            String::from_utf8(out.stdout).unwrap().trim().to_string()
        };
        git(&["init", "-q"]);
        git(&["config", "user.email", "t@example.com"]);
        git(&["config", "user.name", "t"]);
        std::fs::write(dir.path().join("f.txt"), "one\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-qm", "one"]);
        let first = git(&["rev-parse", "HEAD"]);
        std::fs::write(dir.path().join("f.txt"), "two\n").unwrap();
        git(&["commit", "-qam", "two"]);
        let second = git(&["rev-parse", "HEAD"]);

        let patches =
            local_range_diff(dir.path(), &first, &first, &second).expect("both shas exist");
        assert_eq!(patches.len(), 1);
        let missing = "0".repeat(40);
        assert!(local_range_diff(dir.path(), &first, &first, &missing).is_none());
        // An empty endpoint would make `git diff` default it to HEAD and succeed.
        assert!(local_range_diff(dir.path(), &first, "", &second).is_none());
        assert!(local_range_diff(dir.path(), &first, &first, "").is_none());
    }

    #[test]
    fn local_range_diff_leaves_out_what_a_base_merge_brought_in() {
        let r = Repo::new();
        r.commit("a.txt", "a\n", "base");
        r.git(&["checkout", "-qb", "feature"]);
        let feature_1 = r.commit("feature.txt", "one\n", "feature 1");
        let feature_2 = r.commit("feature.txt", "two\n", "feature 2");
        r.git(&["checkout", "-q", "main"]);
        let main_tip = r.commit("main.txt", "main\n", "main moves on");
        r.git(&["checkout", "-q", "feature"]);
        r.git(&["merge", "-q", "--no-edit", "main"]);
        let merge = r.git(&["rev-parse", "HEAD"]);

        // Last PR commit plus the merge: only the commit's own file.
        assert_eq!(r.paths(&main_tip, &feature_1, &merge), ["feature.txt"]);
        // The merge alone changed nothing on the PR side.
        assert!(r.paths(&main_tip, &feature_2, &merge).is_empty());
        // Without a merge in the range the plain range diff is unchanged.
        assert_eq!(r.paths(&main_tip, &feature_1, &feature_2), ["feature.txt"]);
    }

    /// A scratch repo with a `git` runner (stdout trimmed; panics on failure
    /// unless the test passes through `try_git`) and a file writer.
    struct Repo(tempfile::TempDir);

    impl Repo {
        fn new() -> Self {
            let repo = Repo(tempfile::tempdir().unwrap());
            for args in [
                &["init", "-q", "-b", "main"][..],
                &["config", "user.email", "t@example.com"],
                &["config", "user.name", "t"],
                &["config", "commit.gpgsign", "false"],
            ] {
                repo.git(args);
            }
            repo
        }

        fn try_git(&self, args: &[&str]) -> bool {
            std::process::Command::new("git")
                .args(args)
                .current_dir(self.0.path())
                .output()
                .unwrap()
                .status
                .success()
        }

        fn git(&self, args: &[&str]) -> String {
            let out = std::process::Command::new("git")
                .args(args)
                .current_dir(self.0.path())
                .output()
                .unwrap();
            assert!(out.status.success(), "git {args:?}");
            String::from_utf8(out.stdout).unwrap().trim().to_string()
        }

        /// Write `name`, commit it with `msg`, and return the new commit.
        fn commit(&self, name: &str, body: &str, msg: &str) -> String {
            std::fs::write(self.0.path().join(name), body).unwrap();
            self.git(&["add", "."]);
            self.git(&["commit", "-qm", msg]);
            self.git(&["rev-parse", "HEAD"])
        }

        fn paths(&self, base: &str, start: &str, end: &str) -> Vec<String> {
            let patches = local_range_diff(self.0.path(), base, start, end).expect("shas exist");
            let mut paths: Vec<_> = patches
                .iter()
                .map(|p| p.display_path().unwrap().display().to_string())
                .collect();
            paths.sort();
            paths
        }
    }

    #[test]
    fn local_range_diff_folds_every_base_merge_even_after_a_pull_merge() {
        let r = Repo::new();
        r.commit("a.txt", "a\n", "base");
        r.git(&["checkout", "-qb", "feature"]);
        let feature_1 = r.commit("feature.txt", "one\n", "feature 1");
        r.git(&["checkout", "-q", "main"]);
        r.commit("main1.txt", "1\n", "main 1");
        r.git(&["checkout", "-q", "feature"]);
        r.git(&["merge", "-q", "--no-edit", "main"]);
        r.git(&["checkout", "-q", "main"]);
        let main_tip = r.commit("main2.txt", "2\n", "main 2");
        r.git(&["checkout", "-q", "feature"]);
        r.git(&["merge", "-q", "--no-edit", "main"]);
        // A `git pull` on the PR branch: the newest merge joins two PR lines.
        r.git(&["checkout", "-qb", "remote-work"]);
        r.commit("remote.txt", "remote\n", "remote work");
        r.git(&["checkout", "-q", "feature"]);
        r.commit("local.txt", "local\n", "local work");
        r.git(&["merge", "-q", "--no-edit", "remote-work"]);
        let end = r.git(&["rev-parse", "HEAD"]);

        // Neither base merge's files show, though the newest merge is the pull.
        assert_eq!(
            r.paths(&main_tip, &feature_1, &end),
            ["local.txt", "remote.txt"]
        );
    }

    #[test]
    fn local_range_diff_shows_the_resolution_of_a_conflicted_base_merge() {
        let r = Repo::new();
        r.commit("a.txt", "a\n", "base");
        r.git(&["checkout", "-qb", "feature"]);
        let feature_1 = r.commit("a.txt", "feature\n", "feature edits a");
        r.git(&["checkout", "-q", "main"]);
        r.commit("a.txt", "main\n", "main edits a");
        let main_tip = r.commit("other.txt", "other\n", "main adds other");
        r.git(&["checkout", "-q", "feature"]);
        assert!(
            !r.try_git(&["merge", "-q", "--no-edit", "main"]),
            "conflicts"
        );
        std::fs::write(r.0.path().join("a.txt"), "resolved\n").unwrap();
        r.git(&["add", "."]);
        r.git(&["commit", "-qm", "Merge main"]);
        let merge = r.git(&["rev-parse", "HEAD"]);

        // other.txt came from the base branch; only the resolution of a.txt is
        // the PR's own change.
        assert_eq!(r.paths(&main_tip, &feature_1, &merge), ["a.txt"]);
    }

    #[test]
    fn local_range_diff_ignores_a_base_sha_that_is_not_an_object_id() {
        let r = Repo::new();
        r.commit("a.txt", "a\n", "base");
        r.git(&["checkout", "-qb", "feature"]);
        let feature_1 = r.commit("feature.txt", "one\n", "feature 1");
        r.git(&["checkout", "-q", "main"]);
        r.commit("main.txt", "main\n", "main moves on");
        r.git(&["checkout", "-q", "feature"]);
        r.git(&["merge", "-q", "--no-edit", "main"]);
        let merge = r.git(&["rev-parse", "HEAD"]);

        // `HEAD` and `main` would resolve; an id is required, so the plain
        // range diff (which lists main.txt) is used.
        for base in ["HEAD", "main", "--oneline", ""] {
            assert_eq!(
                r.paths(base, &feature_1, &merge),
                ["main.txt"],
                "base {base:?}"
            );
        }
    }

    #[test]
    fn local_range_diff_keeps_both_lines_of_a_pull_merge() {
        let r = Repo::new();
        let base = r.commit("a.txt", "a\n", "base");
        // Two lines of PR work that a `git pull` on the PR branch merged.
        r.git(&["checkout", "-qb", "remote-work"]);
        r.commit("remote.txt", "remote\n", "remote work");
        r.git(&["checkout", "-qb", "feature", &base]);
        r.commit("local.txt", "local\n", "local work");
        r.git(&["merge", "-q", "--no-edit", "remote-work"]);
        let merge = r.git(&["rev-parse", "HEAD"]);

        // The merged-in line is PR work, not the base branch: keep it.
        assert_eq!(r.paths(&base, &base, &merge), ["local.txt", "remote.txt"]);
    }

    #[test]
    fn local_range_diff_folds_both_parents_of_an_octopus_base_merge() {
        let r = Repo::new();
        let base = r.commit("a.txt", "a\n", "base");
        r.git(&["checkout", "-qb", "feature"]);
        r.commit("feature.txt", "one\n", "feature 1");
        r.git(&["checkout", "-qb", "base-x", &base]);
        r.commit("x.txt", "x\n", "base x");
        r.git(&["checkout", "-qb", "base-y", &base]);
        r.commit("y.txt", "y\n", "base y");
        // The base tip holds both independent branches, as a forge's base would.
        r.git(&["checkout", "-qb", "base-tip", "base-x"]);
        r.git(&["merge", "-q", "--no-edit", "base-y"]);
        let base_tip = r.git(&["rev-parse", "HEAD"]);
        r.git(&["checkout", "-q", "feature"]);
        r.git(&["merge", "-q", "--no-edit", "base-x", "base-y"]);
        let end = r.git(&["rev-parse", "HEAD"]);
        assert_eq!(
            r.git(&["rev-list", "--parents", "-1", &end])
                .split(' ')
                .count(),
            4
        );

        assert_eq!(r.paths(&base_tip, &base, &end), ["feature.txt"]);
    }

    #[test]
    fn join_returns_both_results_in_argument_order() {
        let (first, second) = join(|| "first", || 2);
        assert_eq!((first, second), ("first", 2));
    }

    #[test]
    #[should_panic(expected = "second failed")]
    fn join_re_raises_a_panic_from_the_spawned_side() {
        join(|| (), || -> () { panic!("second failed") });
    }

    fn init_repo_with_origin(url: &str) -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("tempdir");
        let repo = Repository::init(dir.path()).expect("init repo");
        repo.remote("origin", url).expect("add origin");
        dir
    }

    #[test]
    fn detects_github_repository_from_origin() {
        let _env = crate::TEST_ENV_LOCK
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        let dir = init_repo_with_origin("https://github.com/agavra/tuicr");
        assert_eq!(
            detect_forge_repository(dir.path()),
            Some(ForgeRepository::github("github.com", "agavra", "tuicr"))
        );
    }

    #[test]
    fn hostname_only_parser_claims_azure_but_leaves_other_hosts_alone() {
        let _env = crate::TEST_ENV_LOCK
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        assert_eq!(
            parse_any_remote_url_by_hostname("https://dev.azure.com/myorg/myproject/_git/myrepo"),
            Some(ForgeRepository::azure(
                "dev.azure.com",
                "myorg/myproject",
                "myrepo"
            ))
        );
        assert_eq!(
            parse_any_remote_url_by_hostname("git@gitlab.com:org/team/svc.git"),
            Some(ForgeRepository::gitlab("gitlab.com", "org/team", "svc"))
        );
        // The GitHub catch-all is excluded, so anything it would have claimed
        // falls through to the caller's own rule. Were it in the chain, its
        // first-two-segments reading would turn the last URL into `git/owner`.
        assert_eq!(
            parse_any_remote_url_by_hostname("https://github.com/agavra/tuicr"),
            None
        );
        assert_eq!(
            parse_any_remote_url_by_hostname("https://code.example.com/git/owner/repo"),
            None
        );
    }

    #[test]
    fn detects_gerrit_repository_from_a_canonical_ssh_port_remote() {
        let _env = crate::TEST_ENV_LOCK
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        // A neutral hostname on port 29418 is unambiguously Gerrit; without
        // this arm the GitHub catch-all would claim it as `platform/base`.
        let dir =
            init_repo_with_origin("ssh://jdoe@review.internal:29418/platform/frameworks/base");
        assert_eq!(
            detect_forge_repository(dir.path()),
            Some(ForgeRepository::gerrit(
                "review.internal",
                "platform/frameworks/base"
            ))
        );
    }

    #[test]
    fn leaves_github_enterprise_remotes_to_the_github_catch_all() {
        let _env = crate::TEST_ENV_LOCK
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        // Gerrit sits ahead of GitHub in the chain, so it must not claim a
        // self-hosted host that shows none of its signals.
        let dir = init_repo_with_origin("https://code.example.com/owner/repo.git");
        assert_eq!(
            detect_forge_repository(dir.path()),
            Some(ForgeRepository::github("code.example.com", "owner", "repo"))
        );
    }

    #[test]
    fn local_checkout_matches_when_origin_equals_target() {
        let _env = crate::TEST_ENV_LOCK
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        let dir = init_repo_with_origin("https://github.com/agavra/tuicr");
        let target = ForgeRepository::github("github.com", "agavra", "tuicr");
        assert_eq!(
            local_checkout_for_repo(dir.path(), &target),
            Some(dir.path().to_path_buf())
        );
    }

    #[test]
    fn local_checkout_rejects_mismatched_repo() {
        let _env = crate::TEST_ENV_LOCK
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        let dir = init_repo_with_origin("https://github.com/contributor/tuicr");
        let target = ForgeRepository::github("github.com", "agavra", "tuicr");
        assert_eq!(local_checkout_for_repo(dir.path(), &target), None);
    }

    #[test]
    fn local_checkout_returns_none_outside_a_repo() {
        let dir = tempfile::tempdir().expect("tempdir");
        let target = ForgeRepository::github("github.com", "agavra", "tuicr");
        assert_eq!(local_checkout_for_repo(dir.path(), &target), None);
    }

    #[test]
    fn local_checkout_matches_upstream_remote_in_fork_workflow() {
        let _env = crate::TEST_ENV_LOCK
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        let dir = init_repo_with_origin("https://github.com/contributor/tuicr");
        let repo = Repository::open(dir.path()).expect("open repo");
        repo.remote("upstream", "https://github.com/agavra/tuicr")
            .expect("add upstream");

        let target = ForgeRepository::github("github.com", "agavra", "tuicr");
        assert_eq!(
            local_checkout_for_repo(dir.path(), &target),
            Some(dir.path().to_path_buf())
        );
    }

    #[test]
    fn should_percent_encode_path_keeping_separators_and_escaping_percent() {
        assert_eq!(
            percent_encode_path("src/a file#?%.rs"),
            "src/a%20file%23%3F%25.rs"
        );
        assert_eq!(percent_encode_component("feat/x"), "feat%2Fx");
    }

    #[cfg(unix)]
    #[test]
    fn should_keep_a_backslash_in_a_unix_forge_path() {
        assert_eq!(forge_path(Path::new("a\\b/c.rs")), "a\\b/c.rs");
    }

    #[test]
    fn should_list_origin_once_in_remotes() {
        let dir = std::env::temp_dir().join(format!("tuicr-remotes-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let git = |args: &[&str]| {
            std::process::Command::new("git")
                .current_dir(&dir)
                .args(args)
                .output()
                .unwrap()
        };
        git(&["init", "-q"]);
        git(&["remote", "add", "origin", "https://github.com/a/b.git"]);
        git(&["remote", "add", "up", "https://github.com/c/d.git"]);
        let names: Vec<String> = remotes(&dir).into_iter().map(|(n, _)| n).collect();
        assert_eq!(names, ["origin", "up"]);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The `(kind, host, number)` `parse_any_pull_request_target` resolves
    /// `target` to.
    fn parsed_pr(target: &str) -> (ForgeKind, String, u64) {
        let parsed = parse_any_pull_request_target(target).expect(target);
        let repo = parsed.repository.expect(target);
        (repo.kind, repo.host, parsed.number)
    }

    // GitLab's parser also accepts `owner/repo#N` and `host/owner/repo#N`, so
    // the Gitea and GitHub parsers must run before it (ordering pins).
    #[test]
    fn parse_any_pull_request_target_routes_gitea_targets_before_gitlab() {
        assert_eq!(
            parsed_pr("gitea.example.com/owner/repo#5"),
            (ForgeKind::Gitea, "gitea.example.com".to_string(), 5)
        );
        assert_eq!(
            parsed_pr("https://codeberg.org/owner/repo/pulls/9"),
            (ForgeKind::Gitea, "codeberg.org".to_string(), 9)
        );
    }

    #[test]
    fn parse_any_pull_request_target_routes_github_targets_before_gitlab() {
        assert_eq!(
            parsed_pr("owner/repo#2"),
            (ForgeKind::GitHub, "github.com".to_string(), 2)
        );
        assert_eq!(
            parsed_pr("https://github.com/owner/repo/pull/1"),
            (ForgeKind::GitHub, "github.com".to_string(), 1)
        );
    }

    #[test]
    fn parse_any_pull_request_target_bare_number_has_no_repository() {
        let parsed = parse_any_pull_request_target("125").unwrap();
        assert_eq!(parsed.number, 125);
        assert_eq!(parsed.repository, None);
    }

    #[test]
    fn parse_any_pull_request_target_routes_known_forge_urls() {
        for (url, kind, host, number) in [
            (
                "https://bitbucket.org/ws/repo/pull-requests/3",
                ForgeKind::Bitbucket,
                "bitbucket.org",
                3,
            ),
            (
                "https://gitlab.com/group/project/-/merge_requests/4",
                ForgeKind::GitLab,
                "gitlab.com",
                4,
            ),
            (
                "https://dev.azure.com/org/project/_git/repo/pullrequest/7",
                ForgeKind::AzureDevOps,
                "dev.azure.com",
                7,
            ),
            (
                "https://gerrit.example.com/c/platform/base/+/42",
                ForgeKind::Gerrit,
                "gerrit.example.com",
                42,
            ),
        ] {
            assert_eq!(
                parsed_pr(url),
                (kind, host.to_string(), number),
                "url={url}"
            );
        }
    }

    #[test]
    fn parse_any_pull_request_target_rejects_unrecognized_target() {
        assert!(parse_any_pull_request_target("not a target").is_err());
    }
}
