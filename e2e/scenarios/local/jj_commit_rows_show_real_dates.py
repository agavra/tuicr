#!/usr/bin/env python3
# Covers slop audit s08-043: jj prints timestamps as `2020-01-02 03:04:05.000 +00:00`, which tuicr could not parse and
# silently replaced with the current time, so every jj commit was dated "just now". Needs real jj.
from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    s.use_jj()
    repo = repos.fresh(s.dir / "repo")
    old = ("jj", "--quiet", "--config", "debug.commit-timestamp='2020-01-02T03:04:05+00:00'")
    repos.run(repo, *old, "git", "init", ".")
    repos.write(repo / "a.txt", "one\n")
    repos.run(repo, *old, "describe", "-m", "ancient change")
    repos.run(repo, "jj", "--quiet", "new", "-m", "fresh change")
    repos.write(repo / "a.txt", "two\n")

    tui = s.start(cwd=repo)
    tui.wait_for("ancient change").expect("fresh change.* just now")
    tui.check(r"ancient change.* \d+y\b", "a commit from 2020 is not dated years ago")
    tui.quit()
