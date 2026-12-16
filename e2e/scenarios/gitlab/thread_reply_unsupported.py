#!/usr/bin/env python3
# Covers #410: replies are GitHub-only for now, so `c` on a GitLab discussion says replies are not supported there
# instead of asking for a diff line, and opens no editor.
# Baseline: "Move cursor to a diff line to add a line comment".
from e2e import Scenario, because, scenario

DISCUSSIONS = """\
[{"id":"fresh","individual_note":false,"notes":[{"id":12,"body":"FRESH-INLINE-NOTE","author":{"username":"dave"},"resolved":false,"system":false,
   "position":{"position_type":"text","head_sha":"2222222222222222222222222222222222222222","new_path":"src/greet.rs","new_line":2}}]}]
"""


@scenario
def main(s: Scenario) -> None:
    s.dir.mkdir(parents=True, exist_ok=True)
    disc = s.dir / "disc.json"
    disc.write_text(DISCUSSIONS)
    tui = s.forge_open("https://gitlab.com/octo/demo.git", env={"E2E_GL_DISCUSSIONS": str(disc)})
    tui.keys("}").wait_for("FRESH-INLINE-NOTE", 10)
    tui.cursor_on("FRESH-INLINE-NOTE").keys("c")
    with because("c on a GitLab thread says replies are not supported there"):
        tui.wait_for("Replies are not supported for GitLab")
    tui.reject("^ COMMENT ")
    tui.quit()
