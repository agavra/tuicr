#!/usr/bin/env python3
# Covers PR 4 (s06-019): rejected bare votes do not claim comments were posted.
from e2e import Scenario, scenario


@scenario
def main(s: Scenario) -> None:
    tui = s.forge_open("https://bitbucket.org/octo/demo.git", env={"E2E_BKT_FORBIDDEN_VOTE": "1"})
    for event, vote in (("approve", "approval"), ("request-changes", "change request")):
        tui.cmd(f"submit {event}").wait_for("Submit review to Bitbucket").keys("y")
        tui.wait_for(f"Bitbucket rejected the {vote}")
        tui.reject("Comments were posted")
    tui.quit()
