#!/usr/bin/env python3
# Covers PR 4 (s06-036): an SSH remote for project a/tools retains the a namespace.
from e2e import Scenario, scenario


@scenario
def main(s: Scenario) -> None:
    tui = s.gerrit_open("root", project="a/tools")
    tui.wait_for(r"a\.txt").save()
    assert s.session()["pr_session_key"]["repository"]["owner"] == "a", "Gerrit SSH project lost its a/ namespace"
    tui.quit()
