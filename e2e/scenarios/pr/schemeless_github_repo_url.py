#!/usr/bin/env python3
# Covers PR 4 review: --repo-url accepts a scheme-less GitHub Enterprise repository.
from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo = repos.pr_repo(s.dir / "repo")
    result = s.cli_result("--no-update-check", "--repo-url", "ghe.example.com/octo/demo", "pr", "1", cwd=repo)
    assert "tuicr-session: gh:octo/demo/pr/1@ghe.example.com" in result.out, (
        f"--repo-url should accept a scheme-less GitHub Enterprise host: {result.out}"
    )
