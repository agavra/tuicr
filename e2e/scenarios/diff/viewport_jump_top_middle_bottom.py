#!/usr/bin/env python3
# Covers #1082: H and L jump the cursor to the top and bottom of the visible viewport without scrolling; the
# bindable middle action can reuse M under [keys.diff] even though M defaults to previous comment.
from e2e import Scenario, Tui, repos, scenario

CONFIG = """\
[keys.diff]
"M" = "go-to-viewport-middle"
"""


def diff_view(tui: Tui) -> tuple[list[str], int]:
    lines = tui.screen().split("\n")
    top = next(i for i, line in enumerate(lines) if "┌ long.txt" in line)
    left = lines[top].index("┌ long.txt")
    right = lines[top].index("┐", left)
    bottom = next(i for i in range(top + 1, len(lines)) if lines[i][left:].startswith("└"))
    rows = [line[left : right + 1] for line in lines[top + 1 : bottom]]
    cursor = next((i for i, row in enumerate(rows) if "▶" in row), -1)
    return rows, cursor


@scenario
def main(s: Scenario) -> None:
    repo = repos.empty_repo(s.dir / "repo")
    repos.write(repo / "long.txt", "".join(f"row {i}\n" for i in range(1, 121)))
    repos.git(repo, "add", "-A")
    repos.git(repo, "commit", "-qm", "base")
    repos.write(repo / "long.txt", "".join(f"row {i} changed\n" for i in range(1, 121)))
    repos.write(s.dir / "config" / "tuicr" / "config.toml", CONFIG)

    tui = s.start(cwd=repo, keep=True)
    tui.wait_for("Unstaged changes").keys("Enter").wait_for(r"long\.txt")
    tui.cmd("focus").wait_for("FOCUS")
    tui.keys("g", "C-d", "C-d", *(["j"] * 10)).settle()
    rows, cursor = diff_view(tui)
    before = [row.replace("▶", " ") for row in rows]
    middle = len(rows) // 2
    bottom = len(rows) - 1
    assert len(rows) >= 5, f"diff viewport is too short: {len(rows)} rows\n{tui.screen()}"
    assert cursor not in (0, middle, bottom), (
        f"precondition: cursor at row {cursor} of {len(rows)} does not distinguish the jumps\n{tui.screen()}"
    )

    tui.keys("H").settle()
    rows, cursor = diff_view(tui)
    assert cursor == 0, f"H did not move the cursor to the top of the viewport (row {cursor} of {len(rows)})"
    assert [row.replace("▶", " ") for row in rows] == before, "H scrolled the viewport"

    tui.keys("M").settle()
    rows, cursor = diff_view(tui)
    middle = len(rows) // 2
    assert cursor == middle, (
        f"configured M did not move the cursor to the middle row {middle} of the viewport (row {cursor})"
    )
    assert [row.replace("▶", " ") for row in rows] == before, "M scrolled the viewport"

    tui.keys("L").settle()
    rows, cursor = diff_view(tui)
    assert cursor == len(rows) - 1, (
        f"L did not move the cursor to the bottom of the viewport (row {cursor} of {len(rows)})"
    )
    assert [row.replace("▶", " ") for row in rows] == before, "L scrolled the viewport"
    tui.quit()
