#!/usr/bin/env python3
# Covers #410: a GitHub thread with no line (a file-level thread) shows in the review comments section, and a reply
# to it stays under it once saved, as the editor was, instead of jumping above the thread.
# Baseline: the saved reply rendered above the thread it answers.
from e2e import Scenario, because, scenario

THREAD = "remote file thread: split this file"
REPLY = "split in the next PR"


def row_of(screen: str, text: str) -> int:
    return next(i for i, ln in enumerate(screen.split("\n")) if text in ln)


@scenario
def main(s: Scenario) -> None:
    tui = s.pr_open("file_level_thread")
    tui.cursor_on(THREAD).keys("c").wait_for(r"Add \[reply to @bob\]")
    tui.type(REPLY).keys("Enter").wait_saved_comment(REPLY)
    tui.wait_for(r"\[pending reply to @bob\]")
    scr = tui.screen()
    with because("a saved reply to a line-less thread renders under that thread"):
        assert row_of(scr, THREAD) < row_of(scr, REPLY), f"the reply is above its thread:\n{scr}"
    tui.quit()
