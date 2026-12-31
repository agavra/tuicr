#!/usr/bin/env python3
# Covers #1066: with clipboard = ["osc52", "pbcopy"], a failing terminal relay (tmux
# load-buffer exits 1) aborted the copy with an error instead of trying pbcopy next.
from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    clipboard = s.fake_clipboard()
    d = s.path_of(s.name)
    repos.write(d / "clipbin/tmux", "#!/bin/sh\ncat >/dev/null\nexit 1\n").chmod(0o755)
    repos.write(d / "config/tuicr/config.toml", 'clipboard = ["osc52", "pbcopy"]\n')
    tui = s.diff(keep=True, env={"TMUX": "e2e"})
    tui.cursor_on("4 ▌ second line").comment("relay falls through")
    tui.cmd("clip").wait_for("Review copied to clipboard")
    tui.reject(r"\(via terminal\)")
    assert "`README.md:4` - relay falls through" in clipboard.text(), "pbcopy did not receive the export"
    tui.quit()
