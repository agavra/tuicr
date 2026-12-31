#!/usr/bin/env python3
# #1028 (part of #247): a review whose only progress is a file marked on one commit is still listed in the
# Sessions tab. Baseline listed a session only with comments or whole-review marks, so it was saved but hidden.
from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    r = repos.three_commit_repo(s.dir / "repo")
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
