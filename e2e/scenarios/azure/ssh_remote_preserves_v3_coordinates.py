#!/usr/bin/env python3
# Covers PR 4 (s06-008): Azure SSH remotes preserve a project or repository named v3.
from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo = repos.pr_repo(s.dir / "repo")
    minbin = s.minimal_path(s.dir / "minbin", "git")
    for ssh in ("git@ssh.dev.azure.com:v3/myorg/v3/myrepo", "ssh://git@ssh.dev.azure.com/v3/myorg/myproject/v3"):
        repos.git(repo, "remote", "set-url", "origin", ssh)
        result = s.cli_result("--no-update-check", "pr", "42", cwd=repo, path=minbin)
        assert result.rc != 0 and "Azure DevOps integration needs" in result.out, (
            f"Azure SSH remote not recognised: {ssh}: {result.out}"
        )
