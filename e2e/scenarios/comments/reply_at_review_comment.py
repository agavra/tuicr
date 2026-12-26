#!/usr/bin/env python3
# Covers #711: pressing `c` on a review comment saves another review-level comment.
from e2e import Scenario, scenario


@scenario
def main(s: Scenario) -> None:
    tui = s.diff()
    tui.comment("comment text 1", key=";c")
    tui.keys("m").wait_for("comment text 1")
    tui.comment("comment text 2")
    tui.save()

    session = s.session()
    assert [comment["content"] for comment in session["review_comments"]] == ["comment text 1", "comment text 2"], (
        session["review_comments"]
    )
    for path, review in session["files"].items():
        assert review["file_comments"] == [] and review["line_comments"] == {}, (path, review)
    tui.quit()
