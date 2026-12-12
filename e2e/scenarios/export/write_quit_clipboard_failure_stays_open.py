#!/usr/bin/env python3
# Covers audit f021: confirming the :wq clipboard copy must keep the TUI open
# and show the failure when every copy method fails.
from e2e import Scenario, because, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo = repos.git_repo(s.dir / "repo")
    failbin = s.dir / "failbin"
    fake_tmux = repos.write(failbin / "tmux", "#!/bin/sh\ncat >/dev/null\nexit 1\n")
    fake_tmux.chmod(0o755)
    s.pre_path.insert(0, str(failbin))
    repos.write(s.dir / "config/tuicr/config.toml", 'clipboard = ["osc52"]\n')

    tui = s.start("-r", "HEAD~2..HEAD", cwd=repo, keep=True, env={"TMUX": "e2e"})
    tui.wait_for("Files · 0/8").keys("Escape")
    tui.cursor_on("4 ▌ second line").comment("clipboard failure remains visible")
    tui.cmd("wq").wait_for(r"Copy review to clipboard\?").keys("y")

    with because("clipboard export failure must keep :wq open with a warning"):
        tui.wait_for("tmux load-buffer exited with error")
    assert tui.alive(), "clipboard export failure exited the TUI"
    tui.keys("ZQ").wait_exit()
