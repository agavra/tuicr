#!/usr/bin/env python3
# Covers PR 8 (UI modal fixes): a saved-session deletion shows its question and both choices at 24 rows.
from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo = repos.git_repo(s.dir / "repo")
    tui = s.start(cwd=repo, rows=24)
    tui.wait_for("Unstaged changes").keys("Enter")
    tui.wait_for("unstaged line").comment("keep this draft", key="C")
    tui.quit()
    tui = s.start(cwd=repo, rows=24, keep=True)
    tui.wait_for("Unstaged changes").keys("Tab", "Tab").wait_for("1 comments")
    tui.keys("d", "d").wait_for("Delete this saved review")
    tui.check(r"\[[yY]\].*\[[nN]\]", "short confirmation hides the yes and no choices")
    tui.keys("n").wait_gone("Delete this saved review").expect("1 comments")
    tui.quit()
