#!/usr/bin/env python3
# ? opens help; / searches it: the match is highlighted and scrolled into view, a miss says so; ? and q close it,
# :help opens it too.
from e2e import Scenario, Tui, because, scenario, sgr, wait_cmd

TITLE = r"Help \(j/k scroll, h/l pan, / search\)"


def bg_of(tui: Tui, text: str) -> str:
    """The background (SGR parameters, e.g. '48;2;40;44;52'; '' = default) under the first character of `text`."""
    for line in tui.screen(colors=True, join=False).split("\n"):
        cells = sgr.cells(line)
        at = "".join(ch for ch, _, _ in cells).find(text)
        if at >= 0:
            return cells[at][2]
    return "<not on screen>"


@scenario
def main(s: Scenario) -> None:
    tui = s.diff()
    tui.keys("?").wait_for(TITLE).expect("Scroll down/up")
    # a match already in view gets the highlight background
    plain = bg_of(tui, "Search within diff")
    assert plain != "<not on screen>", f"precondition: 'Search within diff' not in the first help page\n{tui.screen()}"
    tui.keys("/").type("search within diff").keys("Enter")
    with because("help search did not highlight the matching line"):
        wait_cmd(10, lambda: bg_of(tui, "Search within diff") not in (plain, "<not on screen>"))
    hl = bg_of(tui, "Search within diff")
    # a match below the fold is scrolled into view and highlighted
    tui.reject("Cycle PR scope")
    tui.keys("/").type("cycle pr scope").keys("Enter")
    with because("help search did not scroll to a match below the fold"):
        tui.wait_for("Cycle PR scope")
    assert bg_of(tui, "Cycle PR scope") == hl, f"the scrolled-to match is not highlighted\n{tui.screen()}"
    # a miss says so and keeps the help open
    tui.keys("/").type("zzqqxx").keys("Enter").wait_for('No help matches for "zzqqxx"').check(TITLE, "help closed")
    tui.keys("?")
    tui.wait_gone(TITLE)
    tui.expect("Files · 0/8")
    tui.cmd("help").wait_for(TITLE)
    tui.keys("q").wait_gone(TITLE)
    tui.quit()
