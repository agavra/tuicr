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
    # After the first save, the cursor rests in the saved box. Walk `k` back to the anchor row; the bar cap is now
    # painted at col 5 so the row reads "4╭▌ second line".
    tui.cursor_on(r"4.?▌ second line")
    tui.comment("second on L4").wait_for("second on L4")
    scr = tui.screen()
    # Each saved single-line box ends with a `╰` bottom border. The bug makes the second box's bar cap `╭` overwrite
    # the first box's `╰` at column 5, leaving only one `╰` glyph visible below the anchor row.
    closes = sum(1 for ln in scr.split("\n") if "╰" in ln)
    assert closes >= 2, (
        f"only {closes} `╰` bottom border(s) visible after two single-line comments on the same anchor; the second "
        f"box's bar cap overwrote the first box's closing glyph.\n{scr}"
    )
    tui.quit()
