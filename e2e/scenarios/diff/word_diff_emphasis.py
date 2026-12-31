#!/usr/bin/env python3
# Covers #184: a modified line emphasizes only the changed word, in the unified and side-by-side views. `:set
# noworddiff` / `:set worddiff!` turn it off and on, and it survives a resize: since the renderers rebuild their
# annotations when the width changes, the frame drawn for the resize lost the emphasis before #860's fix.
# The 10WH word-diff budget keeps oversized lines plain even when they have a small edit.
import re

from e2e import Failure, Scenario, Tui, repos, scenario, sgr

OLD = "let total = 17;"
NEW = "let total = 14;"


def emphasis(tui: Tui, text: str) -> tuple[str, str, str]:
    """Backgrounds of `let` (unchanged), the number (changed) and `;` (unchanged) where `text` is on screen."""
    for row in tui.screen(colors=True, join=False).split("\n"):
        cells = sgr.cells(row)
        start = "".join(ch for ch, _, _ in cells).find(text)
        if start >= 0:
            return cells[start][2], cells[start + text.index("1")][2], cells[start + len(text) - 1][2]
    raise Failure(f"{text!r} is not on the screen", tui.screen())


def assert_emphasized(tui: Tui, text: str, where: str) -> None:
    word, number, tail = emphasis(tui, text)
    assert word == tail, f"{where}: unchanged words of {text!r} differ in background ({word!r} vs {tail!r})"
    assert number != word, f"{where}: the changed number of {text!r} is not emphasized (all {word!r})"


def assert_plain(tui: Tui, text: str, where: str) -> None:
    word, number, tail = emphasis(tui, text)
    assert word == number == tail, f"{where}: {text!r} is not one background ({word!r}, {number!r}, {tail!r})"


@scenario
def main(s: Scenario) -> None:
    r = repos.empty_repo(s.dir / "repo")
    wide_old = "let wide = 17;"
    wide_new = "let wide = 14;"
    suffix = " same" * 1600
    body = 'fn main() {\n    LINE\n    println!("{}", total);\n    WIDE' + suffix + "\n}\n"
    repos.write(r / "totals.txt", body.replace("LINE", OLD).replace("WIDE", wide_old))
    repos.git(r, "add", "totals.txt")
    repos.git(r, "commit", "-qm", "c1")
    repos.write(r / "totals.txt", body.replace("LINE", NEW).replace("WIDE", wide_new))
    repos.git(r, "commit", "-qam", "c2")

    tui = s.start("-r", "HEAD~1..HEAD", cwd=r)
    tui.wait_for("Files · 0/2").wait_for(re.escape(NEW)).settle()
    assert_emphasized(tui, OLD, "unified, default on")
    assert_emphasized(tui, NEW, "unified, default on")
    assert_plain(tui, wide_old, "unified, oversized line")
    assert_plain(tui, wide_new, "unified, oversized line")

    tui.cmd("set noworddiff").wait_for("Word diff: off").settle()
    assert_plain(tui, OLD, "unified, :set noworddiff")
    assert_plain(tui, NEW, "unified, :set noworddiff")

    tui.cmd("set worddiff!").wait_for("Word diff: on").settle()
    assert_emphasized(tui, OLD, "unified, :set worddiff!")
    assert_emphasized(tui, NEW, "unified, :set worddiff!")

    tui.resize(120, 45).settle(0.4)
    assert_emphasized(tui, OLD, "unified, after a resize")
    assert_emphasized(tui, NEW, "unified, after a resize")

    tui.cmd("diff").wait_for(re.escape(OLD) + ".*│.*" + re.escape(NEW)).settle()
    assert_emphasized(tui, OLD, "side-by-side, old column")
    assert_emphasized(tui, NEW, "side-by-side, new column")
    tui.quit()
