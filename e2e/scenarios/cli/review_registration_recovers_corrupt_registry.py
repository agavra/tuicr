#!/usr/bin/env python3
# Covers PR 2, s11-001: registering after corruption restores the active registry.
import json
from pathlib import Path

from e2e import Scenario, scenario


@scenario
def main(s: Scenario) -> None:
    tui = s.diff()
    path = s.session_files()[0]
    tui.quit()
    registry = path.parent.parent / "active_sessions.json"
    registry.write_bytes(b"")

    tui = s.diff(keep=True)
    data = registry.read_bytes()
    assert data != b"", "starting a review left the corrupt active registry empty"
    assert [Path(entry["path"]).resolve() for entry in json.loads(data)["sessions"]] == [path.resolve()], data
    assert registry.with_suffix(".json.corrupt").read_bytes() == b""
    result = s.cli_result("review", "clearc", "--session", str(path))
    assert result.rc != 0 and "recover" in result.out, f"cleanup ran during registry recovery: {result}"
    assert path.exists()
    assert json.loads(s.cli("review", "list", "--all"))[0]["active"]
    tui.quit()
