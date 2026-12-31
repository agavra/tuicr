#!/usr/bin/env python3
# Covers #884: a parentless (root) Gerrit change diffs against the empty tree. Before, its base was an
# empty string, so the local `git diff <base>..<head>` failed and the change could not be opened.
from e2e.forge import gerrit_wait_open

from e2e import Scenario, scenario


@scenario
def main(s: Scenario) -> None:
    tui = s.gerrit_open("root")
    gerrit_wait_open(s, tui)
    tui.settle().keys("}")
    tui.wait_for("line two")  # else: root change diff not shown
    tui.quit()
