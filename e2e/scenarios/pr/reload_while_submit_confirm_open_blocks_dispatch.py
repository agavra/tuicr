#!/usr/bin/env python3
# #1105: a same-head `:e` reload that lands merged while a `:submit approve` / request-changes / draft
# confirmation is open must not let its `y` dispatch the stale review; the modal closes with the warning.
from e2e import Scenario, pr_comment, scenario


@scenario
def main(s: Scenario) -> None:
    d = s.dir
    d.mkdir(parents=True, exist_ok=True)
    for name, command, prompt, warning in [
        ("approve", "submit approve", r"Submit review to GitHub\?", "Cannot submit Approve: PR is merged"),
        (
            "request-changes",
            "submit request-changes",
            r"Submit review to GitHub\?",
            "Cannot submit Request changes: PR is merged",
        ),
        (
            "draft",
            "submit draft",
            r"Push pending GitHub review\?",
            r"Cannot submit Draft \(pending review\): PR is merged",
        ),
    ]:
        variant, hold = d / f"{name}.variant", d / f"{name}.hold"
        variant.write_text("threads_and_commits\n")
        hold.mkdir(exist_ok=True)
        tui = s.pr_open(env={"E2E_VARIANT_FILE": str(variant), "E2E_HOLD_DIR": str(hold)}, name=name)
        tui.wait_for("Status: OPEN")
        pr_comment(tui, f"{name} race note")
        mark = tui.forge_mark()
        # Fetch merged metadata, park the reload's data calls, open the confirmation, then let it land.
        variant.write_text("merged_on_reload\n")
        (hold / "gate").touch()
        hold_mark = tui.forge_mark()
        tui.cmd("e")
        tui.wait_forge_log('"note": "HELD', 10, count=3, since=hold_mark, notes=True)
        tui.cmd(command).wait_for(prompt)
        (hold / "release").touch()
        tui.wait_for(r"Reloaded PR \(no new commits\)")
        # The confirmation outlived the reload: y must refuse instead of dispatching.
        tui.keys("y").wait_for(warning).wait_gone(prompt)
        assert tui.posts(since=mark) == [], f"{command} on a merged PR posted: {tui.posts(since=mark)}"
        tui.quit()
