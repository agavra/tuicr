#!/usr/bin/env python3
# #1091: a merged PR still takes a comment review (GitHub accepts it); approve and request-changes stay blocked.
from e2e import Scenario, pr_comment, scenario


@scenario
def main(s: Scenario) -> None:
    tui = s.pr_open("merged_pr")
    pr_comment(tui, "late note on merged PR")
    tui.cmd("submit comment").wait_for("Submit review to GitHub").expect("Event: Comment").keys("y")
    tui.wait_for("Submitted GitHub review #1001")
    posts = tui.posts()
    assert len(posts) == 1, f"expected exactly one review POST: {posts}"
    b = posts[0]["payload"]
    assert b["event"] == "COMMENT", b
    assert [c["body"] for c in b["comments"]] == ["late note on merged PR"], b["comments"]
    mark = tui.forge_mark()
    tui.cmd("submit approve").wait_for("Cannot submit Approve: PR is merged")
    assert tui.posts(since=mark) == [], f"approve on a merged PR posted: {tui.posts(since=mark)}"
    tui.quit()
