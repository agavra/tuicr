#!/usr/bin/env python3
# A same-head `:e` reload that finds other commits resets a narrowed PR to the whole diff. A `:submit` confirmation
# left open across it holds anchors from the narrowed diff, so its `y` must not post them.
from e2e import Scenario, scenario


@scenario
def main(s: Scenario) -> None:
    d = s.dir
    d.mkdir(parents=True, exist_ok=True)
    variant, hold = d / "variant", d / "hold"
    variant.write_text("threads_and_commits\n")
    hold.mkdir()
    tui = s.pr_open(env={"E2E_VARIANT_FILE": str(variant), "E2E_HOLD_DIR": str(hold)})
    tui.keys(";k").keys("j", "Enter").wait_for(r"Commit Message \(bbbbbbb\)")  # narrow to the second commit
    tui.keys(";l").cursor_on("line from commit B").comment("anchored in commit B")
    # Park a reload that will report another commit list, and open the confirmation meanwhile.
    variant.write_text("draft_pr\n")
    (hold / "gate").touch()
    tui.cmd("e").wait_forge_log('"note": "HELD', count=3, notes=True)
    tui.cmd("submit comment").wait_for(r"Submit review to GitHub\?")
    (hold / "release").touch()
    tui.wait_for(r"Reloaded PR \(no new commits\)").wait_for("pub fn greet")
    tui.keys("y").wait_gone(r"Submit review to GitHub\?").settle()
    assert not tui.posts(), f"anchors of the replaced diff were posted: {tui.posts()}"
    tui.check("diff changed", "nothing says why the review was not submitted")
    tui.quit()
