#!/usr/bin/env python3
# Covers PR 8 (file-tree prompt fixes): a paste wider than 65,535 cells keeps the cursor at the right edge.
from e2e.tui import tmux

from e2e import Scenario, scenario


@scenario
def main(s: Scenario) -> None:
    tui = s.diff()
    tui.keys(";h", "i").wait_for("└ i ")
    tui.paste("R" * 65536).wait_for("└ i R+")
    x, y = map(int, tmux("display-message", "-p", "-t", tui.session, "#{cursor_x} #{cursor_y}").stdout.split())
    prompt = next(row for row in tui.screen().splitlines() if "└ i R" in row)
    assert tui.screen().splitlines()[y] == prompt and x >= prompt.index("└ i R") + 10, (
        f"cursor wrapped to column {x} after a long tree-filter paste"
    )
    tui.keys("Escape").wait_gone("└ i R")
    tui.quit()
