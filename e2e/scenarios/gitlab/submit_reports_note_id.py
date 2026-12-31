#!/usr/bin/env python3
# Covers PR 4 (s05-004): published discussions and summary notes return real numeric receipt IDs.
from e2e import Scenario, pr_comment, scenario


@scenario
def main(s: Scenario) -> None:
    tui = s.forge_open("https://gitlab.com/octo/demo.git")
    pr_comment(tui, "inline receipt")
    tui.cmd("submit comment").wait_for("Submit review to GitLab").keys("y").wait_for("Submitted GitLab review")
    tui.check("Submitted GitLab review #73", "GitLab discussion receipt should use the posted note ID")
    tui.keys(";c").wait_for("COMMENT").keys("summary receipt").keys("Enter").wait_for("summary receipt")
    tui.cmd("submit comment").wait_for("Submit review to GitLab").keys("y").wait_for("Submitted GitLab review")
    tui.check("Submitted GitLab review #7", "GitLab summary receipt should use the posted note ID")
    tui.quit()
