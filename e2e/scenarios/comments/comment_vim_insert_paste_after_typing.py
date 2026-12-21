#!/usr/bin/env python3
# Covers audit finding T2-1: with `comment_vim = true`, Insert-mode paste after typing at end of line appends after
# the typed text without moving the last character.
from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo = repos.git_repo(s.dir / "repo")
    repos.write(s.dir / "config" / "tuicr" / "config.toml", "comment_vim = true\n")
    tui = s.start("-r", "HEAD~2..HEAD", cwd=repo, keep=True)
    tui.wait_for("Files · 0/8").keys("Escape")
    tui.cursor_on("4 ▌ second line")
    tui.keys("c").wait_for("INSERT")
    tui.keys("typed ").wait_for("typed")
    tui.paste("PASTED")
    tui.keys("Escape").keys("Enter").keys("Enter")
    tui.keys("m")
    tui.save()
    got = s.session_comments()
    assert got == ["typed PASTED"], f"paste at end of typed line should append after it, got {got}"
    tui.quit()
