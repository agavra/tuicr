#!/usr/bin/env python3
# Covers PR 4 (s05-001): a push during confirmation leaves inline comments on the reviewed GitLab diff version.
from e2e import Scenario, pr_comment, scenario


@scenario
def main(s: Scenario) -> None:
    flag = s.dir / "advance-head"
    tui = s.forge_open("https://gitlab.com/octo/demo.git", env={"E2E_GL_HEAD_FLAG": str(flag)})
    pr_comment(tui, "reviewed before push")
    tui.cmd("submit comment").wait_for("Submit review to GitLab")
    flag.touch()
    tui.keys("y").wait_for("Submitted GitLab review")
    [post] = tui.forge_posts("glab")
    position = post["payload"]["position"]
    refs = tuple(position[k] for k in ("base_sha", "start_sha", "head_sha"))
    assert refs == ("1" * 40, "6" * 40, "2" * 40), f"GitLab discussion used the wrong diff version: {refs}"
    tui.quit()
