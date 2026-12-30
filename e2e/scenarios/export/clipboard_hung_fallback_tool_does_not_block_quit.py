#!/usr/bin/env python3
# A hung built-in clipboard tool (tmux load-buffer, pbcopy, xclip, wl-copy) had no timeout, so quitting with that
# copy pending waited forever. It now gets the same 5 s limit as clipboard_command.
from e2e import Scenario, because, repos, scenario, wait_file


@scenario
def main(s: Scenario) -> None:
    repo = repos.git_repo(s.dir / "repo")
    hungbin = s.dir / "hungbin"
    started = s.dir / "started"
    fake_tmux = repos.write(hungbin / "tmux", f"#!/bin/sh\necho 1 > '{started}'\nexec sleep 60\n")
    fake_tmux.chmod(0o755)
    s.pre_path.insert(0, str(hungbin))
    repos.write(s.dir / "config/tuicr/config.toml", 'clipboard = ["osc52"]\n')
    tui = s.start("-r", "HEAD~2..HEAD", cwd=repo, keep=True, env={"TMUX": "e2e"})
    tui.wait_for("Files · 0/8").keys("Escape")
    tui.cursor_on("4 ▌ second line").keys("v", "y")
    wait_file(started)
    with because("quitting must not wait forever for a hung clipboard tool"):
        tui.cmd("q!").wait_exit()
