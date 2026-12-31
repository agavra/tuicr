#!/usr/bin/env python3
# GitLab `:submit draft` of two comments where the second POST fails and the local session cannot be written: tuicr
# must say that the first comment, which did post, is not recorded. A reopened review would post it again.
import os
from pathlib import Path

from e2e import Scenario, scenario


def make_writable(root: Path) -> None:
    for path, _, _ in os.walk(root):
        os.chmod(path, os.stat(path).st_mode | 0o200)


@scenario
def main(s: Scenario) -> None:
    if os.getuid() == 0:
        s.skip("root ignores directory permissions")
    s.dir.mkdir(parents=True, exist_ok=True)
    failflag = s.dir / "failflag"
    failflag.touch()
    tui = s.forge_open("https://gitlab.com/octo/demo.git", env={"E2E_GL_FAIL_FLAG": str(failflag)})
    tui.keys("}").cursor_on("1[╭ ]▌ pub fn greet").comment("first-note")
    tui.cursor_on(r"2[╭ ]▌ +println").comment("second-note")
    tui.cmd("submit draft").wait_for("Inline: 2")
    s.on_exit(make_writable, s.dir)
    for top in (s.dir / "data", s.dir / "home"):
        for path, _, _ in os.walk(top):
            if Path(path).name in ("reviews", "sessions"):
                os.chmod(path, os.stat(path).st_mode & ~0o222)
    tui.keys("y").wait_for("Submit failed", 15).settle()
    # The message is longer than the status line; `:messages` shows all of it.
    tui.cmd("messages").settle()
    tui.check("could not be saved", "the unsaved receipt of a partly posted review was not reported")
    tui.keys("Escape").settle()
    make_writable(s.dir)
    tui.save().quit()
