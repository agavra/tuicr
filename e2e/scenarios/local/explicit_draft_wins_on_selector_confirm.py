#!/usr/bin/env python3
# Covers #998: reopening a saved `-r <range>` review with a different explicit `--file` draft persists that live
# list, so selecting the same review from the Sessions tab or confirming the same range in the Local commit selector
# keeps the live draft instead of swapping in the older saved one.
from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo = repos.git_repo(s.dir / "repo")
    repos.write(repo / "alpha.txt", "Alpha draft line\n")
    repos.write(repo / "beta.txt", "Beta draft line\n")
    tui = s.start("-r", "HEAD~2..HEAD", "--file", "alpha.txt", cwd=repo, keep=True)
    tui.wait_for("Files · 0/9")
    tui.cursor_on(r"▌ Alpha draft line").comment("Alpha comment")
    tui.wait_for("Alpha comment")
    tui.quit()

    # Reopen the same range with a different explicit draft; the live list
    # must replace the saved one on disk too.
    tui = s.start("-r", "HEAD~2..HEAD", "--file", "beta.txt", cwd=repo, keep=True)
    tui.wait_for("Files · 0/9")
    scr = tui.screen()
    assert "beta.txt" in scr and "alpha.txt" not in scr, scr
    session = s.session()
    assert session.get("revision_draft_paths") == ["beta.txt"], session.get("revision_draft_paths")

    # Selecting the open row from the Sessions tab keeps the live draft.
    tui.cmd("sessions").wait_for("1 comments")
    tui.keys("Enter")
    tui.wait_for("Files · 0/9").settle()
    scr = tui.screen()
    assert "beta.txt" in scr and "alpha.txt" not in scr, (
        "resuming the current row from Sessions swapped in the old saved draft:\n" + scr
    )

    # Confirming the same commits in the Local commit selector keeps it too.
    tui.cmd("commits").wait_for("Unstaged changes")
    tui.keys("j", "j", "Space", "Space", "Enter")
    tui.wait_for("Files · 0/9").settle()
    scr = tui.screen()
    assert "beta.txt" in scr and "alpha.txt" not in scr, (
        "confirming the same range in the commit selector swapped in the old saved draft:\n" + scr
    )
    tui.reject("Alpha comment")
    tui.quit()

    # Reopening the range without `--file` restores the persisted live draft.
    tui = s.start("-r", "HEAD~2..HEAD", cwd=repo, keep=True)
    tui.wait_for("Files · 0/9")
    scr = tui.screen()
    assert "beta.txt" in scr and "alpha.txt" not in scr, scr
    tui.reject("Skipped saved draft")
    tui.quit()
