#!/usr/bin/env python3
# Covers audit f082/f083/f088: review mutations follow aliases, preserve locked comments,
# and reject malformed inferred targets.
import json
from pathlib import Path

from e2e import Scenario, scenario


@scenario
def main(s: Scenario) -> None:
    tui = s.diff()
    repo = s.dir / "repo"
    tui.cursor_on(r"second line").comment("local draft").quit()

    listed = json.loads(s.cli("review", "list", "--repo", repo))
    assert len(listed) == 1, listed
    backing = Path(listed[0]["path"])
    alias = s.dir / "session-alias.json"
    alias.symlink_to(backing)

    added = json.loads(
        s.cli(
            "review",
            "add",
            "--session",
            alias,
            "--target-file",
            "README.md",
            "through alias",
            cwd=repo,
        )
    )
    assert added["content"] == "through alias", added
    assert alias.is_symlink(), "review add replaced the session symlink"
    saved = json.loads(backing.read_text())
    assert any(c["content"] == "through alias" for c in saved["files"]["README.md"]["file_comments"]), saved
    refreshed = json.loads(s.cli("review", "list", "--repo", repo))
    assert refreshed[0]["comment_count"] == 2, refreshed

    saved["files"]["README.md"]["file_comments"][0]["lifecycle_state"] = "pushed_draft"
    backing.write_text(json.dumps(saved))
    cleared = json.loads(s.cli("review", "clearc", "--session", alias, cwd=repo))
    assert cleared["cleared"] == 1, cleared
    comments = json.loads(s.cli("review", "comments", "--session", alias, cwd=repo))
    assert [c["content"] for c in comments] == ["through alias"], comments
    assert comments[0]["lifecycle_state"] == "pushed_draft", comments

    malformed = s.cli_result(
        "review",
        "add",
        "--session",
        alias,
        "--input",
        '{"content":"wrong scope","target":{"line":42}}',
        cwd=repo,
    )
    assert malformed.rc != 0 and "target.file" in malformed.out, malformed.out
    comments = json.loads(s.cli("review", "comments", "--session", alias, cwd=repo))
    assert [c["content"] for c in comments] == ["through alias"], comments
