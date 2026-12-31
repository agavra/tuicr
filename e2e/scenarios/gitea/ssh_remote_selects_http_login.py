#!/usr/bin/env python3
# Covers PR 4 review: an SSH checkout uses its unambiguous tea login's HTTP authority.
from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    for index, url in enumerate(
        ("ssh://git@git.corp.example:2222/octo/demo.git", "git@git.corp.example:octo/demo.git")
    ):
        repo = repos.pr_repo(s.dir / f"repo-{index}", origin=url)
        tui = s.start("pr", "1", name=f"ssh-{index}", cwd=repo, env={"E2E_GT_SSH_LOGIN": "1"})
        tui.wait_for("PR Description|not a recognized|requires", allow_dead=True)
        tui.check("git.corp.example:3000/octo/demo", "Gitea SSH checkout should use the login's HTTP authority")
        tui.forge_expect(r'"--login", "work"')
        tui.quit()
