#!/usr/bin/env python3
# Issue #822: with `comment_vim = true`, Ctrl-W in the Insert-mode comment editor deletes the word before the cursor.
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
    tui.keys("Escape").keys("Enter").keys("Enter")  # Normal mode: Enter arms, a second Enter saves
    tui.wait_saved_comment("keepme")
    tui.save()
    assert s.session_comments() == ["keepme"], (
        f"want the comment `keepme` (Ctrl-W drops `dropme`): {s.session_comments()}"
    )
    tui.quit()
