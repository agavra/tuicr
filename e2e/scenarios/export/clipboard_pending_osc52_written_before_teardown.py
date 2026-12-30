#!/usr/bin/env python3
# A copy still pending at quit wrote its OSC 52 fallback after tuicr had left the alternate screen, into the user's
# shell. Pending copies are now drained while the TUI still owns the terminal.
import json
import shlex

from e2e import Scenario, because, repos, scenario, tmux, wait_file


@scenario
def main(s: Scenario) -> None:
    repo = repos.git_repo(s.dir / "repo")
    started = s.dir / "started"
    command = f"echo 1 > {shlex.quote(str(started))}; sleep 2; exit 1"
    repos.write(
        s.dir / "config/tuicr/config.toml",
        f'clipboard_command = {json.dumps(command)}\nclipboard = ["osc52"]\n',
    )
    tui = s.start("-r", "HEAD~2..HEAD", cwd=repo, keep=True)
    tui.wait_for("Files · 0/8").keys("Escape")
    tui.cursor_on("4 ▌ second line")
    output = s.dir / "pane.raw"
    tmux("pipe-pane", "-t", tui.session, f"cat > {shlex.quote(str(output))}")
    tui.keys("v", "y")
    wait_file(started)
    tui.cmd("q!").wait_exit()

    raw = wait_file(output).read_bytes()
    osc52, leave = raw.find(b"\x1b]52;"), raw.find(b"\x1b[?1049l")
    assert osc52 >= 0 and leave >= 0, f"missing OSC 52 or alternate screen exit: {raw[-300:]!r}"
    with because("OSC 52 must be written before leaving the alternate screen"):
        assert osc52 < leave, f"OSC 52 followed the alternate screen exit: {raw[-300:]!r}"
