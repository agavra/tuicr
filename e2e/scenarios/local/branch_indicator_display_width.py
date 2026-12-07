#!/usr/bin/env python3
# Regression following #906: the Local tab's branch indicator also uses terminal columns.
from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo = repos.git_repo(s.dir / "repo")
    columns = []
    for name, branch in (("ascii", "abcdefghij"), ("wide", "界界界界界")):
        repos.git(repo, "switch", "-c", branch)
        tui = s.start(cwd=repo, name=name, cols=60)
        tui.wait_for("Staged changes")
        strip = next(line for line in tui.screen().splitlines() if "Pull Requests" in line and "Sessions" in line)
        indicator = f"git:{branch}"
        assert indicator in strip, f"Local branch indicator is truncated: {strip!r}"
        # Everything before the branch indicator is ASCII.
        columns.append(strip.index(indicator))
        tui.quit()
    assert columns[0] == columns[1], f"Local branch indicator starts in different columns: {columns}"
