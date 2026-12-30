#!/usr/bin/env python3
# A stalled clipboard_command froze input for its whole 5 s timeout. The copy now runs off the UI thread: keys are
# handled while the command hangs, and the timeout warning and OSC 52 fallback still land.
import base64
import json
import os
import re
import shlex

from e2e import Scenario, because, repos, scenario, tmux, wait_file


@scenario
def main(s: Scenario) -> None:
    repo = repos.git_repo(s.dir / "repo")
    pid_file = s.dir / "command.pid"
    command = f"echo $$ > {shlex.quote(str(pid_file))}; exec sleep 60"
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
    pid = int(wait_file(pid_file).read_text().strip())
    with because("input must be handled while clipboard_command is still running"):
        tui.keys("k").wait_for("▶ +3 +first line", timeout=2)
        os.kill(pid, 0)
    assert "timed out" not in tui.screen(), "the command timed out before the key was handled"

    tui.wait_for("clipboard_command timed out after 5s; copied via OSC 52", timeout=20)
    copies = re.findall(rb"\x1b\]52;c;([A-Za-z0-9+/=]*)\x07", output.read_bytes())
    assert [base64.b64decode(c) for c in copies] == [b"second line"], f"OSC 52 fallback: {copies}"
    tui.quit()
