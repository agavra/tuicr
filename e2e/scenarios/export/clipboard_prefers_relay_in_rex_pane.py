#!/usr/bin/env python3
# Covers #1045 follow-up: Rex sets REX_BLOCK in its panes but no longer REX_SESSION, and tmux inside a Rex pane
# replaces TERM_PROGRAM, so REX_BLOCK alone must route the copy to the terminal relay instead of a local tool.
# macOS keeps pbcopy first in Rex.
import sys

from e2e import Scenario, repos, scenario, wait_file


@scenario
def main(s: Scenario) -> None:
    repo = repos.git_repo(s.dir / "repo")
    clipboard = s.fake_clipboard()
    relay = s.dir / "relay.txt"
    repos.write(s.dir / "clipbin/tmux", f'#!/bin/sh\ncat > "{relay}"\n').chmod(0o755)
    tui = s.start("-r", "HEAD~2..HEAD", cwd=repo, keep=True, env={"REX_BLOCK": "block:e2e", "TMUX": "e2e"})
    tui.wait_for("Files · 0/8").keys("Escape")
    tui.cursor_on("4 ▌ second line").comment("copied in rex")
    tui.cmd("clip").wait_for("Review copied to clipboard")
    if sys.platform == "darwin":
        assert "`README.md:4` - copied in rex" in clipboard.text(), "pbcopy did not receive the export"
        tui.reject(r"\(via terminal\)")
        assert not relay.exists(), "relay ran before pbcopy on macOS"
    else:
        assert not clipboard.copied, "a local clipboard tool ran in a Rex pane"
        tui.check(r"Review copied to clipboard \(via terminal\)", "the relay copy is not reported as one")
        assert "`README.md:4` - copied in rex" in wait_file(relay).read_text(), "relay did not receive the export"
    tui.quit()
