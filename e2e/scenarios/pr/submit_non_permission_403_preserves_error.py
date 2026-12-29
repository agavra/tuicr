#!/usr/bin/env python3
# Covers #1019: a non-permission HTTP 403 on review submit surfaces the real error instead of missing write permission.
from e2e import Scenario, pr_comment, scenario


@scenario
def main(s: Scenario) -> None:
    tui = s.pr_open(env={"E2E_SUBMIT_ERROR": "gh: You have exceeded a secondary rate limit (HTTP 403)"})
    pr_comment(tui, "inline comment")
    tui.cmd("submit comment").wait_for("Submit review to GitHub").keys("y")
    tui.wait_for("secondary rate limit")
    assert "pull request write permission" not in tui.screen(), tui.screen()
    tui.quit()
