#!/usr/bin/env python3
# Regression: reopening `-r <range>` without `--file` after a `-r <range> --file <draft>` review restores the draft
# saved with that review instead of showing only the committed files while keeping its hidden comment.
from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo = repos.git_repo(s.dir / "repo")
    repos.write(repo / "notes-draft.txt", "Draft notes line one\n")
    tui = s.start("-r", "HEAD~2..HEAD", "--file", "notes-draft.txt", cwd=repo, keep=True)
    tui.wait_for("Files · 0/9")
    tui.cursor_on(r"▌ Draft notes line one").comment("Draft review comment")
    tui.wait_for("Draft review comment")
    tui.quit()

    tui = s.start("-r", "HEAD~2..HEAD", cwd=repo, keep=True)
    tui.wait_for(r"Files · 0/\d+").settle()
    scr = tui.screen()
    assert "Files · 0/9" in scr and "notes-draft.txt" in scr, (
        "reopening the range without `--file` dropped the draft saved with the review:\n" + scr
    )
    tui.cursor_on(r"▌ Draft notes line one").wait_for("Draft review comment")
    tui.quit()

    # A deleted saved draft is skipped with a warning; the committed diff stays.
    (repo / "notes-draft.txt").unlink()
    tui = s.start("-r", "HEAD~2..HEAD", cwd=repo, keep=True)
    tui.wait_for("Files · 0/8").wait_for("Skipped saved draft")
    assert "notes-draft.txt" in tui.screen(), tui.screen()
    tui.reject("Draft notes line one")
    tui.quit()
