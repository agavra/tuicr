#!/usr/bin/env python3
# Follow-up to #951: one Normal-mode undo restores the word deleted by Insert-mode Ctrl-W.
from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo = repos.git_repo(s.dir / "repo")
    repos.write(s.dir / "config" / "tuicr" / "config.toml", "comment_vim = true\n")
    tui = s.start("-r", "HEAD~2..HEAD", cwd=repo, keep=True)
    tui.wait_for("Files · 0/8").keys("Escape")
    tui.cursor_on("4 ▌ second line")
    tui.keys("c").wait_for("INSERT")  # vim editor active
    tui.keys("keepme dropme").wait_for("keepme dropme")
    tui.keys("C-w").wait_gone("dropme")
    tui.wait_for("keepme")
    tui.keys("Escape").keys("u")
    tui.keys("Enter").keys("Enter")  # Normal mode: Enter arms, a second Enter saves
    tui.keys("m").wait_for("keepme")  # jump to the saved comment
    tui.save()
    assert s.session_comments() == ["keepme dropme"], (
        f"one undo should restore `keepme dropme` after Ctrl-W: {s.session_comments()}"
    )
    tui.quit()
