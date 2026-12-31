#!/usr/bin/env python3
# Covers s09-001: unified-view add/del row-background painter classifies by the second span's foreground, which
# matches between [ISSUE] comment-type labels and deletions (same red in the default theme), so an ISSUE box's top
# border row ("── [ISSUE] L4 ──") used to get a diff-del background painted across the whole row.
from e2e import Scenario, repos, scenario, sgr


@scenario
def main(s: Scenario) -> None:
    repo = repos.git_repo(s.dir / "repo")
    repos.write(
        s.dir / "config/tuicr/config.toml",
        'comment_types = [{ id = "issue", definition = "problem" }]\n',
    )
    tui = s.start("-r", "HEAD~2..HEAD", cwd=repo, keep=True)
    tui.wait_for("Files · 0/8").keys("Escape")
    tui.cursor_on("3   first line")  # a context row (no diff add/del bg)
    tui.keys("c").wait_for(r"Add \[ISSUE\]")
    tui.type("boom").keys("Enter")
    tui.wait_saved_comment("boom")
    tui.wait_for(r"── \[ISSUE\] L3 ─")
    scr = tui.screen(colors=True)
    box_top = next((ln for ln in scr.split("\n") if "[ISSUE] L3" in sgr.plain(ln)), "")
    assert box_top, f"no [ISSUE] L3 box top on screen\n{sgr.plain(scr)}"
    dash_cells = [bg for ch, _, bg in sgr.cells(box_top) if ch == "─"]
    assert dash_cells, f"[ISSUE] L3 row has no `─` cells to sample\n{box_top!r}"
    # The whole-row diff-del paint picks a single bg and stamps every cell with it; if even the dash fills share one
    # bg different from the page background, the painter mis-tinted this comment-box row as a deletion.
    uniform_bg = len(set(dash_cells)) == 1 and dash_cells[0] != ""
    assert not uniform_bg, (
        f"ISSUE comment-box top row is painted with a solid add/del-style background (bg={dash_cells[0]!r}): the "
        f"unified row-bg painter mis-classified it as a deletion.\n{box_top!r}"
    )
    tui.quit()
