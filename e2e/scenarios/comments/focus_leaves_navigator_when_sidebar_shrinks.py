#!/usr/bin/env python3
# Covers PR 8 (layout fixes): shrinking the sidebar returns keyboard focus to the file tree.
from e2e import Scenario, scenario


@scenario
def main(s: Scenario) -> None:
    tui = s.diff()
    tui.comment("keep this draft", key="C").wait_for(r"Comments · 1/1")
    tui.keys("Tab", "Tab").settle()  # diff -> commits -> comments
    tui.resize(110, 12).settle().wait_gone("Comments ·")
    tui.keys("i").settle().check("└ i ", "focus stayed in the hidden comment navigator after shrinking")
    tui.keys("Escape").wait_gone("└ i ")
    tui.quit()
