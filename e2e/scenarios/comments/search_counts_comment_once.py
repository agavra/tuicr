#!/usr/bin/env python3
# Diff search counts a matching comment once, however many rows its box takes, and `n` leaves it in one step (#1114).
# Baseline: every row of the box, borders included, was a match, so the counter read too high and `n` crawled through.
from e2e import Scenario, scenario


@scenario
def main(s: Scenario) -> None:
    tui = s.diff()
    tui.cursor_on("1 ▌ delete me")
    tui.comment("why delete me here")
    tui.keys("g")
    tui.keys("/").type("delete me").keys("Enter")
    tui.wait_for(r"\[1/[0-9]+\]").expect(r"\[1/2\]")
    first = tui.cursor_row()
    assert "▌ delete me" in first, f"the cursor is not on the matching diff line: {first!r}"
    tui.keys("n").wait_for(r"\[2/2\]")
    assert "── L1 " in tui.cursor_row(), f"the cursor is not on the comment: {tui.cursor_row()!r}"
    tui.keys("n").wait_for(r"\[1/2\]")
    assert tui.cursor_row() == first, f"n did not leave the comment in one step: {tui.cursor_row()!r}"
    tui.keys("N").wait_for(r"\[2/2\]")
    # a new search from inside the box finds that comment, not the next match
    tui.keys("j", "Escape").wait_gone(r"\[[0-9]/2\]")
    tui.keys("/").type("delete me").keys("Enter")
    tui.wait_for(r"\[[0-9]/2\]").expect(r"\[2/2\]")
    assert "── L1 " in tui.cursor_row(), f"the search skipped the comment under the cursor: {tui.cursor_row()!r}"
    tui.quit()
