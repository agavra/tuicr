#!/usr/bin/env python3
# Covers #998: resuming a saved `-r <range> --file <draft>` review from the Sessions tab restores the draft file
# and its comment (UI and export); a draft deleted from disk is skipped with a warning on every resume, keeps its
# saved path and comments for export, survives save, and comes back once the file is restored.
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

    tui = s.start(cwd=repo, keep=True)
    tui.wait_for("Unstaged changes")
    tui.keys("Tab", "Tab").wait_for("1 comments")
    tui.keys("Enter")
    tui.wait_for(r"Files · 0/\d+").settle()
    scr = tui.screen()
    assert "Files · 0/9" in scr and "notes-draft.txt" in scr, (
        "resuming the saved `-r --file` session dropped the draft file from the review:\n" + scr
    )
    tui.cursor_on(r"▌ Draft notes line one").wait_for("Draft review comment")
    output = s.dir / "review.md"
    tui.cmd(f"file {output}").wait_for("Review written to")
    markdown = output.read_text()
    assert grep(r"`notes-draft\.txt:1` - Draft review comment", markdown), markdown
    tui.quit()

    # A draft removed from disk is skipped with a warning, but its saved path,
    # comment and export stay with the review.
    (repo / "notes-draft.txt").unlink()
    tui = s.start(cwd=repo, keep=True)
    tui.wait_for("Unstaged changes")
    tui.keys("Tab", "Tab").wait_for("1 comments")
    tui.keys("Enter")
    tui.wait_for("Files · 0/8").wait_for("Skipped saved draft")
    scr = tui.screen()
    assert "notes-draft.txt" in scr and "saved comments kept" in scr, (
        "missing-draft warning did not name the path or the kept comments:\n" + scr
    )
    tui.reject("Draft notes line one")
    tui.reject("Draft review comment")
    output = s.dir / "review-skipped.md"
    tui.cmd(f"file {output}").wait_for("Review written to")
    markdown = output.read_text()
    assert grep(r"`notes-draft\.txt:1` - Draft review comment", markdown), markdown
    tui.save()
    tui.quit()
    session = s.session()
    assert session.get("revision_draft_paths") == ["notes-draft.txt"], session.get("revision_draft_paths")
    review = session["files"]["notes-draft.txt"]
    line_comments = review.get("line_comments", {}).get("1", [])
    assert any(c.get("content") == "Draft review comment" for c in line_comments), review

    # Saving after the skip keeps the warning on the next resume.
    tui = s.start(cwd=repo, keep=True)
    tui.wait_for("Unstaged changes")
    tui.keys("Tab", "Tab").wait_for("1 comments")
    tui.keys("Enter")
    tui.wait_for("Files · 0/8").wait_for("Skipped saved draft")
    tui.quit()

    # Restoring the draft file brings the draft and its comment back.
    repos.write(repo / "notes-draft.txt", "Draft notes line one\n")
    tui = s.start(cwd=repo, keep=True)
    tui.wait_for("Unstaged changes")
    tui.keys("Tab", "Tab").wait_for("1 comments")
    tui.keys("Enter")
    tui.wait_for("Files · 0/9")
    tui.cursor_on(r"▌ Draft notes line one").wait_for("Draft review comment")
    tui.reject("Skipped saved draft")
    output = s.dir / "review-restored.md"
    tui.cmd(f"file {output}").wait_for("Review written to")
    markdown = output.read_text()
    assert grep(r"`notes-draft\.txt:1` - Draft review comment", markdown), markdown
    tui.quit()
