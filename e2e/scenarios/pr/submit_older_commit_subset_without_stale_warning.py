#!/usr/bin/env python3
# Covers PR 8 (submit confirmation fixes): an older subset targets its own SHA without offering a PR reload.
from e2e import Scenario, scenario


@scenario
def main(s: Scenario) -> None:
    tui = s.pr_open(rows=40)
    tui.keys(";k", "j", "Enter").wait_for(r"Commit Message \(bbbbbbb\)").wait_for("line from commit B")
    tui.keys(";l").cursor_on("line from commit B").comment("review commit B")
    tui.cmd("submit comment").wait_for("Submit review to GitHub").wait_for("Head: bbbbbbb")
    assert "older PR revision" not in tui.screen(), "an intentional subset is shown as a stale PR revision"
    tui.keys("y").wait_for("Submitted GitHub review #1001")
    posts = tui.posts()
    assert len(posts) == 1 and posts[0]["payload"]["commit_id"] == "b" * 40, posts
    tui.quit()
