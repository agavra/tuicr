#!/usr/bin/env python3
# #1091:
# - a merged PR opened directly still takes a comment review (GitHub accepts it); approve is refused.
# - a same-head `:e` reload that discovers the PR was merged refreshes the read-only guards: Approve /
#   Request changes / Draft and :draft are refused, while :submit comment still posts.
# Startup and reload initialize the merged guards differently, so run both.
from e2e import Scenario, Tui, pr_comment, scenario


def _assert_comment_payload(tui: Tui, body: str) -> None:
    posts = tui.posts()
    assert len(posts) == 1, f"expected exactly one review POST: {posts}"
    payload = posts[0]["payload"]
    assert payload["event"] == "COMMENT", payload
    assert [c["body"] for c in payload["comments"]] == [body], payload["comments"]


@scenario
def main(s: Scenario) -> None:
    # merged-at-open: direct open of an already-merged PR.
    tui = s.pr_open("merged_pr", name=f"{s.name}_open")
    pr_comment(tui, "late note on merged PR")
    tui.cmd("submit comment").wait_for("Submit review to GitHub").expect("Event: Comment").keys("y")
    tui.wait_for("Submitted GitHub review #1001")
    _assert_comment_payload(tui, "late note on merged PR")
    mark = tui.forge_mark()
    tui.cmd("submit approve").wait_for("Cannot submit Approve: PR is merged")
    assert tui.posts(since=mark) == [], f"approve on a merged PR posted: {tui.posts(since=mark)}"
    tui.quit()

    # merged-after-reload: open an OPEN PR, then :e reloads with merged_on_reload fixture.
    d = s.path_of(f"{s.name}_reload")
    d.mkdir(parents=True, exist_ok=True)
    variant = d / "variant"
    variant.write_text("threads_and_commits\n")
    tui = s.pr_open(env={"E2E_VARIANT_FILE": str(variant)}, name=f"{s.name}_reload")
    tui.expect("Status: OPEN")
    variant.write_text("merged_on_reload\n")
    tui.cmd("e")
    tui.wait_for("Status: Merged")
    pr_comment(tui, "late note after reload")
    mark = tui.forge_mark()
    for command, warning in [
        ("submit approve", "Cannot submit Approve: PR is merged"),
        ("submit request-changes", "Cannot submit Request changes: PR is merged"),
        ("submit draft", "Cannot submit Draft"),
        ("draft", "Cannot change draft state: PR is merged"),
    ]:
        tui.cmd(command)
        tui.wait_for(warning)
        tui.reject("Submit review to GitHub")
        tui.reject(r"Convert PR back to draft\?")
    assert tui.posts(since=mark) == [], f"votes on a merged PR posted: {tui.posts(since=mark)}"
    tui.forge_reject(r'"pr", "ready"', since=mark)
    # A comment review is still allowed on the merged PR.
    tui.cmd("submit comment").wait_for("Submit review to GitHub").expect("Event: Comment").keys("y")
    tui.wait_for("Submitted GitHub review #1001")
    posts = tui.posts(since=mark)
    assert len(posts) == 1, f"expected exactly one review POST: {posts}"
    payload = posts[0]["payload"]
    assert payload["event"] == "COMMENT", payload
    assert [c["body"] for c in payload["comments"]] == ["late note after reload"], payload["comments"]
    tui.quit()
