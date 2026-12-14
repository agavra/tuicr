#!/usr/bin/env python3
# Covers #1072.
# Emoji shortcode completion in the vim comment editor's Insert mode: Esc closes the popup and stays in Insert,
# Enter accepts the selected shortcode instead of inserting a newline.
from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo = repos.git_repo(s.dir / "repo")
    repos.write(s.dir / "config" / "tuicr" / "config.toml", "comment_vim = true\n")
    tui = s.start("-r", "HEAD~2..HEAD", cwd=repo, keep=True)
    tui.wait_for("Files · 0/8").keys("Escape")
    tui.cursor_on("4 ▌ second line")
    tui.keys("c").wait_for("INSERT")
    tui.type("nice :tad").wait_for("🎉 :tada:")
    tui.keys("Escape").wait_gone("🎉 :tada:")
    tui.wait_for(r"\[INSERT\]")  # Esc closed the popup, the editor stayed in Insert mode
    tui.type("a: :thumbsu").wait_for("👍 :thumbsup:")
    tui.keys("Enter").wait_gone("👍 :thumbsup:")
    tui.wait_for("nice :tada: :thumbsup:")
    tui.keys("Escape").keys("Enter").keys("Enter")  # Normal mode: Enter arms, a second Enter saves
    tui.keys("m").wait_for("nice 🎉 👍")
    tui.save()
    assert s.session_comments() == ["nice :tada: :thumbsup:"], (
        f"want the accepted shortcodes, no newline from Enter: {s.session_comments()}"
    )
    tui.quit()
