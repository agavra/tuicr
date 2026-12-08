#!/usr/bin/env python3
# PR #1040: in the default comment editor, Ctrl-u deletes back to the start of the current line and keeps earlier lines.
from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo = repos.git_repo(s.dir / "repo")
    tui = s.start("-r", "HEAD~2..HEAD", cwd=repo, keep=True)
    tui.wait_for("Files · 0/8").keys("Escape")
    tui.cursor_on("4 ▌ second line")
    tui.keys("c").type("first").keys("M-Enter").type("drop me").wait_for("drop me")
    tui.keys("C-b", "C-b", "C-u").wait_gone("drop")  # Ctrl-u deletes `drop ` before the cursor
    tui.keys("Enter")
    tui.save()
    assert s.session_comments() == ["first\nme"], f"want Ctrl-u to keep the first line and `me`: {s.session_comments()}"
    tui.quit()
