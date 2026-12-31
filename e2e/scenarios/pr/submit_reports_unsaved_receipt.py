#!/usr/bin/env python3
# Covers audit finding s02-022: when the forge accepted the review but the local session cannot be written, tuicr says
# so. Reopening the PR would offer the same comments for submit again, and nothing hinted at that before.
import os
from pathlib import Path

from e2e import Scenario, pr_comment, scenario


def make_writable(root: Path) -> None:
    for path, _, _ in os.walk(root):
        os.chmod(path, os.stat(path).st_mode | 0o200)


@scenario
def main(s: Scenario) -> None:
    if os.getuid() == 0:
        s.skip("root ignores directory permissions")
    tui = s.pr_open()
    pr_comment(tui, "posted but not recorded")
    tui.cmd("submit comment").wait_for("Submit review to GitHub")
    s.on_exit(make_writable, s.dir)
    for top in (s.dir / "data", s.dir / "home"):
        for path, _, _ in os.walk(top):
            if Path(path).name in ("reviews", "sessions"):
                os.chmod(path, os.stat(path).st_mode & ~0o222)
    tui.keys("y").wait_for("Submitted GitHub review #1001|could not be saved")
    tui.check("#1001.*could not be saved", "a posted review whose local record was lost was reported as plain success")
    assert len(tui.posts()) == 1, tui.posts()
    make_writable(s.dir)
    tui.save().quit()
