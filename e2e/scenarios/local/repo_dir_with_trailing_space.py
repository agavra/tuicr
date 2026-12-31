#!/usr/bin/env python3
# Covers slop audit s08-006: tuicr trimmed the repository root jj, hg and git print, so in a directory whose name ends
# in a space every later command ran in a path that does not exist. Needs real jj.
from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    s.use_jj()
    repo = repos.jj_repo(s.dir / "repo ")
    r = s.cli_result("--no-update-check", "-r", "@", cwd=repo)
    assert "No such file" not in r.out and "Failed to run" not in r.out, f"tuicr left the repository:\n{r.out}"
    tui = s.start("-r", "@", cwd=repo)
    tui.wait_for("a wip").expect(r"A d\.txt")
    tui.quit()
