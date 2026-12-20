#!/usr/bin/env python3
# #1028 (part of #247): a review whose only progress is a file marked on one commit is still listed in the
# Sessions tab. Baseline listed a session only with comments or whole-review marks, so it was saved but hidden.
from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    r = repos.fresh(s.dir / "repo")
    repos.run(r, "git", "init", "-q", "-b", "main", str(r))
    repos.write(r / "a.txt", "one\n")
    repos.git(r, "add", "-A")
    repos.git(r, "commit", "-qm", "c1")
    repos.write(r / "a.txt", "one\ntwo\n")
    repos.git(r, "commit", "-qam", "c2")
    repos.write(r / "a.txt", "one\ntwo\nthree\n")
    repos.git(r, "commit", "-qam", "c3")
    tui = s.start("-r", "HEAD~2..HEAD", cwd=r)
    tui.wait_for("Files · 0/1").keys("Escape")
    tui.keys(")").wait_for(r"Commit Message \(").settle()  # c2 alone
    tui.cursor_on(r"═══ a\.txt").keys("r").wait_for("Files · 1/2")
    tui.save().quit()

    tui = s.start(cwd=r, keep=True)
    tui.wait_for("Unstaged changes")
    tui.keys("Tab", "Tab").wait_for(r" \d+ saved ")
    tui.expect(" 1 saved ")  # the Sessions tab hides the review otherwise
    tui.quit()
