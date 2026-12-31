#!/usr/bin/env python3
# Covers PR 8 (target selector fixes): shrinking the Pull Requests tab keeps the highlighted PR in view.
from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo = repos.pr_repo(s.dir / "repo")
    tui = s.start(cwd=repo, rows=30, env={"E2E_LIST_ROWS": "16"})
    tui.wait_for("Pull Requests").keys("Tab").wait_for("16 loaded")
    tui.keys(*("j",) * 8).wait_for("▸.*Row 9 ")
    tui.resize(110, 8).settle()
    tui.check("▸.*Row 9 ", "resized Pull Requests selector hides the highlighted PR")
    tui.quit()
