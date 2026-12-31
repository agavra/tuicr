#!/usr/bin/env python3
# Covers PR 2, s11-001: empty cleanup needs a readable active-session registry.
import json
from pathlib import Path

from e2e import Scenario, scenario


@scenario
def main(s: Scenario) -> None:
    tui = s.diff()
    rows = json.loads(s.cli("review", "list", "--all"))
    assert len(rows) == 1 and rows[0]["active"], rows
    path = Path(rows[0]["path"])
    registry = path.parent.parent / "active_sessions.json"
    valid = registry.read_bytes()
    registry.write_bytes(b"{ truncated")
    result = s.cli_result("review", "clearc", "--session", str(path))
    assert path.exists(), "review clearc deleted a live TUI's session with an unreadable active registry"
    assert result.rc != 0, f"review clearc hid the registry read failure: {result}"
    assert str(registry) in result.out, f"review clearc did not name the corrupt registry: {result}"
    result = s.cli_result("review", "list", "--all")
    assert result.rc != 0, f"review list reported activity without a readable registry: {result}"
    assert str(registry) in result.out, result
    registry.write_bytes(valid)

    s.cli("review", "clearc", "--session", str(path))
    assert path.exists(), "review clearc deleted a session known to be active"
    tui.quit()
    assert not path.exists(), "the owning TUI could not clean up its empty session on exit"
