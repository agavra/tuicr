#!/usr/bin/env python3
# :merge asks first, calls `gh pr merge --merge --match-head-commit <sha>` (`:merge force` adds --admin),
# and shows the PR as merged without a reload.
from e2e import Scenario, scenario

MERGE = r'"argv": \["pr", "merge", "1", "--repo", "octo/demo", "--merge", "--match-head-commit", "[0-9a-f]+"\]'


@scenario
def main(s: Scenario) -> None:
    tui = s.pr_open()
    tui.expect("Status: OPEN · REVIEW REQUIRED")

    # declining the prompt sends nothing
    mark = tui.forge_mark()
    tui.cmd("merge").wait_for(r"Merge this PR\?").keys("n").wait_gone(r"Merge this PR\?")
    tui.forge_reject(r'"pr", "merge"', since=mark)

    tui.cmd("merge").wait_for(r"Merge this PR\?").keys("y")
    tui.wait_for("PR #1 merged").wait_for("Status: Merged")
    tui.wait_forge_log(MERGE, since=mark)

    # merged PRs are read-only: no prompt, no second call
    mark = tui.forge_mark()
    tui.cmd("merge").wait_for("PR is merged")
    tui.forge_reject(r'"pr", "merge"', since=mark)
    tui.quit()
