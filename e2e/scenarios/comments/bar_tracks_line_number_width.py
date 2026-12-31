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
    # Edit line 10048 so a hunk sits at a 5-digit anchor.
    content = "".join(f"line {i}\n" for i in range(1, 10051))
    content = content.replace("line 10048\n", "line 10048 changed\n", 1)
    repos.write(repo / "big.txt", content)
    repos.git(repo, "commit", "-qam", "touch wide line")

    tui = s.start("-r", "HEAD~1..HEAD", cwd=repo, keep=True)
    tui.wait_for("Files · 0/2").keys("Escape")
    tui.cursor_on(r"10048 ▌ line 10048 changed")  # 5 digits visible before any bar is drawn
    tui.keys("c").wait_for("^ COMMENT ")
    tui.type("note on the long line").keys("Enter")
    tui.wait_saved_comment("note on the long line")
    tui.wait_for(r"── L10048 ─")
    scr = tui.screen()
    # The anchor row (line 10048) must still carry all five digits + the add/mod marker. A `│` stamped at column
    # 5 would show up as "1004│8 ▌line 10048 changed" (a digit gone and `│` where it used to be).
    anchor_rows = [ln for ln in scr.split("\n") if "line 10048 changed" in ln]
    assert anchor_rows, f"no anchor row found after commenting\n{scr}"
    anchor = anchor_rows[0]
    assert "10048" in anchor, (
        f"the anchor row no longer shows its 5-digit line number intact; the comment-box bar stamped a glyph into it:"
        f"\n{anchor!r}\n{scr}"
    )
    tui.quit()
