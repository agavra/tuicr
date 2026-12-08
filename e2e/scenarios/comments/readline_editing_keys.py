#!/usr/bin/env python3
# PR #1040: the default comment editor takes the readline keys Ctrl-b, Ctrl-f, Ctrl-d, Delete, Alt-d and Ctrl-k.
from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo = repos.git_repo(s.dir / "repo")
    tui = s.start("-r", "HEAD~2..HEAD", cwd=repo, keep=True)
    tui.wait_for("Files · 0/8").keys("Escape")
    tui.cursor_on("4 ▌ second line")
    tui.keys("c").type("drop keep mex tail").wait_for("drop keep mex tail")
    tui.keys("C-a", "M-d").wait_gone("drop keep")  # Alt-d deletes the word after the cursor
    tui.keys("C-d")  # Ctrl-d deletes the space under the cursor
    tui.keys(*["C-f"] * 8)  # Ctrl-f moves to just past `keep mex`
    tui.keys("C-k").wait_gone("tail")  # Ctrl-k kills to the end of the line
    tui.keys("C-b", "DC")  # Ctrl-b steps back onto `x`, Delete removes it
    tui.keys("Enter")
    tui.keys("m").wait_for("keep me")  # jump to the saved comment
    tui.save()
    assert s.session_comments() == ["keep me"], (
        f"want the comment `keep me` from the readline edits: {s.session_comments()}"
    )
    tui.quit()
