#!/usr/bin/env python3
# Covers the review of slop audit s08-008: with HGENCODING=latin1, Mercurial cuts a non-ASCII author name out of the
# address in Latin-1, which tuicr cannot decode. The selector must list the commit under the real name. Needs real
# Mercurial.
from e2e import Scenario, because, repos, scenario


@scenario
def main(s: Scenario) -> None:
    s.use_hg()
    repo = repos.fresh(s.dir / "repo")
    repos.run(repo, "hg", "init", "-q", ".")
    repos.write(repo / "a.txt", "one\n")
    repos.run(repo, "hg", "add", "-q", ".")
    author = "André <andré@example.invalid>"
    repos.run(repo, "hg", "--encoding", "utf-8", "commit", "-q", "-u", author, "-m", "tidy the café")
    repos.write(repo / "a.txt", "two\n")

    tui = s.start(cwd=repo, env={"HGENCODING": "latin1"})
    with because("tuicr did not start with commits by a non-ASCII author"):
        tui.wait_for("Unstaged changes")
    tui.check("tidy the café.* andré", "the commit is not listed with its author")
    tui.quit()
