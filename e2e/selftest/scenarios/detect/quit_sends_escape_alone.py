#!/usr/bin/env python3
# Runner self-test (expect PASS): quit() delivers its Escape in a read of its own. Sent in one batch with `:q!` the
# terminal parser takes ESC `:` as Alt-: and, from a popup or a prompt, never quits. The reader stands in for tuicr: it
# exits 3 when an Escape shares a read with the bytes after it, 0 once it has read `:q!` and Enter.
from e2e import Scenario, repos, scenario

EXPECTED = "PASS"  # asserted by e2e/selftest/run.py

READER = """
import os, sys, tty
tty.setraw(0)
sys.stdout.write("ready\\r\\n")
sys.stdout.flush()
seen = b""
while b":q!\\r" not in seen:
    data = os.read(0, 1024)
    if b"\\x1b:" in data:
        sys.exit(3)
    seen += data
"""


@scenario
def main(s: Scenario) -> None:
    reader = repos.write(s.dir / "reader.py", READER)
    tui = s.start_cmd(["python3", str(reader)])
    tui.wait_for("ready", 5)
    tui.quit()
