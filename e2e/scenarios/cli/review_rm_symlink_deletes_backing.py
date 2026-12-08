#!/usr/bin/env python3
# Covers #689: a session symlink identifies the backing review to delete.
import json
from pathlib import Path

from e2e import Scenario, scenario


@scenario
def main(s: Scenario) -> None:
    tui = s.diff()
    repo = s.dir / "repo"
    tui.cursor_on(r"second line").comment("saved review")
    saved = json.loads(s.cli("review", "list", cwd=repo))
    assert len(saved) == 1 and saved[0]["active"], saved
    backing = Path(saved[0]["path"])
    active_alias = s.dir / "active-alias.json"
    active_alias.symlink_to(backing)
    before = backing.read_bytes()
    result = s.cli_result("review", "rm", "--session", str(active_alias), cwd=repo)
    assert result.rc != 0 and "active" in result.out.lower(), result
    assert backing.read_bytes() == before and active_alias.is_symlink()
    tui.quit()

    saved = json.loads(s.cli("review", "list", cwd=repo))
    assert len(saved) == 1 and not saved[0]["active"], saved
    valid_bytes = backing.read_bytes()
    index = backing.parent.parent / "index.json"
    original_index = index.read_bytes()
    original_manifest = json.loads(original_index)
    original_entry = next(iter(original_manifest["entries"].values()))[0]

    for chained in (False, True):
        backing.write_bytes(valid_bytes)
        manifest = json.loads(original_index)
        middle = backing.parent / ("middle.json" if chained else "direct.json")
        middle.symlink_to(backing.name)
        links = [middle]
        if chained:
            top = backing.parent / "top.json"
            top.symlink_to(middle.name)
            links.append(top)
        for link in links:
            entry = original_entry.copy()
            entry["path"] = str(link.relative_to(index.parent))
            manifest["entries"][link.stem] = [entry]
        index.write_text(json.dumps(manifest))
        selected = links[-1]
        assert selected.resolve() == backing.resolve() and selected.is_symlink()
        index_before = index.read_bytes()

        removed = json.loads(s.cli("review", "rm", "--session", str(selected), "--empty", cwd=repo))
        assert removed == [], removed
        assert backing.read_bytes() == valid_bytes and index.read_bytes() == index_before

        removed = json.loads(s.cli("review", "rm", "--session", str(selected), cwd=repo))
        assert len(removed) == 1, removed
        assert not backing.exists(), "rm through a symlink must delete the backing review"
        assert all(link.is_symlink() for link in links), "session deletion must leave the links themselves"
        assert json.loads(s.cli("review", "list", "--all", cwd=repo)) == [], (
            "deleting the backing review must remove all matching index entries"
        )
