#!/usr/bin/env python3
# Covers PR 4 (s06-043): review pagination keeps going when a short middle page reports a remaining total.
from e2e import Scenario, scenario


@scenario
def main(s: Scenario) -> None:
    tui = s.forge_open("https://gitea.example.com/octo/demo.git", env={"E2E_GT_SHORT_REVIEW_PAGE": "1"})
    tui.wait_forge_log(r"reviews\?page=2").wait_for("review from page one")
    tui.check("review from page three", "Gitea should display the review beyond the short page")
    tui.quit()
