#!/usr/bin/env python3
# Covers #1095. Diff search matches a remote review thread by its forge badge plus path (`<badge> <path>`): on a
# GitLab MR `/gitlab src/greet\.rs` lands on the GitLab discussion, and `/github src/greet\.rs` finds nothing.
# Baseline: the searchable text hardcoded "github", so the GitLab thread matched `/github …` and not `/gitlab …`.
from e2e import Scenario, scenario

DISCUSSIONS = """\
[{"id":"badge","individual_note":false,"notes":[{"id":21,"body":"BADGE-THREAD-NOTE","author":{"username":"dave"},"resolved":false,"system":false,
   "position":{"position_type":"text","head_sha":"2222222222222222222222222222222222222222","new_path":"src/greet.rs","new_line":2}}]}]
"""


@scenario
def main(s: Scenario) -> None:
    s.dir.mkdir(parents=True, exist_ok=True)
    disc = s.dir / "disc.json"
    disc.write_text(DISCUSSIONS)
    tui = s.forge_open("https://gitlab.com/octo/demo.git", env={"E2E_GL_DISCUSSIONS": str(disc)})
    tui.keys("}")
    tui.wait_for("BADGE-THREAD-NOTE", 10)  # the GitLab thread is rendered and searchable

    tui.keys("/").type(r"gitlab src/greet\.rs").keys("Enter")
    tui.wait_for(r"\[1/[0-9]+\]|No matches for")
    tui.reject("No matches for")  # else: `/gitlab` does not find the GitLab remote thread
    tui.keys("Escape").wait_gone(r"\[[0-9]+/[0-9]+\]")

    tui.keys("/").type(r"github src/greet\.rs").keys("Enter")
    tui.wait_for(r"\[1/[0-9]+\]|No matches for")
    tui.check("No matches for", "`/github` matched the GitLab remote thread")
    tui.quit()
