#!/usr/bin/env python3
# Marking a hunk reviewed (R) hides only the gap controls that belong to it. The hidden lines between it and an open
# neighbour stay, along with the neighbour's expander: a reviewed upper hunk keeps "N lines hidden" and the lower hunk's
# "↑ expand"; a reviewed lower hunk keeps the upper hunk's "↓ expand" and "N lines hidden". Only a gap between two
# reviewed hunks (or after a reviewed last hunk) disappears.
import re

from e2e import Scenario, Tui, repos, scenario

FIRST = r"@@ -7,7 \+7,7 @@"
SECOND = r"@@ -57,7 \+57,7 @@"


def gap_rows(tui: Tui, upper: str, lower: str) -> list[str]:
    """The diff-pane rows strictly between the hunk header matching `upper` and the one matching `lower`, trimmed."""
    rows = [ln.strip(" │▶") for ln in tui.diff_pane(tui.screen()).split("\n")]
    top = next(i for i, ln in enumerate(rows) if re.search(upper, ln))
    bottom = next(i for i, ln in enumerate(rows) if re.search(lower, ln))
    return [re.sub(r"\s+", " ", ln).strip() for ln in rows[top + 1 : bottom]]


@scenario
def main(s: Scenario) -> None:
    r = repos.empty_repo(s.dir / "repo")
    repos.write(r / "f.txt", "".join(f"row {i}\n" for i in range(1, 101)))
    repos.git(r, "add", "-A")
    repos.git(r, "commit", "-qm", "base")
    text = (r / "f.txt").read_text()
    repos.write(r / "f.txt", text.replace("row 10\n", "row 10 CHANGED\n").replace("row 60\n", "row 60 CHANGED\n"))
    tui = s.start("-w", cwd=r)
    tui.wait_for("row 60 CHANGED").keys("Escape")

    both_open = ["... ↓ expand (20 lines) ...", "... 43 lines hidden ...", "... ↑ expand (20 lines) ..."]
    rows = gap_rows(tui, FIRST, SECOND)[-3:]
    assert rows == both_open, f"gap between two open hunks: {rows}"

    # Upper hunk reviewed: the lower hunk keeps its "↑ expand"; the reviewed hunk's "↓ expand" goes.
    tui.keys("g", "]").wait_for(rf"▶ +{FIRST}")
    tui.keys("R").wait_gone("row 10 CHANGED").wait_for(rf"✓ {FIRST}")
    rows = gap_rows(tui, rf"✓ {FIRST}", SECOND)
    assert rows == both_open[1:], f"gap below a reviewed hunk: {rows}"

    # Lower hunk reviewed instead: the upper hunk keeps its "↓ expand"; the reviewed hunk's "↑ expand" goes.
    tui.keys("R").wait_for("row 10 CHANGED")
    tui.keys("]").wait_for(rf"▶ +{SECOND}")
    tui.keys("R").wait_gone("row 60 CHANGED").wait_for(rf"✓ {SECOND}")
    rows = gap_rows(tui, FIRST, rf"✓ {SECOND}")[-2:]
    assert rows == both_open[:2], f"gap above a reviewed hunk: {rows}"
    # The end-of-file gap belongs to the reviewed last hunk alone, so it goes with it.
    tui.reject(r"37 lines hidden")

    # Both reviewed: the gap between them belongs to neither open hunk and disappears.
    tui.keys("g", "]").wait_for(rf"▶ +{FIRST}")
    tui.keys("R").wait_gone("row 10 CHANGED").wait_for(rf"✓ {FIRST}")
    rows = gap_rows(tui, rf"✓ {FIRST}", rf"✓ {SECOND}")
    assert rows == [], f"gap between two reviewed hunks: {rows}"
    tui.quit()
