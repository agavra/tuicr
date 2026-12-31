#!/usr/bin/env python3
# Covers PR 8 (layout fixes): help opened from a resized fullscreen selector fits the current terminal.
from e2e import Scenario, scenario


@scenario
def main(s: Scenario) -> None:
    s.cols, s.rows = 200, 60
    tui = s.diff()
    tui.keys(":targets", "Enter").wait_for("Unstaged changes")
    # The harness's cmd() sends Escape first, which would leave the selector.
    tui.keys(":help", "Enter").wait_for(r"┌ Help \(")
    tui.keys("Escape").wait_gone(r"┌ Help \(")
    tui.resize(40, 6).settle().keys(":help", "Enter").settle()
    tui.check(r"┌ Help \(", "selector help is positioned outside the resized terminal")
    tui.keys("G").wait_for("Toggle this help")
    tui.keys("Escape").wait_gone("Toggle this help")
    tui.quit()
