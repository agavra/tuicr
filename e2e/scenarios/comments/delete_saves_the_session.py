#!/usr/bin/env python3
# Covers #1051: deleting a comment (dd) saves the session like adding one does, so with `q_quits = true` a bare `q`
# quits at once after an add and delete (no "Saved session has comments"), and after deleting one of two comments
# (no "Press q again"); reopening the review shows only the comment that was kept.
from e2e import Scenario, because, repos, scenario, wait_cmd


@scenario
def main(s: Scenario) -> None:
    repos.write(s.dir / "config/tuicr/config.toml", "q_quits = true\n")
    tui = s.diff(keep=True)
    tui.cursor_on("4 ▌ second line")
    tui.comment("short-lived note")
    tui.keys("g", "g").keys("m")
    tui.keys("d", "d").wait_gone("short-lived note")
    with because("dd left the deleted comment in the saved session"):
        wait_cmd(5, lambda: s.session_comments() == [])
    with because("q did not quit after the only comment was deleted"):
        tui.keys("q").wait_exit()

    partial = f"{s.name}_partial"
    repos.write(s.path_of(partial) / "config/tuicr/config.toml", "q_quits = true\n")
    tui = s.diff(name=partial, keep=True)
    tui.cursor_on("4 ▌ second line")
    tui.comment("dropped note")
    tui.cursor_on(r"u32 \{ 2 \}")
    tui.comment("kept note")
    tui.keys("g", "g").keys("m")
    tui.keys("d", "d").wait_gone("dropped note").expect("kept note")
    with because("dd left the deleted comment in the saved session"):
        wait_cmd(5, lambda: s.session_comments(partial) == ["kept note"])
    with because("q did not quit after deleting one of two comments"):
        tui.keys("q").wait_exit()
    tui = s.open(name=partial, keep=True)
    tui.wait_for("Files · 0/8").keys("Escape")
    tui.cmd("summary").wait_for("SUMMARY").expect("kept note").reject("dropped note")
    tui.keys("Escape")
    tui.quit()
