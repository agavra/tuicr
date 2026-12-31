#!/usr/bin/env python3
# Covers PR 2, s01-001: prune scopes reviews to the repo name even with slug punctuation.
import json
from pathlib import Path

from e2e import Scenario, repos, scenario, wait_cmd


@scenario
def main(s: Scenario) -> None:
    for name in ("proj@v2", "a:b", "branchy"):
        repo = repos.git_repo(s.dir / name)
        if name == "branchy":
            repos.git(repo, "checkout", "-qb", "review@v2")
        tui = s.start("-w", cwd=repo, keep=True).wait_for("unstaged line")
        active = [row for row in json.loads(s.cli("review", "list", "--all")) if row["active"]]
        assert len(active) == 1, active
        path = Path(active[0]["path"])
        assert path.exists(), path
        # Leave an empty session behind the way an interrupted TUI does.
        tui.kill()
        wait_cmd(10, lambda: all(not row["active"] for row in json.loads(s.cli("review", "list", "--all"))))

        shorthand = name.split("@")[0] if "@" in name else "wrong-repo"
        s.cli("review", "prune", "--empty", "--repo", shorthand, cwd=s.dir / "work")
        assert path.exists(), f"prune for {shorthand!r} deleted the empty review for {name!r}"

        rows = json.loads(s.cli("review", "list", "--repo", name, cwd=s.dir / "work"))
        assert [row["path"] for row in rows] == [str(path)], f"could not list reviews for {name!r}: {rows}"
        rows = json.loads(s.cli("review", "prune", "--empty", "--repo", name, cwd=s.dir / "work"))
        assert [row["path"] for row in rows] == [str(path)] and not path.exists(), (rows, path)
