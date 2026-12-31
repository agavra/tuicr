#!/usr/bin/env python3
# Covers slop audit s08-008: tuicr separated hg log records with U+0001, so a commit whose message holds that character
# vanished from the selector and could not be reviewed. Needs real Mercurial.
from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    s.use_hg()
    repo = repos.fresh(s.dir / "repo")
    repos.run(repo, "hg", "init", "-q", ".")
    repos.write(repo / "a.txt", "one\n")
    repos.run(repo, "hg", "add", "-q", ".")
    repos.run(repo, "hg", "commit", "-q", "-u", "e2e", "-m", 'odd \x01 "subject"\n\nbody text')
    repos.write(repo / "a.txt", "two\n")
    repos.run(repo, "hg", "commit", "-q", "-u", "e2e", "-m", "plain commit")

    tui = s.start(cwd=repo)
    tui.wait_for("plain commit")
    tui.check(r'odd .*"subject"', "the commit with a control character in its message is not listed")
    tui.quit()
