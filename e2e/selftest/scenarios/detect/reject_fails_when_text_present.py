#!/usr/bin/env python3
# Runner self-test (expect PASS): reject fails when the text is on screen, and its default window scales with
# E2E_TIMEOUT (REJECT_EXPECT is the window the runner self-test expects for the E2E_TIMEOUT it sets).
import inspect
import os

from e2e.core import REJECT_WINDOW

from e2e import Scenario, Tui, must_fail, scenario

EXPECTED = "PASS"  # asserted by e2e/selftest/run.py


@scenario
def main(s: Scenario) -> None:
    window = inspect.signature(Tui.reject).parameters["window"].default
    assert window == REJECT_WINDOW, f"reject defaults to {window}, not the configured {REJECT_WINDOW}"
    if expect := os.environ.get("REJECT_EXPECT"):
        assert window == float(expect), f"reject window {window} did not scale with E2E_TIMEOUT"
    tui = s.start_cmd(["sh", "-c", "echo late-arrival; sleep 60"])
    tui.wait_for("late-arrival", 5)
    must_fail(lambda: tui.reject("late-arrival"), "reject passed with the text on screen")
    tui.reject("never-shown")
