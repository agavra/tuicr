#!/usr/bin/env python3
# Covers #711: pressing `c` on a file comment saves another file comment on the same file.
from e2e import Scenario, scenario


@scenario
def main(s: Scenario) -> None:
    tui = s.diff()
    tui.keys("g").comment("comment text 1", key="C")
    tui.keys("m").wait_for("comment text 1")
    tui.comment("comment text 2")
    tui.save()

    review = s.session()["files"]["README.md"]
    assert [comment["content"] for comment in review["file_comments"]] == ["comment text 1", "comment text 2"], review[
        "file_comments"
    ]
    assert review["line_comments"] == {}, review["line_comments"]
    tui.quit()
