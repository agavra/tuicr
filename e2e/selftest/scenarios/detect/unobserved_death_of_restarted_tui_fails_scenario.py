#!/usr/bin/env python3
# Runner self-test (expect FAIL): a TUI restarted under the same name that dies unobserved fails the scenario. The
# retired handle of the first process shares the tmux session, so its teardown must not kill that session before the
# current handle has looked at it.
from e2e import Scenario, scenario, wait_cmd

EXPECTED = "FAIL"  # asserted by e2e/selftest/run.py


@scenario
def main(s: Scenario) -> None:
    first = s.start_cmd(["sh", "-c", "echo first; sleep 60"])
    first.wait_for("first", 5)
    second = s.start_cmd(["sh", "-c", "echo second; sleep 0.3; exit 5"], keep=True)
    second.wait_for("second", 5, allow_dead=True)
    wait_cmd(10, lambda: not second.alive())  # dead, but no wait_exit looked at its status
