#!/usr/bin/env python3
# Covers audit finding s02-005: in a review of commits plus the working tree, narrowing to one commit shows that
# commit's diff, so expanding hidden context must read the file at that commit too, not the working copy.
from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    r = repos.empty_repo(s.dir / "repo")
    rows = [f"row {i}" for i in range(1, 61)]

    def commit(message: str) -> None:
        repos.write(r / "f.txt", "\n".join(rows) + "\n")
        repos.git(r, "add", "-A")
        repos.git(r, "commit", "-qm", message)

    commit("base")
    rows[39] = "row 40 FIRST"
    commit("first change")
    rows[49] = "row 50 SECOND"
    commit("second change")
    rows[24] = "row 25 WORKTREE"
    repos.write(r / "f.txt", "\n".join(rows) + "\nrow 61 WORKTREE\n")

    tui = s.start("-r", "HEAD~2..HEAD", "-w", cwd=r)
    tui.wait_for("row 25 WORKTREE").keys(";k")
    tui.keys("j", "j", "j", "Enter")  # past the staged and unstaged rows and the newest commit
    tui.wait_for("row 40 FIRST").wait_gone("row 25 WORKTREE")
    tui.keys(";l").cursor_on("expand").keys("Enter")
    tui.wait_for(r"\brow 30\b")
    screen = tui.screen()
    assert "row 25 WORKTREE" not in screen, f"context of a commit's diff came from the working copy:\n{screen}"
    tui.expect(r"\brow 25\b")
    # The gap after the last hunk ends where the commit's file ends (60 rows), not where the working copy does.
    tui.cursor_on("row 43").keys("j").wait_for("▶.*expand").keys("Enter")
    tui.wait_for("▶.*row 44").keys("G").wait_for(r"\brow 60\b")
    tui.reject("SECOND|WORKTREE")
    tui.quit()
