#!/usr/bin/env python3
# Covers PR 4 (s06-051): PR open retries when the base branch changes during the diff fetch at the same head.
from e2e import Scenario, scenario


@scenario
def main(s: Scenario) -> None:
    tui = s.pr_open(env={"E2E_GH_RETARGET": "1"})
    tui.wait_for("PR Description").settle()
    tui.check("release", "PR open should retry with the retargeted base branch")
    tui.quit()
