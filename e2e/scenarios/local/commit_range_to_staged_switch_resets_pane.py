#!/usr/bin/env python3
# Covers #896: switching from a commit-range review to "Staged changes" through :commits
#  (a) clears the range's commit pane (baseline kept it), and
#  (b) saves the outgoing range session (a mark whose autosave failed) before replacing it; baseline lost it.
import json

from e2e import Scenario, flows, scenario


@scenario
def main(s: Scenario) -> None:
    tui = s.diff()
    with flows.read_only_store(s):  # the mark's autosave fails, so the switch has to write it
        tui.keys("r").wait_for("Reviewed mark not saved")
    tui.cmd("commits").wait_for("Staged changes")
    tui.keys("j").keys("Enter")
    tui.wait_for(r"staged\.txt").settle(0.4)
    tui.reject("┌ Commits")  # stale commit pane kept after switching to a local target
    tui.quit()
    saved = 0
    for f in s.session_files():
        o = json.loads(f.read_text())
        if o.get("diff_source") == "commit_range" and any(fr.get("reviewed") for fr in o["files"].values()):
            saved += 1
    print(f"range sessions with a reviewed file on disk: {saved}")
    assert saved >= 1, "outgoing range session (reviewed mark) was not saved on the target switch"
