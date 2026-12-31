#!/usr/bin/env python3
# In a review of commits plus the working tree narrowed to one commit, deselecting that commit leaves its diff on
# screen. Expanding hidden context must keep reading the file at that commit, not the working copy.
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
    repos.write(r / "f.txt", "\n".join(rows) + "\n")

    tui = s.start("-r", "HEAD~2..HEAD", "-w", cwd=r)
    tui.wait_for("row 25 WORKTREE").keys(";k")
    tui.keys("j", "j", "j", "Enter")  # past the staged and unstaged rows and the newest commit
    tui.wait_for("row 40 FIRST").wait_gone("row 25 WORKTREE")
    tui.keys("Space").wait_for("▢.*first change").expect("row 40 FIRST")
    tui.keys(";l").cursor_on("expand").keys("Enter").wait_for(r"\brow 30\b")
    tui.reject("WORKTREE").expect(r"\brow 25\b")  # else: a commit's context came from the working copy
    # A reload shows what an empty selection stands for, the whole review, and reads its context there again.
    tui.cmd("e").wait_for("row 25 WORKTREE")
    tui.quit()
