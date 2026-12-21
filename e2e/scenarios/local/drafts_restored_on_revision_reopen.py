#!/usr/bin/env python3
# Covers #998: reopening `-r <range>` without `--file` after a `-r <range> --file <draft>` review restores the draft
# saved with that review instead of showing only the committed files while keeping its hidden comment. A saved draft
# deleted from disk is skipped with a warning on every reopen, keeps its saved path and exported comment, and comes
# back when the file is restored.
from e2e import Scenario, grep, repos, scenario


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

    # A deleted saved draft is skipped with a warning on every reopen; its
    # saved path, comment and export stay with the review.
    (repo / "notes-draft.txt").unlink()
    tui = s.start("-r", "HEAD~2..HEAD", cwd=repo, keep=True)
    tui.wait_for("Files · 0/8").wait_for("Skipped saved draft")
    scr = tui.screen()
    assert "notes-draft.txt" in scr and "saved comments kept" in scr, scr
    tui.reject("Draft notes line one")
    tui.reject("Draft review comment")
    output = s.dir / "review-reopen-skipped.md"
    tui.cmd(f"file {output}").wait_for("Review written to")
    markdown = output.read_text()
    assert grep(r"`notes-draft\.txt:1` - Draft review comment", markdown), markdown
    tui.save()
    tui.quit()

    tui = s.start("-r", "HEAD~2..HEAD", cwd=repo, keep=True)
    tui.wait_for("Files · 0/8").wait_for("Skipped saved draft")
    tui.quit()

    # Restoring the draft file brings the draft and its comment back.
    repos.write(repo / "notes-draft.txt", "Draft notes line one\n")
    tui = s.start("-r", "HEAD~2..HEAD", cwd=repo, keep=True)
    tui.wait_for("Files · 0/9")
    tui.cursor_on(r"▌ Draft notes line one").wait_for("Draft review comment")
    tui.reject("Skipped saved draft")
    tui.quit()
