#!/usr/bin/env python3
# Follow-up to #820: the whole branch name is visible in a narrow side-by-side diff with code wrapping disabled.
import re

from e2e import Scenario, scenario

BRANCH = "feature/abcdefghijklmnopqrstuvwxyz-abcdefghijklmnopqrstuvwxyz-end"


@scenario
def main(s: Scenario) -> None:
    tui = s.pr_open(variant="long_branch")
    tui.resize(70, 45).settle()
    tui.cmd("set nowrap").cmd("diff").wait_for("feature/")
    screen = tui.settle().screen()
    # Reassemble the branch across rows, ignoring pane borders and padding.
    visible = re.sub(r"[\s│]", "", screen)
    assert BRANCH in visible, f"long PR branch was cut off:\n{screen}"
    tui.quit()
