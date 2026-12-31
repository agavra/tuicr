#!/usr/bin/env python3
# Covers PR 2, s11-002: CLI writes wait for a lock held by a pre-update process.
import os

from e2e import Scenario, scenario


@scenario
def main(s: Scenario) -> None:
    tui = s.diff()
    path = s.session_files()[0]
    lock = path.parent.parent / ".tuicr.lock"
    # Previous releases publish the owning PID and a timestamp.
    lock.write_text(f"{os.getpid()} 2026-01-01 00:00:00 UTC\n")
    add = ("review", "add", "--session", str(path), "legacy lock test")

    try:
        result = s.cli_result(*add)
        assert result.rc != 0, f"review add wrote through a live legacy lock: {result}"
        assert str(lock) in result.out and "timed out" in result.out, result
        assert s.session_comments() == []
    finally:
        lock.unlink(missing_ok=True)

    s.cli(*add)
    assert len(s.session_comments()) == 1
    tui.quit()
