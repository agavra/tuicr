#!/usr/bin/env python3
# Covers PR 4 (s06-046): an inline comment fetched from a pending review retains its draft marker.
from e2e import Scenario, pr_comment, scenario


@scenario
def main(s: Scenario) -> None:
    tui = s.forge_open("https://gitea.example.com/octo/demo.git")
    pr_comment(tui, "pending inline review")
    tui.keys(";c").wait_for("COMMENT").keys("pending review summary").keys("Enter").wait_for("pending review summary")
    tui.cmd("submit draft").wait_for("Push pending|Submit review to").keys("y")
    tui.wait_for(r"gitea/forgejo @me pending").keys("}").cursor_on("1[╭ ]▌ pub fn greet")
    tui.wait_for("pending inline review").wait_for(r"\[gitea/forgejo @me")
    tui.check(r"gitea/forgejo @me draft", "Gitea's fetched inline draft should show a draft marker")
    tui.quit()
