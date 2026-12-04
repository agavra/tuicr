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
pub mod pr_open;
pub mod remote_comments;
pub mod remote_url;
pub mod selector;
pub mod submit;
pub mod traits;

use std::path::{Path, PathBuf};

use git2::Repository;

use crate::error::{Result, TuicrError};
use crate::forge::azure::az::parse_azure_remote_url;
use crate::forge::bitbucket::bkt::parse_bitbucket_remote_url;
use crate::forge::gerrit::api::parse_gerrit_remote_url;
use crate::forge::gitea::tea::parse_gitea_remote_url;
use crate::forge::github::gh::parse_github_remote_url;
use crate::forge::gitlab::glab::{parse_gitlab_remote_url, parse_gitlab_remote_url_by_hostname};
use crate::forge::traits::ForgeRepository;
use crate::vcs::VcsBackend;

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

/// The tree of `start` merged with the second parent of the newest merge
/// commit on the first-parent line of `start..end`, or `None` when there is no
/// such merge, its second parent is not on the base side (a `git pull` merge of
/// two PR lines), or git cannot merge (git older than 2.38 has no
/// `merge-tree --write-tree`). Callers then use the plain range diff.
///
/// A conflicted merge still yields a tree (with conflict markers), so the
/// resolution shows up in the diff, like `git show --remerge-diff`.
/// shortcut: only the newest merge's second parent is folded in, and octopus
/// merges use their second parent only, so an earlier merge of another base
/// side still shows; fold in every merge if that matters.
fn merged_in_old_side(
    repo_root: &Path,
    base_sha: &str,
    start_sha: &str,
    end_sha: &str,
) -> Option<String> {
    let range = format!("{start_sha}..{end_sha}");
    let merge = local_git::run_git_probe(
        repo_root,
        [
            "rev-list",
            "--first-parent",
            "--merges",
            "--max-count=1",
            range.as_str(),
        ],
    )
    .ok()?;
    let merge = merge.trim();
    if merge.is_empty() {
        return None;
    }
    let second_parent = format!("{merge}^2");
    // Exit 1 (not an ancestor) is an error here, which is the "no" answer.
    local_git::run_git_probe(
        repo_root,
        [
            "merge-base",
            "--is-ancestor",
            second_parent.as_str(),
            base_sha,
        ],
    )
    .ok()?;
    let merged = local_git::run_git_probe(
        repo_root,
        [
            "merge-tree",
            "--write-tree",
            "--no-messages",
            start_sha,
            second_parent.as_str(),
        ],
    );
    // Exit 1 is a conflicted merge; its output still starts with the tree id.
    // `--no-messages` keeps stderr empty, so the combined output is stdout.
    let output = match merged {
        Ok(out) => out,
        Err(err) if err.status == Some(1) => err.stderr,
        Err(_) => return None,
    };
    let tree = output.lines().next()?;
    local_git::is_hex_object_id(tree).then(|| tree.to_string())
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
/// `AZURE_DEVOPS_SERVER_URL`. Gitea then, which
/// recognizes its own public hosts by name and self-hosted ones through the
/// logins configured in `tea`. Gerrit follows: it is always self-hosted, so it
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

/// Serializes tests that point `GIT_SSH_COMMAND` at a stub transport.
#[cfg(test)]
pub(crate) static GIT_SSH_ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;
    use crate::forge::local_git::test_support::{clone_without_blobs, git, init_repo_with_commit};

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
        let write = |name: &str, body: &str| std::fs::write(dir.path().join(name), body).unwrap();
        git(&["init", "-q", "-b", "main"]);
        git(&["config", "user.email", "t@example.com"]);
        git(&["config", "user.name", "t"]);
        git(&["config", "commit.gpgsign", "false"]);
        write("a.txt", "a\n");
        git(&["add", "."]);
        git(&["commit", "-qm", "base"]);
        git(&["checkout", "-qb", "feature"]);
        write("feature.txt", "one\n");
        git(&["add", "."]);
        git(&["commit", "-qm", "feature 1"]);
        let feature_1 = git(&["rev-parse", "HEAD"]);
        write("feature.txt", "two\n");
        git(&["commit", "-qam", "feature 2"]);
        let feature_2 = git(&["rev-parse", "HEAD"]);
        git(&["checkout", "-q", "main"]);
        write("main.txt", "main\n");
        git(&["add", "."]);
        git(&["commit", "-qm", "main moves on"]);
        let main_tip = git(&["rev-parse", "HEAD"]);
        git(&["checkout", "-q", "feature"]);
        git(&["merge", "-q", "--no-edit", "main"]);
        let merge = git(&["rev-parse", "HEAD"]);

        let paths = |start: &str, end: &str| -> Vec<String> {
            let patches = local_range_diff(dir.path(), &main_tip, start, end).expect("shas exist");
            patches
                .iter()
                .map(|p| p.display_path().unwrap().display().to_string())
                .collect()
        };
        // Last PR commit plus the merge: only the commit's own file.
        assert_eq!(paths(&feature_1, &merge), ["feature.txt"]);
        // The merge alone changed nothing on the PR side.
        assert!(paths(&feature_2, &merge).is_empty());
        // Without a merge in the range the plain range diff is unchanged.
        assert_eq!(paths(&feature_1, &feature_2), ["feature.txt"]);
    }

    #[test]
    fn local_range_diff_keeps_both_lines_of_a_pull_merge() {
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
        let write = |name: &str, body: &str| std::fs::write(dir.path().join(name), body).unwrap();
        git(&["init", "-q", "-b", "main"]);
        git(&["config", "user.email", "t@example.com"]);
        git(&["config", "user.name", "t"]);
        git(&["config", "commit.gpgsign", "false"]);
        write("a.txt", "a\n");
        git(&["add", "."]);
        git(&["commit", "-qm", "base"]);
        let base = git(&["rev-parse", "HEAD"]);
        // Two lines of PR work that a `git pull` on the PR branch merged.
        git(&["checkout", "-qb", "remote-work"]);
        write("remote.txt", "remote\n");
        git(&["add", "."]);
        git(&["commit", "-qm", "remote work"]);
        git(&["checkout", "-qb", "feature", &base]);
        write("local.txt", "local\n");
        git(&["add", "."]);
        git(&["commit", "-qm", "local work"]);
        git(&["merge", "-q", "--no-edit", "remote-work"]);
        let merge = git(&["rev-parse", "HEAD"]);

        let patches = local_range_diff(dir.path(), &base, &base, &merge).expect("shas exist");
        let mut paths: Vec<_> = patches
            .iter()
            .map(|p| p.display_path().unwrap().display().to_string())
            .collect();
        paths.sort();
        // The merged-in line is PR work, not the base branch: keep it.
        assert_eq!(paths, ["local.txt", "remote.txt"]);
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
}
