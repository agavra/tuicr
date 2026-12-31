#!/usr/bin/env python3
# Follow-up to #951: one Normal-mode undo restores the word deleted by Insert-mode Ctrl-W.
from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repos.write(s.dir / "config" / "tuicr" / "config.toml", "comment_vim = true\n")
    tui = s.diff(keep=True)
    tui.cursor_on("4 ▌ second line")
    tui.keys("c").wait_for("INSERT")  # vim editor active
    tui.keys("keepme dropme").wait_for("keepme dropme")
    tui.keys("C-w").wait_gone("dropme")
    tui.wait_for("keepme")
    tui.keys("Escape").keys("u")
    tui.keys("Enter").keys("Enter")  # Normal mode: Enter arms, a second Enter saves
    tui.wait_saved_comment("keepme dropme")
    tui.save()
    assert s.session_comments() == ["keepme dropme"], (
        f"one undo should restore `keepme dropme` after Ctrl-W: {s.session_comments()}"
    )
    tui.quit()
