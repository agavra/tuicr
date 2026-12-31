#!/usr/bin/env python3
# #521: GitHub refuses the diff of a PR above 300 files or 20,000 lines (HTTP 406). Without a checkout that
# holds the PR, `tuicr pr` must open it from the file list and say which files GitHub sent no patch for.
from e2e import Scenario, scenario


@scenario
def main(s: Scenario) -> None:
    tui = s.pr_open("diff_too_large", env={"E2E_DIFF_TOO_LARGE": "1"})
    # the PR did not open from the file list after GitHub refused the diff
    tui.wait_for("line from the file list")
    tui.forge_expect('"pr", "diff"')
    # a file without a patch is not shown as unavailable
    tui.wait_for(r"\(diff unavailable\)")
    tui.reject(r"\(no changes\)")
    # `e` handed the editor a text snapshot of a binary file
    tui.keys("G", "k").cursor_on(r"\(diff unavailable\)")
    tui.keys("e")
    tui.wait_for("Cannot open logo.png: binary file is not in the local checkout")
    tui.quit()
