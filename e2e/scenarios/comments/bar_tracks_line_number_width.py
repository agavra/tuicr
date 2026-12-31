#!/usr/bin/env python3
# Covers s09-006: the comment-box vertical bar glyph (`│`/`╭`) used to stamp at a fixed column 5 of the diff pane,
# which for 5-digit line numbers (lineno_width=5) overwrote the FIFTH digit of the anchor row's line number.
from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo = repos.empty_repo(s.dir / "repo")
    # ~10050-line file: lineno_width jumps from 4 to 5 once any file holds a 5-digit line number.
    repos.write(repo / "big.txt", "".join(f"line {i}\n" for i in range(1, 10051)))
    repos.git(repo, "add", "-A")
    repos.git(repo, "commit", "-qm", "wide")
    content = "".join(f"line {i}\n" for i in range(1, 10051))
    content = content.replace("line 10048\n", "line 10048 changed\n", 1)
    repos.write(repo / "big.txt", content)
    repos.git(repo, "commit", "-qam", "touch wide line")

    tui = s.start("-r", "HEAD~1..HEAD", cwd=repo, keep=True)
    tui.wait_for("Files · 0/2").keys("Escape")
    tui.cursor_on(r"10048 ▌ line 10048 changed")
    tui.keys("c").wait_for("^ COMMENT ")
    tui.type("note on the long line").keys("Enter")
    tui.wait_saved_comment("note on the long line")
    tui.wait_for(r"── L10048 ─")
    scr = tui.screen()
    # The bar cap `╭` must land AT or past the stage cell (col `lineno_width + 1` of the pane), leaving the five
    # digits of 10048 intact in the gutter. Before the fix, the painter stamped at the fixed column 5 and chopped
    # the last digit off, turning the row's gutter into `1004╭` instead of `10048╭`.
    anchor_rows = [ln for ln in scr.split("\n") if "line 10048 changed" in ln]
    assert anchor_rows, f"no anchor row found after commenting\n{scr}"
    anchor = anchor_rows[0]
    assert "10048╭" in anchor, (
        f"the anchor-row gutter does not show the full 5-digit line number followed by `╭`:\n{anchor!r}"
    )
    assert "1004╭" not in anchor, f"the gutter still shows the bar cap at col 5 (hiding the 5th digit):\n{anchor!r}"
    box_tops = [ln for ln in scr.split("\n") if "├" in ln and "L10048" in ln]
    assert box_tops, f"no comment box top border found for L10048\n{scr}"
    assert anchor.index("╭") == box_tops[0].index("├"), (
        f"comment bar cap `╭` (col {anchor.index('╭')}) is misaligned with box connector `├` "
        f"(col {box_tops[0].index('├')}):\n{anchor!r}\n{box_tops[0]!r}"
    )
    tui.quit()
