#!/usr/bin/env python3
# Covers slop audit s08-008: tuicr separated jj log records with U+0001, so a change whose description holds that
# character vanished from the selector and could not be reviewed. Needs real jj.
from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    s.use_jj()
    repo = repos.fresh(s.dir / "repo")
    repos.run(repo, "jj", "--quiet", "git", "init", ".")
    repos.write(repo / "a.txt", "one\n")
    repos.run(repo, "jj", "--quiet", "describe", "-m", 'odd \x01 "subject"\n\nbody text')
    repos.run(repo, "jj", "--quiet", "new", "-m", "plain change")
    repos.write(repo / "a.txt", "two\n")

    tui = s.start(cwd=repo)
    tui.wait_for("plain change")
    tui.check(r'odd .*"subject"', "the change with a control character in its description is not listed")
    tui.quit()
