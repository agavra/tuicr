#!/usr/bin/env python3
# :draft / :ready ask first, call `gh pr ready [--undo]`, and update the PR status without a reload (#655).
from e2e import Scenario, scenario

READY = r'"argv": \["pr", "ready", "1", "--repo", "octo/demo"\]'
UNDO = r'"argv": \["pr", "ready", "1", "--repo", "octo/demo", "--undo"\]'


@scenario
def main(s: Scenario) -> None:
    tui = s.pr_open()
    tui.expect("Status: OPEN · REVIEW REQUIRED")

    # declining the prompt sends nothing
    mark = tui.forge_mark()
    tui.cmd("draft").wait_for(r"Convert PR back to draft\?").keys("n").wait_gone(r"Convert PR back to draft\?")
    tui.forge_reject(r'"pr", "ready"', since=mark)

    tui.cmd("draft").wait_for(r"Convert PR back to draft\?").keys("y")
    tui.wait_for("PR #1 converted to draft").wait_for("Status: OPEN · Draft")
    tui.wait_forge_log(UNDO, since=mark)

    mark = tui.forge_mark()
    tui.cmd("ready").wait_for(r"Mark PR ready for review\?").keys("y")
    tui.wait_for("PR #1 marked ready for review").wait_gone("Status: OPEN · Draft")
    tui.wait_forge_log(READY, since=mark)

    # already ready: no prompt, no call
    mark = tui.forge_mark()
    tui.cmd("ready").wait_for("PR is already ready for review")
    tui.forge_reject(r'"pr", "ready"', since=mark)
    tui.quit()
