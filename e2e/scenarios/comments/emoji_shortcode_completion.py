#!/usr/bin/env python3
# Covers #1072.
# Emoji shortcode completion: `:` plus two shortcode characters in the comment box opens a popup of GitHub emoji
# with their glyphs; Down moves, Tab accepts `:shortcode:`, Esc closes only the popup. The session keeps the
# shortcodes and the saved comment shows the emoji, except inside inline code.
from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo = repos.git_repo(s.dir / "repo")
    tui = s.start("-r", "HEAD~2..HEAD", cwd=repo, keep=True)
    tui.wait_for("Files · 0/8").keys("Escape")
    tui.cursor_on("4 ▌ second line")
    tui.keys("c").type("ship :thumbs")
    tui.wait_for("👍 :thumbsup:").wait_for("👎 :thumbsdown:")  # the popup lists matches with their glyphs
    tui.keys("Down", "Tab").wait_gone("👍 :thumbsup:")  # the second match, `:thumbsdown:`
    tui.wait_for("ship :thumbsdown:")  # the editor holds the shortcode, not the glyph
    tui.type(" :tad").wait_for("🎉 :tada:")
    tui.keys("Escape").wait_gone("🎉 :tada:")
    tui.wait_for("Enter:save")  # Esc closed the popup, not the comment box
    tui.type("a: `:tada:`").keys("Enter")
    tui.keys("m").wait_for(r"ship 👎 🎉 `?:tada:")  # rendered: emoji outside code, shortcode inside it
    tui.save()
    assert s.session_comments() == ["ship :thumbsdown: :tada: `:tada:`"], (
        f"want the shortcodes stored as typed: {s.session_comments()}"
    )
    tui.quit()
