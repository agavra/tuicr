#!/usr/bin/env python3
# Quitting right after an interactive copy must not drop it: tuicr waits for the background clipboard_command
# before it exits.
import json
import shlex

from e2e import Scenario, repos, scenario, wait_file


@scenario
def main(s: Scenario) -> None:
    started, copied = s.dir / "started", s.dir / "copied.md"
    command = f"echo 1 > {shlex.quote(str(started))}; sleep 2; cat > {shlex.quote(str(copied))}"
    repos.write(s.dir / "config/tuicr/config.toml", f"clipboard_command = {json.dumps(command)}\n")
    tui = s.diff(keep=True)
    tui.cursor_on("4 ▌ second line").comment("copy then quit")
    tui.cmd("clip")
    wait_file(started)
    tui.cmd("q!").wait_exit()
    assert copied.exists(), "tuicr exited before the pending clipboard write finished"
    assert "`README.md:4` - copy then quit" in copied.read_text()
