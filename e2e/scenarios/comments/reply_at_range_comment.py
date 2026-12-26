#!/usr/bin/env python3
# Covers #711: pressing `c` on a range comment saves a reply covering the same range and side.
from e2e import Scenario, scenario

RANGE = {"start": 1, "end": 2}


@scenario
def main(s: Scenario) -> None:
    tui = s.diff()
    tui.cursor_on("1 ▌ delete me")
    tui.keys("v", "j").comment("comment text 1")
    tui.keys("m").wait_for("comment text 1")
    tui.comment("comment text 2")
    tui.save()

    review = s.session()["files"]["gone.txt"]
    comments = review["line_comments"]["2"]
    assert [comment["content"] for comment in comments] == ["comment text 1", "comment text 2"], comments
    assert [(comment["side"], comment["line_range"]) for comment in comments] == [("old", RANGE), ("old", RANGE)], (
        comments
    )
    assert list(review["line_comments"]) == ["2"], review["line_comments"]
    tui.quit()
