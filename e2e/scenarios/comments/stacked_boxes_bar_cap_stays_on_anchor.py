#!/usr/bin/env python3
# Covers s09-005: the comment-box bar painter measured the anchor's source-line range as a count of screen rows and
# subtracted it from each box's logical position. With two single-line boxes stacked on the same anchor, the second
# box's bar cap (`╭`) landed one row above itself — right on the first box's bottom border (`╰`), overwriting it.
from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo = repos.git_repo(s.dir / "repo")
    tui = s.start("-r", "HEAD~2..HEAD", cwd=repo, keep=True)
    tui.wait_for("Files · 0/8").keys("Escape")
    tui.cursor_on("4 ▌ second line")
    tui.comment("first on L4").wait_for("first on L4")
    tui.cursor_on(r"4.?▌ second line")  # bar cap shifts the row display to "4╭▌ second line"
    tui.comment("second on L4").wait_for("second on L4")
    scr = tui.screen()
    # The anchor row for L4 must retain its SINGLE `╭` bar cap, not pick up a second cap from the stacked box. Every
    # covered box's own `╰` closing row must survive — before the fix the second bar's cap stamped over the first
    # box's closing glyph, leaving one `╰` visible instead of two.
    closes = sum(1 for ln in scr.split("\n") if "╰" in ln)
    assert closes >= 2, (
        f"only {closes} `╰` bottom border(s) visible after two single-line comments on the same anchor; the second "
        f"box's bar cap overwrote the first box's closing glyph.\n{scr}"
    )
    anchor_row = next((ln for ln in scr.split("\n") if "second line" in ln and "▌" in ln), "")
    assert anchor_row, f"no L4 anchor row visible\n{scr}"
    caps = anchor_row.count("╭")
    assert caps == 1, (
        f"expected exactly one `╭` cap on the L4 anchor row (both stacked comments share it); found {caps}.\n"
        f"{anchor_row!r}"
    )
    tui.quit()
