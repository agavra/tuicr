#!/usr/bin/env python3
# Covers #1066: an unresolved remote thread on a deleted (LEFT) line exported as `README.md:2`,
# indistinguishable from new-side line 2. Like a local old-side comment it must export as `README.md:~2`.
from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo = repos.pr_repo(s.dir / "repo")
    out = s.dir / "stdout.txt"
    tui = s.start_redirected("--stdout", "pr", "1", stdout=out, cwd=repo, env={"E2E_VARIANT": "left_side_thread"})
    tui.wait_for("PR Description", 20)
    tui.wait_for("why drop the old line")
    tui.cmd("clip")
    tui.wait_exit()  # with --stdout, :clip prints the export and ends the session
    text = out.read_text()
    assert "`README.md:~2` @bob - why drop the old line?" in text, "LEFT thread lost its old-side marker:\n" + text
    assert "`README.md:3` @carol - new side thread" in text, "RIGHT thread export changed:\n" + text
