#!/usr/bin/env python3
# Covers PR 4 (s04-030): an unfinished GitHub review-thread connection must report a fetch failure.
from e2e import Scenario, scenario


@scenario
def main(s: Scenario) -> None:
    tui = s.pr_open(env={"E2E_GH_UNFINISHED_THREADS": "1"})
    tui.wait_forge_log("after=next", count=99).wait_gone("loading remote comments")
    tui.check("Failed to load remote comments", "GitHub accepted an incomplete review-thread list")
    tui.quit()
