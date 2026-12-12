#!/usr/bin/env python3
# Covers audit tuicr-audit-v031 f085: with clipboard = ["osc52", "pbcopy"], a failing terminal relay (tmux
# load-buffer exits 1) aborted the copy with an error instead of trying pbcopy next.
from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo = repos.git_repo(s.dir / "repo")
    clipboard = s.fake_clipboard()
    d = s.path_of(s.name)
    repos.write(d / "clipbin/tmux", "#!/bin/sh\ncat >/dev/null\nexit 1\n").chmod(0o755)
    repos.write(d / "config/tuicr/config.toml", 'clipboard = ["osc52", "pbcopy"]\n')
    tui = s.start("-r", "HEAD~2..HEAD", cwd=repo, keep=True, env={"TMUX": "e2e"})
    tui.wait_for("Files · 0/8").keys("Escape")
    tui.cursor_on("4 ▌ second line").comment("relay falls through")
    tui.cmd("clip").wait_for("Review copied to clipboard")
    tui.reject(r"\(via terminal\)")
    assert "`README.md:4` - relay falls through" in clipboard.text(), "pbcopy did not receive the export"
    tui.quit()
