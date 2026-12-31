#!/usr/bin/env python3
# Covers PR 8 (target selector fixes): shrinking the Local tab keeps the highlighted commit in view.
from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo = repos.git_repo(s.dir / "repo")
    for i in range(10):
        repos.git(repo, "commit", "--allow-empty", "-qm", f"selector commit {i}")
    tui = s.start(cwd=repo, rows=30)
    tui.wait_for("Unstaged changes").keys(*("j",) * 8).settle()
    selected = next(row.split("selector commit ")[1].split()[0] for row in tui.screen().splitlines() if "▸" in row)
    tui.resize(110, 8).settle()
    tui.check(rf"▸.*selector commit {selected}", "resized Local selector hides the highlighted commit")
    tui.quit()
