#!/usr/bin/env python3
# Covers PR #689: quitting an empty review must not remove a second TUI's open session.
import json
from pathlib import Path

from e2e import Scenario, scenario


@scenario
def main(s: Scenario) -> None:
    first = s.diff()
    repo = s.dir / "repo"
    listed = json.loads(s.cli("review", "list", cwd=repo))
    assert len(listed) == 1 and listed[0]["active"], listed
    path = Path(listed[0]["path"])
    second = s.start(
        "-r",
        "HEAD~2..HEAD",
        cwd=repo,
        name="other-owner",
        env={
            "XDG_DATA_HOME": str(s.dir / "data"),
            "XDG_CONFIG_HOME": str(s.dir / "config"),
            "HOME": str(s.dir / "home"),
        },
    ).wait_for("Files · 0/8")
    registry = path.parent.parent / "active_sessions.json"
    owners = json.loads(registry.read_text())["sessions"]
    assert len(owners) == 2 and all(Path(owner["path"]).resolve() == path.resolve() for owner in owners), (
        "both TUIs must own the same review"
    )
    first.keys("r").wait_for("Files · 1/8")
    first.cmd("q").settle(allow_dead=True)
    assert first.alive(), "discard-on-quit deleted a review still open in another TUI"
    first.wait_for("another tuicr")
    first.quit()
    assert path.exists(), "quitting one TUI deleted the review still open in another TUI"
    result = s.cli_result("review", "rm", "--session", path, cwd=repo)
    assert result.rc != 0 and path.exists(), "the remaining live owner lost cleanup protection"
    second.quit()
