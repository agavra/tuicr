#!/usr/bin/env python3
# Covers PR 4 (s05-002): a filesystem origin does not hide the hosted remote.
from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo = repos.pr_repo(s.dir / "repo")
    repos.git(repo, "remote", "add", "upstream", "https://github.com/octo/demo.git")
    for origin in (str(s.dir / "mirrors" / "demo.git"), (s.dir / "mirrors" / "demo.git").as_uri()):
        repos.git(repo, "remote", "set-url", "origin", origin)
        tui = s.start("pr", "1", cwd=repo)
        tui.wait_for("PR Description")
        views = [c["argv"] for c in tui.forge_calls() if c["argv"][:2] == ["pr", "view"]]
        assert views and all(argv[argv.index("--repo") + 1] == "octo/demo" for argv in views), (
            f"GitHub should skip filesystem origin {origin}: {views}"
        )
        tui.quit()
