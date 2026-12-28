#!/usr/bin/env python3
# #1091: a same-head `:e` reload that discovers the PR was merged refreshes the read-only
# guards: Approve / Request changes / Draft and :draft are refused, while :submit comment still posts.
from e2e import Scenario, pr_comment, scenario


@scenario
def main(s: Scenario) -> None:
    s.dir.mkdir(parents=True, exist_ok=True)
    variant = s.dir / "variant"
    variant.write_text("threads_and_commits\n")
    tui = s.pr_open(env={"E2E_VARIANT_FILE": str(variant)})
    tui.expect("Status: OPEN")
    # The PR is merged remotely without moving its head, then the user reloads.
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
