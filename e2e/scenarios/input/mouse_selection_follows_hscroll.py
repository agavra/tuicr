#!/usr/bin/env python3
# Covers audit finding s02-006: with wrap off, a mouse drag on a horizontally scrolled line selects the text under the
# pointer. It used to copy the text that far from the start of the line, off screen to the left.
import re

from e2e import Scenario, Tui, repos, scenario

WORDS = " ".join(f"word{i:02}" for i in range(60))


def drag_over(tui: Tui, word: str) -> None:
    """Press on the first cell of `word`'s last occurrence on screen, drag just past its end and release."""
    tui.settle()
    row, line = next((n, ln) for n, ln in enumerate(tui.screen().split("\n"), 1) if word in ln)
    start = [m.start() for m in re.finditer(word, line)][-1] + 1
    end = start + len(word)
    tui.type(f"\x1b[<0;{start};{row}M\x1b[<32;{end};{row}M\x1b[<0;{end};{row}m")


@scenario
def main(s: Scenario) -> None:
    repo = repos.empty_repo(s.dir / "repo")
    repos.write(repo / "f.txt", "before\n")
    repos.git(repo, "add", "-A")
    repos.git(repo, "commit", "-qm", "base")
    repos.write(repo / "f.txt", WORDS + "\n")
    clipboard = s.fake_clipboard()
    tui = s.start("-w", cwd=repo)
    tui.wait_for("word00").keys("Escape")

    def copied(word: str) -> str:
        clipboard.clear()
        drag_over(tui, word)
        tui.wait_for("VISUAL").keys("y")
        return clipboard.text()

    assert copied("word03") == "word03"  # control: not scrolled
    for view in ("unified", "side-by-side"):
        tui.keys(*("l" * 10)).wait_gone("word00")
        got = copied("word08")
        assert got == "word08", f"{view}: dragging over word08 on a scrolled line copied {got!r}"
        # in the unified view the gutter scrolls away too, so text reaches the pane's left edge
        first = min(re.findall(r"word\d\d", tui.screen()))
        got = copied(first)
        assert got == first, f"{view}: dragging over the leftmost {first} copied {got!r}"
        if view == "unified":
            tui.keys(*("h" * 10)).wait_for("word00").cmd("diff").wait_for("│.*word00")
    tui.quit()
