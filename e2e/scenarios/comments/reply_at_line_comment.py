#!/usr/bin/env python3
# Covers #711: pressing `c` on a line comment saves a reply on the same line and side.
from e2e import Scenario, scenario


@scenario
def main(s: Scenario) -> None:
    tui = s.diff()
    tui.cursor_on("4 ▌ second line")
    tui.comment("comment text 1")
    tui.keys("m").wait_for("comment text 1")
    tui.comment("comment text 2")
    tui.save()

    review = s.session()["files"]["README.md"]
    comments = review["line_comments"]["4"]
    assert [comment["content"] for comment in comments] == ["comment text 1", "comment text 2"], comments
    assert [(comment["side"], comment["line_range"]) for comment in comments] == [("new", None), ("new", None)], (
        comments
    )
    assert list(review["line_comments"]) == ["4"], review["line_comments"]
    assert review["file_comments"] == [], review["file_comments"]
    tui.quit()
