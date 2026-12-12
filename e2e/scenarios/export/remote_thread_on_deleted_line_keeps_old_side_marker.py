#!/usr/bin/env python3
# Covers audit tuicr-audit-v031 f087: an unresolved remote thread on a deleted (LEFT) line exported as `README.md:2`,
# indistinguishable from new-side line 2. Like a local old-side comment it must export as `README.md:~2`.
from e2e import TUICR_BIN, Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo = repos.pr_repo(s.dir / "repo")
    out = s.dir / "stdout.txt"
    out.unlink(missing_ok=True)
    tui = s.start_cmd(
        ["sh", "-c", f"exec '{TUICR_BIN}' --no-update-check --stdout pr 1 >'{out}'"],
        cwd=repo,
        env={"E2E_VARIANT": "left_side_thread"},
    )
    tui.wait_for("PR Description", 20)
    tui.wait_for("why drop the old line")
    tui.cmd("clip")
    tui.wait_exit()  # with --stdout, :clip prints the export and ends the session
    text = out.read_text()
    assert "`README.md:~2` @bob - why drop the old line?" in text, "LEFT thread lost its old-side marker:\n" + text
    assert "`README.md:3` @carol - new side thread" in text, "RIGHT thread export changed:\n" + text
