#!/usr/bin/env python3
# Covers PR 4 review: a capped GitHub commit response is complete when it includes the PR head.
from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo = repos.pr_repo(s.dir / "repo")
    result = s.cli_result(
        "--no-update-check",
        "pr",
        "1",
        cwd=repo,
        env={"E2E_GH_CAPPED_COMMITS": "includes-head", "E2E_VARIANT": "threads_and_commits"},
    )
    assert "tuicr-session: gh:octo/demo/pr/1" in result.out, (
        f"GitHub PR should open when the capped response contains its head: {result.out}"
    )
