#!/usr/bin/env python3
# Covers PR 4 review: a legacy visualstudio.com SSH remote keeps its organization and project.
from pathlib import Path

from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo = repos.pr_repo(s.dir / "repo", origin="ssh://myorg@myorg.visualstudio.com:22/myproject/_git/myrepo")
    minbin = s.minimal_path(s.dir / "minbin", "git")
    az = Path(minbin) / "az"
    az.write_text('#!/bin/sh\nprintf "%s\\n" "$@" >&2\nexit 14\n')
    az.chmod(0o755)
    result = s.cli_result("--no-update-check", "pr", "42", cwd=repo, path=minbin)
    assert "dev.azure.com/myorg/myproject/_apis/git/repositories/myrepo/pullRequests/42" in result.out, (
        f"Azure legacy SSH remote lost its organization or project: {result.out}"
    )
