#!/usr/bin/env python3
# Covers #410: `c` on a GitHub review thread drafts a reply. The editor names the thread's author, the saved draft shows
# under the thread as a pending reply, survives a restart and exports as a reply, and `:submit comment` posts it inside
# the review (a pending review, then addPullRequestReviewThreadReply with that review's id, then the COMMENT event).
# After the refetch the reply is part of the remote thread and the local draft is gone.
# Baseline: `c` on a thread only says "Move cursor to a diff line".
import json

from e2e import Scenario, because, scenario

REPLY = "reworded, thanks"


def reply_drafts(s: Scenario) -> list[tuple[str, str | None]]:
    """(content, thread id) of every line comment in the saved session."""
    files = s.session()["files"].values()
    return [
        (c["content"], (c.get("reply_to") or {}).get("thread_id"))
        for fr in files
        for cs in (fr.get("line_comments") or {}).values()
        for c in cs
    ]


@scenario
def main(s: Scenario) -> None:
    clipboard = s.fake_clipboard()
    tui = s.pr_open()
    tui.cursor_on("remote open thread: please reword")
    tui.keys("c")
    with because("c on a remote thread opens a reply editor naming the thread's author"):
        tui.wait_for(r"Add \[reply to @bob\]")
    tui.type(REPLY).keys("Enter").wait_saved_comment(REPLY)

    rows = tui.screen().split("\n")
    thread = next(i for i, ln in enumerate(rows) if "remote open thread: please reword" in ln)
    with because("the saved reply shows under the thread it answers, marked pending"):
        tui.wait_for(r"\[pending reply to @bob\]")
    rows = tui.screen().split("\n")
    reply = next(i for i, ln in enumerate(rows) if "pending reply to @bob" in ln)
    assert thread < reply, f"the pending reply is not under its thread (rows {thread}, {reply}):\n" + "\n".join(rows)
    assert reply_drafts(s) == [(REPLY, "PRRT_1")], f"the session lacks the reply and its thread: {s.session()}"

    # a restart keeps the draft under its thread
    tui.quit()
    tui = s.start("pr", "1", cwd=s.dir / "repo", env={"E2E_VARIANT": "threads_and_commits"}, keep=True)
    with because("the pending reply survives a restart"):
        tui.wait_for(r"\[pending reply to @bob\]", 20)

    tui.cmd("clip")
    lines = clipboard.text().splitlines()
    assert f"1. `README.md:2` (reply to @bob) - {REPLY}" in lines, "export lacks the reply:\n" + "\n".join(lines)

    mark = tui.forge_mark()
    tui.cmd("submit comment").wait_for("Submit review to GitHub").expect("Replies: 1").keys("y")
    tui.wait_for("Submitted GitHub review #1001", 15)
    calls = tui.mutations(since=mark)
    assert len(calls) == 3, f"expected pending review, reply, submit: {[c['argv'] for c in calls]}"
    create, mutation, submit = calls
    created = json.loads(create["stdin"])
    assert "repos/octo/demo/pulls/1/reviews" in create["argv"], create["argv"]
    assert "event" not in created and created["comments"] == [], f"the review was not created pending: {created}"
    fields = dict(a.split("=", 1) for a in mutation["argv"] if "=" in a)
    assert "addPullRequestReviewThreadReply" in fields["query"], fields
    assert (fields["threadId"], fields["reviewId"], fields["body"]) == ("PRRT_1", "PRR_1001", REPLY), fields
    assert "repos/octo/demo/pulls/1/reviews/1001/events" in submit["argv"], submit["argv"]
    assert json.loads(submit["stdin"])["event"] == "COMMENT", submit["stdin"]

    # the refetch shows the reply as a remote comment and drops the local copy
    tui.wait_gone(r"pending reply to @bob", 15).wait_for(r"↳ @reviewer").expect(REPLY)
    assert reply_drafts(s) == [], f"the submitted reply is still a local draft: {s.session()}"
    tui.quit()
