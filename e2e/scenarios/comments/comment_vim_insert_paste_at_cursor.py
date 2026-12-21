#!/usr/bin/env python3
# Covers audit finding T2-1: with `comment_vim = true`, Insert-mode bracketed paste in the comment box lands at the
# text cursor, not one character to its right (edtui's Paste uses Normal-mode append-after-cursor semantics).
from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo = repos.git_repo(s.dir / "repo")
    repos.write(s.dir / "config" / "tuicr" / "config.toml", "comment_vim = true\n")
    tui = s.start("-r", "HEAD~2..HEAD", cwd=repo, keep=True)
    tui.wait_for("Files · 0/8").keys("Escape")
    tui.cursor_on("4 ▌ second line")
    tui.keys("c").wait_for("INSERT")  # vim editor active
    tui.keys("ab").wait_for("ab")
    tui.keys("Left")
    tui.paste("XY")
    tui.keys("Escape").keys("Enter").keys("Enter")  # Normal mode: Enter arms, a second Enter saves
    tui.keys("m")
    tui.save()
    got = s.session_comments()
    assert got == ["aXYb"], f"Insert-mode paste at cursor should insert between a and b, got {got}"
    tui.quit()
