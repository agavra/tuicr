#!/usr/bin/env python3
# Runner self-test (expect PASS): cursor_on matches a row that takes exactly `steps` presses of j to reach.
from e2e import Scenario, must_fail, repos, scenario

EXPECTED = "PASS"  # asserted by e2e/selftest/run.py

PAGER = """
import os, sys, tty
tty.setraw(0)
at = 0
while True:
    rows = "".join(("▶ " if i == at else "  ") + f"row {i}\\r\\n" for i in range(4))
    sys.stdout.write("\\x1b[2J\\x1b[H" + rows)
    sys.stdout.flush()
    if os.read(0, 1) == b"j":
        at = min(at + 1, 3)
"""


@scenario
def main(s: Scenario) -> None:
    pager = repos.write(s.dir / "pager.py", PAGER)
    tui = s.start_cmd(["python3", str(pager)])
    tui.wait_for("▶ row 0", 5)
    tui.cursor_on("row 2", 2)
    must_fail(lambda: tui.cursor_on("row 9", 1), "cursor_on passed for a row that does not exist")
