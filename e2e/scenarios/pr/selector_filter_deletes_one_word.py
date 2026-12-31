#!/usr/bin/env python3
# Covers PR 2, s01-005: word deletion in the PR selector keeps the rest of the filter.
from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo = repos.pr_repo(s.dir / "repo")
    tui = s.start(cwd=repo, env={"E2E_LIST_ROWS": "5"})
    tui.wait_for("Pull Requests").settle().keys("Tab").wait_for("Row 1 ")
    tui.keys("/").wait_for("enter apply")
    for key in ("C-w", "M-BSpace"):
        tui.type("first second").wait_for(r"^ /first second ")
        tui.keys(key).wait_gone("first second")
        tui.check(r"^ /first ", f"{key} erased the entire PR filter instead of its last word")
        tui.keys("C-u").wait_gone(r"^ /first ")
    tui.keys("Escape").wait_gone("enter apply").quit()
