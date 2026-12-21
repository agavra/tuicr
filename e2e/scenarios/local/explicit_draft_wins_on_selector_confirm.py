#!/usr/bin/env python3
# Covers #998: reopening a saved `-r <range>` review with a different explicit `--file` draft persists that live
# list, so selecting the same review from the Sessions tab or confirming the same range in the Local commit selector
# keeps the live draft instead of swapping in the older saved one. The replaced draft's stored file entry and comment
# stay in the session row and export, and every open, resume and selector confirm warns that they remain.
from e2e import Scenario, grep, repos, scenario


def assert_replaced_warning(scr: str) -> None:
    assert "Replaced saved draft 'alpha.txt'" in scr and "saved comments remain in the session and export" in scr, (
        "missing warning explaining that the replaced draft's saved comment is still in the session/export:\n" + scr
    )


def assert_beta_only(scr: str) -> None:
    """The live draft shows, while alpha.txt is only named by the warning."""
    assert "beta.txt" in scr and "Beta draft line" in scr, scr
    assert "A alpha.txt" not in scr and "═══ alpha.txt" not in scr, (
        "the replaced draft file is still listed or shown in the diff:\n" + scr
    )
    assert "Alpha draft line" not in scr and "Alpha comment" not in scr, scr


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
    # replaces the saved one on disk, and the kept comment is explained.
    tui = s.start("-r", "HEAD~2..HEAD", "--file", "beta.txt", cwd=repo, keep=True)
    tui.wait_for("Files · 0/9").settle()
    scr = tui.screen()
    assert_replaced_warning(scr)
    assert_beta_only(scr)
    session = s.session()
    assert session.get("revision_draft_paths") == ["beta.txt"], session.get("revision_draft_paths")
    assert session.get("revision_replaced_draft_paths") == ["alpha.txt"], session.get("revision_replaced_draft_paths")
    files = session.get("files") or {}
    assert {"alpha.txt", "beta.txt"} <= set(files), sorted(files)
    assert len(files) == 10, sorted(files)
    assert "Alpha comment" in s.session_comments(), s.session_comments()
    out = s.dir / "replaced.md"
    tui.cmd(f"file {out}").wait_for("Review written to")
    markdown = out.read_text()
    assert grep(r"`alpha\.txt:1` - Alpha comment", markdown), markdown

    # The Sessions row accounts for the kept file and comment; selecting the
    # open row repeats the warning instead of silently swapping in the old draft.
    tui.cmd("sessions").wait_for(r"1 comments · 0/10 files").settle()
    tui.keys("Enter")
    tui.wait_for("Files · 0/9").settle()
    scr = tui.screen()
    assert_replaced_warning(scr)
    assert_beta_only(scr)
    out = s.dir / "after-sessions.md"
    tui.cmd(f"file {out}").wait_for("Review written to")
    markdown = out.read_text()
    assert grep(r"`alpha\.txt:1` - Alpha comment", markdown), markdown

    # Confirming the same commits in the Local commit selector keeps the live
    # draft and repeats the warning about the replaced draft's kept comment.
    tui.cmd("commits").wait_for("Unstaged changes")
    tui.keys("j", "j", "Space", "Space", "Enter")
    tui.wait_for("Files · 0/9").settle()
    scr = tui.screen()
    assert_replaced_warning(scr)
    assert_beta_only(scr)
    tui.reject("Alpha comment")
    out = s.dir / "after-selector.md"
    tui.cmd(f"file {out}").wait_for("Review written to")
    markdown = out.read_text()
    assert grep(r"`alpha\.txt:1` - Alpha comment", markdown), markdown
    tui.quit()

    # Reopening the range without `--file` restores the persisted live draft
    # and still explains the replaced draft's kept comment.
    tui = s.start("-r", "HEAD~2..HEAD", cwd=repo, keep=True)
    tui.wait_for("Files · 0/9").settle()
    scr = tui.screen()
    assert_replaced_warning(scr)
    assert_beta_only(scr)
    out = s.dir / "reopen.md"
    tui.cmd(f"file {out}").wait_for("Review written to")
    markdown = out.read_text()
    assert grep(r"`alpha\.txt:1` - Alpha comment", markdown), markdown
    tui.quit()
