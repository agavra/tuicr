#!/usr/bin/env python3
# A failed :wq copy keeps tuicr open, but had already thrown away the copy queued before it.
import json
import shlex

from e2e import Scenario, because, repos, scenario, wait_file, wait_grep


@scenario
def main(s: Scenario) -> None:
    failbin = s.dir / "failbin"
    fake_tmux = repos.write(failbin / "tmux", "#!/bin/sh\ncat >/dev/null\nexit 1\n")
    fake_tmux.chmod(0o755)
    s.pre_path.insert(0, str(failbin))
    started, copied = s.dir / "started", s.dir / "copied"
    # The review export fails; a yanked line is slow to copy, then succeeds.
    command = (
        'text=$(cat); case "$text" in *"I reviewed"*) exit 1 ;; esac; '
        f"echo 1 > {shlex.quote(str(started))}; sleep 3; printf '%s\\n' \"$text\" >> {shlex.quote(str(copied))}"
    )
    repos.write(
        s.dir / "config/tuicr/config.toml",
        f'clipboard_command = {json.dumps(command)}\nclipboard = ["osc52"]\n',
    )
    tui = s.diff(keep=True, env={"TMUX": "e2e"})
    tui.cursor_on("4 ▌ second line").comment("quit copy fails")
    tui.cursor_on("4╭▌ second line").keys("v", "y")
    wait_file(started)
    tui.keys("k", "v", "y")
    tui.cmd("wq").wait_for(r"Copy review to clipboard\?").keys("y")

    with because("the copy queued before a failed :wq must still land"):
        wait_grep(copied, "^first line$")
    assert copied.read_text().splitlines() == ["second line", "first line"]
    assert tui.alive(), "a failed quit copy exited the TUI"
    tui.keys("ZQ").wait_exit()
