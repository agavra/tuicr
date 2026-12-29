#!/usr/bin/env python3
# PR #1030 review: in a PR, marking then unmarking a file on one commit must leave the whole PR's mark on it.
# Baseline: the unmark also dropped the cumulative mark, though PR mode never derives it from commit marks.
from e2e import Scenario, scenario


@scenario
def main(s: Scenario) -> None:
    tui = s.pr_open()
    tui.wait_for("hello from the PR").keys("Escape")
    tui.cursor_on(r"═══ README\.md").keys("r").wait_for(r"▣ M README\.md")
    tui.keys(";k").keys("j", "Enter")  # bbbbbbb alone: its own diff of README.md
    tui.wait_for(r"Commit Message \(bbbbbbb\)").wait_for("line from commit B").keys("Escape")
    tui.cursor_on(r"═══ README\.md").keys("r").wait_for(r"▣ M README\.md")
    tui.keys("r").wait_for(r"▢ M README\.md")
    tui.keys(")").wait_for(r"Commit Message \(aaaaaaa\)")
    tui.keys(")").wait_gone(r"Commit Message \(").wait_for("hello from the PR").settle()
    tui.check(r"▣ M README\.md", "unmarking one commit dropped the whole PR's mark")
    tui.quit()
