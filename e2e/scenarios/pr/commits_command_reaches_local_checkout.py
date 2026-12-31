#!/usr/bin/env python3
# Covers #916 and #1094: from `tuicr pr 1` in a real checkout, `:commits` must reach the checkout's local targets
# (Unstaged changes, ...) and loading one must work (baseline had swapped in the PR no-op VCS: `:commits` answered
# "No commits or ..." and the selector never opened); and the Local tab's right-hand chip must name the checkout's VCS
# and branch (`git:<local branch>`), not the PR's virtual `file:` info.
from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo = repos.git_repo(s.dir / "repo")
    repos.git(repo, "remote", "add", "origin", "https://github.com/octo/demo.git")
    repos.git(repo, "checkout", "-qb", "local-work")
    tui = s.start("pr", "1", cwd=repo, env={"E2E_VARIANT": "threads_and_commits"})
    tui.wait_for("PR Description", 20)
    tui.cmd("commits")
    # :commits in PR mode did not open the local target selector
    tui.expect("Unstaged changes")
    # the Local tab's chip named the PR's virtual backend instead of the checkout
    tui.wait_for(r" git:local-work ")
    tui.reject(r"file:feature/greet")
    tui.keys("Enter")
    # local Unstaged changes did not load after leaving PR mode
    tui.expect("unstaged line")
    tui.reject("PR Mode", 1)
    tui.quit()
