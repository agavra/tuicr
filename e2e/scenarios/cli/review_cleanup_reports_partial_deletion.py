#!/usr/bin/env python3
# Covers #1042: a failed `review rm` / `review prune` names the sessions it had already deleted.
import json
import os
from pathlib import Path

from e2e import Scenario, scenario


@scenario
def main(s: Scenario) -> None:
    tui = s.diff()
    repo = s.dir / "repo"
    tui.cursor_on(r"second line").comment("older review")
    tui.quit()
    tui = s.start("-w", cwd=repo, keep=True).wait_for("unstaged line")
    tui.cursor_on(r"unstaged line").comment("newer review")
    tui.quit()
    saved = json.loads(s.cli("review", "list", cwd=repo))
    assert len(saved) == 2, saved
    newer, older = Path(saved[0]["path"]), Path(saved[1]["path"])

    # A later unlink fails: the older review's backing file sits in a read-only directory.
    locked = s.dir / "locked"
    locked.mkdir()
    backing = locked / older.name
    older.rename(backing)
    older.symlink_to(backing)
    os.chmod(locked, 0o500)
    try:
        result = s.cli_result("review", "prune", "--older-than", "0s", "--all", cwd=repo)
    finally:
        os.chmod(locked, 0o700)
    assert result.rc != 0 and backing.exists() and not newer.exists(), result
    assert str(newer) in result.out, f"failed prune must name the deleted session: {result}"
    assert str(older) not in result.out, f"a kept session was reported as deleted: {result}"

    # The index write fails after the unlink: a directory occupies its temporary file.
    (older.parent.parent / "index.json.tmp").mkdir()
    result = s.cli_result("review", "rm", "--session", str(older), cwd=repo)
    assert result.rc != 0 and not backing.exists(), result
    assert "Already deleted" in result.out and str(older) in result.out, (
        f"failed rm must name the deleted session: {result}"
    )
