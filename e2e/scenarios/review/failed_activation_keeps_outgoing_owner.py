#!/usr/bin/env python3
# Covers PR #689: a registry failure aborts a target switch without releasing the outgoing review.
import json
from pathlib import Path

from e2e import Scenario, scenario


@scenario
def main(s: Scenario) -> None:
    tui = s.diff()
    repo = s.dir / "repo"
    listed = json.loads(s.cli("review", "list", cwd=repo))
    outgoing = next(row for row in listed if row["active"])
    registry = Path(outgoing["path"]).parent.parent / "active_sessions.json"
    before = registry.read_bytes()
    tui.cmd("commits").wait_for("Staged changes")
    registry.write_text("{ corrupt registry")
    tui.keys("g", "g", "Enter").settle()
    try:
        assert "active sessions parse error" in tui.screen(), (
            "target switch silently adopted a review without ownership"
        )
        assert registry.read_text() == "{ corrupt registry", "failed activation erased the ownership registry"
    finally:
        registry.write_bytes(before)
    tui.keys("Escape").wait_for("Files")
    assert (
        next(row for row in json.loads(s.cli("review", "list", cwd=repo)) if row["active"])["path"] == outgoing["path"]
    )
    tui.quit()
