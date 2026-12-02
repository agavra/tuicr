#!/usr/bin/env python3
# Covers #689: CLI cleanup validates saved sessions like Sessions-tab deletion.
import json
from pathlib import Path

from e2e import Scenario, scenario


@scenario
def main(s: Scenario) -> None:
    tui = s.diff()
    repo = s.dir / "repo"
    tui.cursor_on(r"second line").comment("older review")
    tui.quit()
    saved = json.loads(s.cli("review", "list", cwd=repo))
    assert len(saved) == 1 and not saved[0]["active"], saved
    corrupt_path = Path(saved[0]["path"])
    valid_bytes = corrupt_path.read_bytes()

    tui = s.start("-w", cwd=repo, keep=True).wait_for("unstaged line")
    tui.cursor_on(r"unstaged line").comment("healthy review")
    tui.quit()
    saved = json.loads(s.cli("review", "list", cwd=repo))
    assert len(saved) == 2 and all(not row["active"] for row in saved), saved
    assert saved[0]["path"] != str(corrupt_path), "healthy candidate must precede the corrupt candidate"
    assert saved[0]["updated_at"] > saved[1]["updated_at"], saved
    healthy_path = Path(saved[0]["path"])

    corrupt_path.write_bytes(b"{ invalid JSON")
    assert corrupt_path.parent.name == "sessions", corrupt_path
    index = corrupt_path.parent.parent / "index.json"
    index_before = index.read_bytes()
    files_before = {path: path.read_bytes() for path in (corrupt_path, healthy_path)}
    for args in [
        ("rm", "--session", str(corrupt_path)),
        ("rm", "--session", str(corrupt_path), "--empty"),
        ("prune", "--older-than", "0s", "--all", "--dry-run"),
        ("prune", "--older-than", "0s", "--all"),
        ("prune", "--empty", "--all", "--dry-run"),
        ("prune", "--empty", "--all"),
    ]:
        result = s.cli_result("review", *args, cwd=repo)
        assert result.rc != 0 and "corrupt" in result.out.lower(), (
            f"cleanup must refuse corrupt session JSON: {args}: {result}"
        )
        assert {path: path.read_bytes() for path in files_before} == files_before, args
        assert index.read_bytes() == index_before, f"failed cleanup changed the index: {args}"

    # Repairing the file must restore ordinary deletion, not leave cleanup disabled.
    corrupt_path.write_bytes(valid_bytes)
    removed = json.loads(s.cli("review", "rm", "--session", str(corrupt_path), cwd=repo))
    assert [row["path"] for row in removed] == [str(corrupt_path)], removed
    assert not corrupt_path.exists() and healthy_path.exists()
    removed = json.loads(s.cli("review", "prune", "--older-than", "0s", "--all", cwd=repo))
    assert [row["path"] for row in removed] == [str(healthy_path)], removed
    assert not healthy_path.exists()
    assert json.loads(s.cli("review", "list", "--all", cwd=repo)) == []
