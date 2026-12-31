#!/usr/bin/env python3
# Covers PR 4 review: the PR opens without fetching the patch again when only the base tip moves.
from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo = repos.pr_repo(s.dir / "repo")
    env = {"E2E_GH_MOVING_BASE_TIP": "1", "E2E_VARIANT": "threads_and_commits"}
    result = s.cli_result("--no-update-check", "pr", "1", cwd=repo, env=env)
    assert "tuicr-session: gh:octo/demo/pr/1" in result.out, (
        f"PR should open when the base tip moves but the merge base stays put: {result.out}"
    )
    tui = s.start("pr", "1", name="opened", cwd=repo, env=env).wait_for("PR Description")
    diffs = [c for c in tui.forge_calls() if c["argv"][:2] == ["pr", "diff"]]
    assert len(diffs) == 1, "an unchanged merge base should keep the first diff"
    tui.quit()
