#!/usr/bin/env python3
# `:clear` stays undoable with `:q!` until `:w` (#1081): `:q`, a bare `q` under `q_quits = true` and the reviewed marks
# `r` and `R` do not save it, and both ways to quit refuse while it would delete saved comments.
from e2e import Scenario, because, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repos.write(s.path_of(s.name) / "config/tuicr/config.toml", "q_quits = true\n")
    tui = s.diff(keep=True)
    tui.cursor_on("4 ▌ second line")
    tui.comment("saved note")
    tui.cmd("clear").wait_gone("saved note")

    tui.keys("r").wait_for("Files · 1/8")
    tui.cursor_on(r'println!\("hello"\)')
    tui.keys("R").wait_for(r"✓ @@").settle()
    assert s.session_comments() == ["saved note"], "a reviewed mark saved the pending :clear"

    for quit_with in (("q",), (":q", "Enter")):
        with because(f"{quit_with[0]} did not refuse to quit with a pending :clear"):
            tui.keys(*quit_with).wait_for("No write since last change")
        assert s.session_comments() == ["saved note"], f"{quit_with[0]} saved the pending :clear"
        tui.cmd("version").wait_gone("No write since last change")

    tui.cmd("q!").wait_exit()
    tui = s.start("-r", "HEAD~2..HEAD", cwd=s.dir / "repo", keep=True)
    tui.wait_for("saved note").wait_for("Files · 0/8").keys("Escape")

    tui.cmd("clear").wait_gone("saved note")
    tui.save()
    tui.cmd("q").wait_exit()
    assert s.session_comments() == [], ":w did not save the :clear"
