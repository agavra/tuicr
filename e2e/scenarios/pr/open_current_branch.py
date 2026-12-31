#!/usr/bin/env python3
# `tuicr pr` with no target:
# - opens the PR whose head is the checked-out branch. The fake gh lists #3 on feature/greet-v2 first, then #1 on
#   feature/greet and #2 on fix/feature: only the exact head-branch match (#1) may be opened.
# - on a branch no open PR uses, fails before the TUI, pointing at `tuicr pr <number>`. The same fake lists PRs on
#   feature/greet-v2, feature/greet and fix/feature: each contains `feature`, none is it, so none may be picked.
from e2e.tui import read_forge_log

from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo = repos.pr_repo(s.dir / "repo")

    # match path: `tuicr pr` on feature/greet opens exactly PR #1.
    repos.git(repo, "checkout", "-q", "-b", "feature/greet")
    tui = s.start("pr", cwd=repo, env={"E2E_VARIANT": "branch_scan"}, name=f"{s.name}_match")
    tui.wait_for("Add greeting and tweak README")
    tui.expect("hello from the PR")
    tui.forge_expect('"pr", "list"')
    views = [c["argv"][2] for c in tui.forge_calls(lambda c: c["argv"][:2] == ["pr", "view"])]
    assert set(views) == {"1"}, f"`tuicr pr` on feature/greet viewed PRs {views}, not only #1"
    tui.keys(":q", "Enter")  # `q` alone is only a hint
    tui.wait_exit()

    # no-match path: switch away from feature/greet and delete it before creating `feature` to avoid a Git ref
    # namespace collision (git refuses `feature` while `feature/greet` exists).
    repos.git(repo, "checkout", "-q", "main")
    repos.git(repo, "branch", "-D", "feature/greet")
    repos.git(repo, "checkout", "-q", "-b", "feature")
    r = s.cli_result("--no-update-check", "pr", cwd=repo, env={"E2E_VARIANT": "branch_scan"}, name=f"{s.name}_nomatch")
    assert r.rc == 1, f"expected exit 1, got {r.rc}: {r.out}"
    assert "No open pull request found for branch `feature`" in r.out, f"no branch diagnostic: {r.out}"
    assert "tuicr pr <number>" in r.out, f"no hint: {r.out}"
    calls = [c["argv"][:2] for c in read_forge_log(s.path_of(f"{s.name}_nomatch") / "forge.log")]
    assert ["pr", "list"] in calls and ["pr", "view"] not in calls, f"expected a PR list and no PR view: {calls}"
