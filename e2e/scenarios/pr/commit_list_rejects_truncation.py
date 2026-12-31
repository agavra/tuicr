#!/usr/bin/env python3
# Covers PR 4 (s05-005): GitHub's 250-commit REST cap must not silently hide the newest commits.
from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo = repos.pr_repo(s.dir / "repo")
    result = s.cli_result(
        "--no-update-check",
        "pr",
        "1",
        cwd=repo,
        env={"E2E_GH_CAPPED_COMMITS": "1", "E2E_VARIANT": "threads_and_commits"},
    )
    assert result.rc != 0 and "250 commits" in result.out, f"GitHub should report the REST commit cap: {result.out}"
