#!/usr/bin/env python3
# Covers #518: a codeberg.org (Forgejo) remote routes to the Gitea backend by hostname alone --
# no `tea` login configured (the fake's `logins list` is empty) -- so the PR opens through `tea`
# and a submitted review posts through `tea` too, instead of the GitHub catch-all claiming it.
from e2e import Scenario, pr_comment, scenario


@scenario
def main(s: Scenario) -> None:
    tui = s.forge_open("https://codeberg.org/octo/demo.git")
    api_tools = {c["tool"] for c in tui.forge_calls() if c["argv"][:1] == ["api"]}
    assert "tea" in api_tools, f"codeberg.org remote did not route to the tea/Gitea backend; api calls: {api_tools}"
    pr_comment(tui, "inline forgejo note")
    tui.keys(";c").wait_for("ctrl-s save").keys("forgejo overall").keys("Enter").wait_for("Review comment added")
    tui.cmd("submit comment").wait_for(r"Submit review to Gitea/Forgejo").expect("Event: Comment").keys("y")
    tui.wait_for(r"Submitted Gitea/Forgejo review")
    calls = tui.forge_posts("tea")
    assert len(calls) == 1, calls
    assert calls[0]["argv"][-1] == "/repos/octo/demo/pulls/1/reviews", calls[0]["argv"]
    payload = calls[0]["payload"]
    assert payload["event"] == "COMMENT" and payload["body"] == "forgejo overall", payload
    assert payload["comments"] == [{"path": "src/greet.rs", "body": "inline forgejo note", "new_position": 1}], payload
    tui.quit()
