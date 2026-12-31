#!/usr/bin/env python3
# Covers #1094. Covers the selector's Local tab in PR mode: its right-hand chip must name the checkout's VCS and branch
# (`git:<local branch>`). Baseline read `app.vcs_info`, which PR mode swaps for the PR's virtual `file:` info, so the
# Local tab showed `file:<PR head branch>` (`file:feature/greet`).
from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo = repos.git_repo(s.dir / "repo")
    repos.git(repo, "remote", "add", "origin", "https://github.com/octo/demo.git")
    repos.git(repo, "checkout", "-qb", "local-work")
    tui = s.start("pr", "1", cwd=repo, env={"E2E_VARIANT": "threads_and_commits"})
    tui.wait_for("PR Description", 20)
    tui.cmd("commits")
    # barrier: a row only the Local tab draws
    tui.wait_for("Unstaged changes")
    # the Local tab's chip named the PR's virtual backend instead of the checkout
    tui.wait_for(r" git:local-work ")
    tui.reject(r"file:feature/greet")
    tui.keys("Escape").quit()
