#!/usr/bin/env python3
# File and hunk reviewed marks are saved as they are made, like comments, so `:q!` and a bare `q` under
# `q_quits = true` keep them, with or without comments in the review. Taking every mark off leaves no session file
# behind. A mark that cannot be saved is reported, and `:q` then stays open instead of losing it.
import shutil

from e2e import Scenario, because, repos, scenario, wait_cmd


@scenario
def main(s: Scenario) -> None:
    for how in ("force", "key", "comment"):
        name = f"{s.name}_{how}"
        repos.write(s.path_of(name) / "config/tuicr/config.toml", "q_quits = true\n")
        tui = s.diff(name=name, keep=True)
        if how == "comment":
            tui.cursor_on("4 ▌ second line")
            tui.comment("kept note")
        tui.keys("r").wait_for("Files · 1/8")
        tui.cursor_on(r'println!\("hello"\)')
        tui.keys("R").wait_for(r"✓ @@")
        with because("the marks were not saved as they were made"):
            wait_cmd(
                10,
                lambda name=name: (
                    s.session_reviewed("README.md", name)
                    and len(s.session(name)["files"]["src/main.rs"]["reviewed_hunks"]) == 1
                ),
            )
        if how == "force":
            tui.cmd("q!").wait_exit()
        else:
            with because("one q did not quit"):
                tui.keys("q").wait_exit()
        tui = s.start("-r", "HEAD~2..HEAD", cwd=s.dir / "repo", name=name, keep=True)
        tui.wait_for("Files · 1/8").expect(r"✓ @@")
        assert s.session_comments(name) == (["kept note"] if how == "comment" else [])
        tui.quit()

    unmarked = f"{s.name}_unmarked"
    tui = s.diff(name=unmarked, keep=True)
    tui.keys("r").wait_for("Files · 1/8")
    tui.cmd("q").wait_exit()
    tui = s.start("-r", "HEAD~2..HEAD", cwd=s.dir / "repo", name=unmarked, keep=True)
    tui.wait_for("Files · 1/8").keys("Escape")
    tui.keys("r").wait_for("Files · 0/8")
    tui.cmd("q").wait_exit()
    assert s.session_files(unmarked) == [], "an empty session was left behind"

    blocked = f"{s.name}_blocked"
    tui = s.diff(name=blocked, keep=True)
    reviews = s.session_files(blocked)[0].parents[1]
    shutil.rmtree(reviews)
    reviews.write_text("not a directory")
    tui.keys("r").wait_for("Reviewed mark not saved")
    tui.cmd("q").wait_for("Save failed")
    assert tui.alive(), ":q quit although the save failed"
    tui.cmd("q!").wait_exit()
