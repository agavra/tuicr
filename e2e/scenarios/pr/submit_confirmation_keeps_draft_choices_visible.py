#!/usr/bin/env python3
# Covers PR 8 (submit confirmation fixes): the pending-review notice and controls fit with the commit pane open.
from e2e import Scenario, pr_comment, scenario


@scenario
def main(s: Scenario) -> None:
    tui = s.pr_open(cols=80, rows=24)
    pr_comment(tui, "draft review")
    tui.cmd("submit draft").wait_for(r"Push pending GitHub review\?")
    tui.check(r"\[y\] push draft.*\[n\] cancel", "short submit confirmation hides the draft choices")
    tui.check("finish it in GitHub", "short submit confirmation hides the draft publication notice")
    tui.keys("n").wait_gone("Push pending GitHub review")
    tui.quit()
