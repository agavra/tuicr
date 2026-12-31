#!/usr/bin/env python3
# Covers PR 2, s01-003: a nested target must not silently broaden the requested scope.
import json

from e2e import Scenario, scenario


@scenario
def main(s: Scenario) -> None:
    tui = s.diff()
    path = s.session_files()[0]
    add = ("review", "add", "--session", str(path), "--input")
    for target in (
        {"type": "line", "file": "README.md", "line": 3, "end_line": 4},
        {"type": "file", "file": "README.md", "line": 3},
        {"type": "review", "file": "README.md", "line": 3},
        {"type": "range", "file": "README.md", "line": 3, "start_line": 4, "end_line": 4},
    ):
        result = s.cli_result(*add, json.dumps({"content": "mis-scoped note", "target": target}))
        assert result.rc != 0, f"review add silently accepted contradictory target {target}"
        assert "target" in result.out, result
    assert s.session_comments() == [], "invalid requests wrote comments"

    target = {"kind": "line-range", "file": "README.md", "start_line": 3, "end_line": 4}
    s.cli(*add, json.dumps({"content": "valid range", "target": target}))
    comments = json.loads(s.cli("review", "comments", "--session", str(path)))
    assert [(c["start_line"], c["end_line"]) for c in comments] == [(3, 4)], comments
    for start in ("line", "start_line"):
        target = {"type": "line", "file": "README.md", start: 2, "end_line": 2}
        result = s.cli_result(*add, json.dumps({"content": f"valid single line ({start})", "target": target}))
        assert result.rc == 0, f"review add rejected equal line endpoints: {result}"

    comments = json.loads(s.cli("review", "comments", "--session", str(path)))
    assert [(c["start_line"], c["end_line"]) for c in comments if c["content"].startswith("valid single")] == [
        (2, 2),
        (2, 2),
    ], comments
    tui.quit()
