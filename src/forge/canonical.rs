//! Resolve a GitHub repository's "canonical" identity — i.e. the upstream
//! parent of a fork — so PR listings against a local `origin` that points at
//! a fork (e.g. `agavra/slatedb`) reach the repo where PR activity actually
//! lives (`slatedb/slatedb`).
//!
//! The resolver is intentionally non-fatal: any failure (no `gh` binary,
//! auth missing, network down, repo private, non-fork response) falls back
//! to the supplied origin so a tuicr session degrades to the historical
//! behavior instead of erroring out.
#![allow(dead_code)]

use serde::Deserialize;

use crate::forge::github::gh::{GhCommandRunner, SystemGhRunner};
use crate::forge::traits::{ForgeKind, ForgeRepository};

/// Resolve `origin` to its canonical (parent) repository. Order:
///   1. `override_repo` (resolved from `--repo-url`, `--remote` or the `remote` config key) wins, no I/O.
///   2. `gh api repos/<owner>/<repo>` parent lookup.
///   3. Fall back to `origin` if the lookup fails or the repo is not a fork.
pub fn resolve_canonical_repository(
    origin: &ForgeRepository,
    override_repo: Option<&ForgeRepository>,
    runner: &dyn GhCommandRunner,
) -> ForgeRepository {
    if let Some(repo) = override_repo {
        return repo.clone();
    }
    match fetch_parent(origin, runner) {
        Some(parent) => parent,
        None => origin.clone(),
    }
}

/// Pick the repository `tuicr pr` opens the PR on: the target's own
/// repository (`owner/repo#N`, a URL), then `override_repo`, then the
/// canonical repository of the local `origin`. The parent lookup is a network
/// round trip, so it only runs when the first two leave the choice to `origin`.
pub fn pr_target_repository(
    target_repo: Option<&ForgeRepository>,
    override_repo: Option<&ForgeRepository>,
    origin: Option<&ForgeRepository>,
    runner: &dyn GhCommandRunner,
) -> Option<ForgeRepository> {
    if let Some(instance) =
        target_repo.filter(|repo| repo.kind == ForgeKind::Gerrit && repo.name.is_empty())
    {
        return [override_repo, origin]
            .into_iter()
            .flatten()
            .find(|repo| super::gerrit::api::matches_legacy_change_repository(instance, repo))
            .or(Some(instance))
            .cloned();
    }
    target_repo.or(override_repo).cloned().or_else(|| {
        origin.map(|origin| match origin.kind {
            // Canonical resolution (fork parent lookup) only works for GitHub.
            ForgeKind::GitHub => resolve_canonical_repository(origin, None, runner),
            _ => origin.clone(),
        })
    })
}

/// `pr_target_repository` with the system `gh` runner, so callers outside
/// `src/forge/` never name a concrete forge runner.
pub fn pr_target_repository_default(
    target_repo: Option<&ForgeRepository>,
    override_repo: Option<&ForgeRepository>,
    origin: Option<&ForgeRepository>,
) -> Option<ForgeRepository> {
    pr_target_repository(target_repo, override_repo, origin, &SystemGhRunner)
}

/// Repository the PR list queries: `override_repo` if set, else the canonical
/// repository of `origin` (its fork parent on GitHub, `origin` itself on every
/// other forge). Uses the system `gh` runner for the parent lookup.
pub fn list_repository(
    origin: ForgeRepository,
    override_repo: Option<ForgeRepository>,
) -> ForgeRepository {
    list_repository_with(origin, override_repo, &SystemGhRunner)
}

fn list_repository_with(
    origin: ForgeRepository,
    override_repo: Option<ForgeRepository>,
    runner: &dyn GhCommandRunner,
) -> ForgeRepository {
    pr_target_repository(None, override_repo.as_ref(), Some(&origin), runner).unwrap_or(origin)
}

#[derive(Deserialize)]
struct RepoView {
    parent: Option<ParentRepo>,
}

#[derive(Deserialize)]
struct ParentRepo {
    /// `parent.full_name` is `"<owner>/<repo>"`. The host is inherited from
    /// the origin: GitHub does not let a fork live on a different host than
    /// its parent, so we don't need to re-parse it from the response.
    full_name: String,
}

fn fetch_parent(origin: &ForgeRepository, runner: &dyn GhCommandRunner) -> Option<ForgeRepository> {
    // `gh api repos/<owner>/<repo>` returns a JSON object with `parent` set
    // only when the repo is a fork. We ask for just the two fields we need
    // via `--jq` so the response stays small.
    let endpoint = format!("repos/{}/{}", origin.owner, origin.name);
    let mut args = vec![
        "api".to_string(),
        endpoint,
        "--jq".to_string(),
        "{ parent: (.parent | if . == null then null else { full_name: .full_name } end) }"
            .to_string(),
    ];
    if origin.host != "github.com" {
        args.push("--hostname".to_string());
        args.push(origin.host.clone());
    }

    let output = runner.run(&args).ok()?;
    let view: RepoView = serde_json::from_str(&output).ok()?;
    let parent = view.parent?;
    let (owner, name) = parent.full_name.split_once('/')?;
    if owner.is_empty() || name.is_empty() {
        return None;
    }
    Some(ForgeRepository::github(origin.host.clone(), owner, name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::forge::github::gh::{GhCommandError, GhCommandResult};
    use std::cell::RefCell;

    #[derive(Default)]
    struct FakeRunner {
        response: RefCell<Option<GhCommandResult<String>>>,
        calls: RefCell<Vec<Vec<String>>>,
    }

    impl FakeRunner {
        fn with_ok(body: &str) -> Self {
            let me = Self::default();
            *me.response.borrow_mut() = Some(Ok(body.to_string()));
            me
        }

        fn with_err(err: GhCommandError) -> Self {
            let me = Self::default();
            *me.response.borrow_mut() = Some(Err(err));
            me
        }
    }

    impl GhCommandRunner for FakeRunner {
        fn run(&self, args: &[String]) -> GhCommandResult<String> {
            self.calls.borrow_mut().push(args.to_vec());
            self.response
                .borrow_mut()
                .take()
                .unwrap_or(Err(GhCommandError::Failed {
                    status: Some(1),
                    stderr: "no response configured".to_string(),
                }))
        }
    }

    fn fork() -> ForgeRepository {
        ForgeRepository::github("github.com", "agavra", "slatedb")
    }

    fn upstream() -> ForgeRepository {
        ForgeRepository::github("github.com", "slatedb", "slatedb")
    }

    #[test]
    fn should_return_override_without_calling_gh() {
        // given
        let runner = FakeRunner::default();
        let override_repo = upstream();
        // when
        let resolved = resolve_canonical_repository(&fork(), Some(&override_repo), &runner);
        // then
        assert_eq!(resolved, upstream());
        assert!(
            runner.calls.borrow().is_empty(),
            "override must short-circuit the gh api call"
        );
    }

    #[test]
    fn should_not_look_up_parent_when_target_names_its_repository() {
        // given — `tuicr pr slatedb/slatedb#1` from a fork checkout
        let runner = FakeRunner::default();
        // when
        let resolved = pr_target_repository(Some(&upstream()), None, Some(&fork()), &runner);
        // then
        assert_eq!(resolved, Some(upstream()));
        assert!(runner.calls.borrow().is_empty(), "no gh api call expected");
    }

    #[test]
    fn should_not_look_up_parent_when_an_override_names_the_repository() {
        // given — `tuicr pr 1 --repo-url …` from a fork checkout
        let runner = FakeRunner::default();
        // when
        let resolved = pr_target_repository(None, Some(&upstream()), Some(&fork()), &runner);
        // then
        assert_eq!(resolved, Some(upstream()));
        assert!(runner.calls.borrow().is_empty(), "no gh api call expected");
    }

    #[test]
    fn should_open_on_a_non_github_origin_without_a_lookup() {
        // given — a GitLab checkout; fork parents are only resolved on GitHub
        let runner = FakeRunner::default();
        let origin = ForgeRepository {
            kind: ForgeKind::GitLab,
            ..fork()
        };
        // when
        let resolved = pr_target_repository(None, None, Some(&origin), &runner);
        // then
        assert_eq!(resolved, Some(origin));
        assert!(runner.calls.borrow().is_empty(), "no gh api call expected");
    }

    #[test]
    fn should_open_on_origin_parent_when_target_has_no_repository() {
        // given — `tuicr pr 1` from a fork checkout
        let runner = FakeRunner::with_ok(r#"{"parent":{"full_name":"slatedb/slatedb"}}"#);
        // when
        let resolved = pr_target_repository(None, None, Some(&fork()), &runner);
        // then
        assert_eq!(resolved, Some(upstream()));
    }

    #[test]
    fn should_return_parent_when_gh_reports_fork() {
        // given
        let runner = FakeRunner::with_ok(r#"{"parent":{"full_name":"slatedb/slatedb"}}"#);
        // when
        let resolved = resolve_canonical_repository(&fork(), None, &runner);
        // then
        assert_eq!(resolved, upstream());
    }

    #[test]
    fn should_preserve_origin_host_on_enterprise() {
        // given — fork lives on a GitHub Enterprise host
        let ghe_fork = ForgeRepository::github("ghe.internal", "agavra", "slatedb");
        let runner = FakeRunner::with_ok(r#"{"parent":{"full_name":"slatedb/slatedb"}}"#);
        // when
        let resolved = resolve_canonical_repository(&ghe_fork, None, &runner);
        // then — parent inherits the GHE host (GitHub doesn't allow cross-host forks)
        assert_eq!(
            resolved,
            ForgeRepository::github("ghe.internal", "slatedb", "slatedb")
        );
        // and — the --hostname flag was passed to gh
        let calls = runner.calls.borrow();
        let last = calls.last().expect("expected a gh call");
        assert!(last.iter().any(|a| a == "--hostname"));
        assert!(last.iter().any(|a| a == "ghe.internal"));
    }

    #[test]
    fn should_fall_back_to_origin_when_repo_is_not_a_fork() {
        // given — the canonical repo itself; `parent` is null
        let runner = FakeRunner::with_ok(r#"{"parent":null}"#);
        // when
        let resolved = resolve_canonical_repository(&upstream(), None, &runner);
        // then
        assert_eq!(resolved, upstream());
    }

    #[test]
    fn should_fall_back_to_origin_when_gh_fails() {
        // given — gh not installed, auth missing, offline, etc.
        let runner = FakeRunner::with_err(GhCommandError::MissingGh);
        // when
        let resolved = resolve_canonical_repository(&fork(), None, &runner);
        // then — degrade silently to the detected origin
        assert_eq!(resolved, fork());
    }

    #[test]
    fn should_fall_back_to_origin_when_response_is_malformed() {
        // given
        let runner = FakeRunner::with_ok("not json");
        // when
        let resolved = resolve_canonical_repository(&fork(), None, &runner);
        // then
        assert_eq!(resolved, fork());
    }

    #[test]
    fn should_fall_back_to_origin_when_parent_full_name_is_malformed() {
        // given — full_name missing the slash
        let runner = FakeRunner::with_ok(r#"{"parent":{"full_name":"no-slash"}}"#);
        // when
        let resolved = resolve_canonical_repository(&fork(), None, &runner);
        // then
        assert_eq!(resolved, fork());
    }

    #[test]
    fn should_list_override_or_origin_off_github_without_calling_gh() {
        for kind in [
            ForgeKind::GitLab,
            ForgeKind::Gitea,
            ForgeKind::Bitbucket,
            ForgeKind::AzureDevOps,
            ForgeKind::Gerrit,
        ] {
            // given
            let runner = FakeRunner::default();
            let origin = ForgeRepository { kind, ..fork() };
            let override_repo = ForgeRepository { kind, ..upstream() };
            // when
            let without = list_repository_with(origin.clone(), None, &runner);
            let with = list_repository_with(origin.clone(), Some(override_repo.clone()), &runner);
            // then
            assert_eq!(without, origin, "{kind:?}");
            assert_eq!(with, override_repo, "{kind:?}");
            assert!(
                runner.calls.borrow().is_empty(),
                "{kind:?}: no gh api call expected"
            );
        }
    }

    #[test]
    fn should_list_override_on_github_without_calling_gh() {
        // given
        let runner = FakeRunner::default();
        // when
        let resolved = list_repository_with(fork(), Some(upstream()), &runner);
        // then
        assert_eq!(resolved, upstream());
        assert!(runner.calls.borrow().is_empty(), "no gh api call expected");
    }

    #[test]
    fn should_list_fork_parent_on_github() {
        // given
        let runner = FakeRunner::with_ok(r#"{"parent":{"full_name":"slatedb/slatedb"}}"#);
        // when
        let resolved = list_repository_with(fork(), None, &runner);
        // then
        assert_eq!(resolved, upstream());
        assert_eq!(runner.calls.borrow().len(), 1);
    }

    #[test]
    fn should_list_origin_on_github_when_parent_lookup_fails() {
        // given
        let runner = FakeRunner::default();
        // when
        let resolved = list_repository_with(fork(), None, &runner);
        // then
        assert_eq!(resolved, fork());
    }
}
