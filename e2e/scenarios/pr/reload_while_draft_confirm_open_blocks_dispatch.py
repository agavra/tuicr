#!/usr/bin/env python3
# #1105: a same-head `:e` reload that lands merged while a `:draft` / `:ready` confirmation is open
# must not let its `y` change the draft state; the prompt closes with the read-only warning.
from e2e import Scenario, scenario


@scenario
def main(s: Scenario) -> None:
    d = s.dir
    d.mkdir(parents=True, exist_ok=True)
    cases = [
        (
            "to-draft",
            "threads_and_commits",
            "Status: OPEN",
            "draft",
            r"Convert PR back to draft\?",
            "Cannot change draft state: PR is merged",
        ),
        (
            "to-ready",
            "draft_pr",
            "Status: OPEN · Draft",
            "ready",
            r"Mark PR ready for review\?",
            "Cannot change draft state: PR is merged",
        ),
    ]
    for name, initial, status, command, prompt, warning in cases:
        variant, hold = d / f"{name}.variant", d / f"{name}.hold"
        variant.write_text(f"{initial}\n")
        hold.mkdir(exist_ok=True)
        tui = s.pr_open(env={"E2E_VARIANT_FILE": str(variant), "E2E_HOLD_DIR": str(hold)}, name=name)
        tui.wait_for(status)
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
        # The confirmation outlived the reload: y must refuse instead of calling `gh pr ready`.
        tui.keys("y").wait_for(warning).wait_gone(prompt)
        tui.forge_reject(r'"pr", "ready"', since=mark)
        tui.quit()
