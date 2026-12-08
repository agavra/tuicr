#!/usr/bin/env python3
# With `comment_vim = true`, Normal-mode `$` moves to the end of the line, also when the terminal reports it with
# Shift (kitty keyboard protocol: `CSI 36;2u`), as Ghostty, kitty or WezTerm do.
from e2e import Scenario, repos, scenario

SHIFT_DOLLAR = "\x1b[36;2u"  # kitty keyboard protocol: `$` (codepoint 36) with the Shift modifier


@scenario
def main(s: Scenario) -> None:
    repo = repos.git_repo(s.dir / "repo")
    repos.write(s.dir / "config" / "tuicr" / "config.toml", "comment_vim = true\n")
    tui = s.start("-r", "HEAD~2..HEAD", cwd=repo, keep=True)
    tui.wait_for("Files · 0/8").keys("Escape")
    tui.cursor_on("4 ▌ second line")
    tui.keys("c").wait_for("INSERT")  # vim editor active
    tui.keys("abc def").wait_for("abc def")
    tui.keys("Escape").wait_for("NORMAL")
    tui.keys("0").type(SHIFT_DOLLAR)  # to the line start, then back to its end
    tui.keys("a").wait_for("INSERT")
    tui.keys("!").wait_for("!")
    tui.keys("Escape").keys("Enter").keys("Enter")  # Normal mode: Enter arms, a second Enter saves
    tui.keys("m").wait_for("bc def")  # jump to the saved comment
    tui.save()
    assert s.session_comments() == ["abc def!"], (
        f"`$` (sent with Shift) should reach the line end before `a!`: {s.session_comments()}"
    )
    tui.quit()
