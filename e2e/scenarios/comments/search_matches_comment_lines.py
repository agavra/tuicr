#!/usr/bin/env python3
# Diff search matches the comment lines that contain the text, and `n` / `N` step through them like code lines (#1114).
# Baseline: every row of the box, borders included, was a match, so the counter read too high and `n` crawled through.
from e2e import Scenario, scenario


@scenario
def main(s: Scenario) -> None:
    tui = s.diff()
    tui.cursor_on("1 ▌ delete me")
    tui.comment("delete me first\nunrelated text\nthen delete me again")
    tui.keys("g")
    tui.keys("/").type("delete me").keys("Enter")
    tui.wait_for(r"\[1/[0-9]+\]").expect(r"\[1/3\]")
    code = tui.cursor_row()
    assert "▌ delete me" in code, f"the cursor is not on the matching diff line: {code!r}"
    tui.keys("n").wait_for(r"\[2/3\]")
    assert "delete me first" in tui.cursor_row(), f"n skipped the first comment line: {tui.cursor_row()!r}"
    tui.keys("n").wait_for(r"\[3/3\]")
    assert "then delete me again" in tui.cursor_row(), f"n skipped the last comment line: {tui.cursor_row()!r}"
    tui.keys("N").wait_for(r"\[2/3\]")
    assert "delete me first" in tui.cursor_row(), f"N skipped the first comment line: {tui.cursor_row()!r}"
    tui.keys("N").wait_for(r"\[1/3\]")
    assert tui.cursor_row() == code, f"N did not leave the comment for the diff line: {tui.cursor_row()!r}"
    # N from a comment row that does not match goes to the nearest match above it
    tui.keys("n").wait_for(r"\[2/3\]")
    tui.keys("j").wait_for("▶.*unrelated text")
    tui.keys("N").wait_for("▶.*delete me first")
    tui.keys("k").wait_for("▶.*── L1 ")
    tui.keys("N").wait_for("▶.*▌ delete me")
    tui.quit()
