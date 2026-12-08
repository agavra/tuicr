#!/usr/bin/env python3
# Covers #1041: an idle TUI refreshes its marker, so a review open past the 12h expiry stays active.
import json
from datetime import UTC, datetime, timedelta
from pathlib import Path
from typing import Any

from e2e import Scenario, scenario, wait_cmd


@scenario
def main(s: Scenario) -> None:
    s.diff()
    repo = s.dir / "repo"

    def sessions() -> list[dict[str, Any]]:
        return json.loads(s.cli("review", "list", cwd=repo))

    rows = sessions()
    assert len(rows) == 1 and rows[0]["active"], rows

    # Age the marker as if the TUI had been left open for 13 hours.
    registry = next(Path(rows[0]["path"]).parents[1].glob("active_sessions.json"))
    active = json.loads(registry.read_text())
    old = (datetime.now(UTC) - timedelta(hours=13)).isoformat()
    for entry in active["sessions"]:
        entry["last_seen_at"] = old
    registry.write_text(json.dumps(active))
    assert not sessions()[0]["active"], "aged marker should read as stale until the TUI refreshes it"

    wait_cmd(45, lambda: sessions()[0]["active"])
