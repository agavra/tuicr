#!/usr/bin/env python3
# Covers audit finding T2-4: with `backend = "cli"` and `diff.context = 0`, deleting old line 3
# of a 10-line file yields the deletion-only hunk `@@ -3 +2,0 @@` (new file 9 lines). The hidden
# context counts are 2 lines above and 7 below (not 1 and 8); expanding the EOF gap reveals new
# lines 3..9 with old lines 4..10 in order, and `:oN`/`:N` reach hidden old- and new-side lines.
import re

from e2e import Failure, Scenario, repos, scenario


def expect_rows_in_order(screen: str, expected: list[tuple[str, str]]) -> None:
    pos = -1
    for pattern, label in expected:
        m = re.search(pattern, screen)
        if m is None or m.start() <= pos:
            raise Failure(f"expected {label} in screen order", screen)
        pos = m.start()


@scenario
def main(s: Scenario) -> None:
    r = repos.empty_repo(s.dir / "repo")
    repos.write(s.dir / "config/tuicr/config.toml", 'backend = "cli"\n')
    repos.write(r / "a.txt", "".join(f"row {i}\n" for i in range(1, 11)))
    repos.git(r, "add", "-A")
    repos.git(r, "commit", "-qm", "base")
    repos.git(r, "config", "diff.context", "0")
    repos.write(r / "a.txt", "".join(f"row {i}\n" for i in range(1, 11) if i != 3))
    tui = s.start("-w", cwd=r, keep=True)
    tui.wait_for(r"@@ -3 \+2,0 @@")
    tui.expect(r"expand \(2 lines\)").expect(r"expand \(7 lines\)")
    tui.reject(r"expand \(1 lines\)|expand \(8 lines\)")

    # Expand the EOF gap and check unified new-side rows in order: new 3..9 carry old rows 4..10.
    tui.cursor_on(r"expand \(7 lines\)").keys("Enter").wait_gone(r"expand \(7 lines\)")
    unified = tui.screen()
    expect_rows_in_order(
        unified,
        [(rf"\b{new}\s+row {new + 1}\b", f"new line {new} (row {new + 1})") for new in range(3, 10)],
    )

    # Side-by-side shows both sides: each expanded row pairs old line N+1 with new line N.
    tui.cmd("diff").wait_for(r"row 4[^\n]*│[^\n]*row 4")
    sbs = tui.screen()
    expect_rows_in_order(
        sbs,
        [
            (rf"\b{old}\s+row {old}\b[^\n]*│[^\n]*\b{old - 1}\s+row {old}\b", f"old {old} / new {old - 1}")
            for old in range(4, 11)
        ],
    )

    # Fresh view: `:o2` in the pre-deletion gap expands new lines 1..2 and lands on old line 2.
    # The reload clears the expanded EOF rows, so its `expand (7 lines)` returning is the barrier.
    tui.cmd("e").wait_for(r"expand \(7 lines\)").keys("g")
    tui.cmd("o2").wait_for(r"▶[^\n]*\b2\s+row 2\b")
    tui.wait_gone(r"expand \(2 lines\)").expect(r"expand \(7 lines\)")

    # Fresh view: `:2` (new side) lands on new line 2 in the same pre-deletion gap; the reload
    # brings back the pre-gap expander that `:o2` expanded away.
    tui.cmd("e").wait_for(r"expand \(2 lines\)").keys("g")
    tui.cmd("2").wait_for(r"▶[^\n]*\b2\s+row 2\b")
    tui.wait_gone(r"expand \(2 lines\)").expect(r"expand \(7 lines\)")

    # Fresh view: `:3` (new side) reaches the EOF gap (new 3 is old 4) and expands one row; the
    # reload brings back the pre-gap expander that `:2` expanded away.
    tui.cmd("e").wait_for(r"expand \(2 lines\)").keys("g")
    tui.cmd("3").wait_for(r"▶[^\n]*\b4\s+row 4\b[^\n]*│[^\n]*\b3\s+row 4\b")
    tui.wait_gone(r"expand \(7 lines\)").expect(r"expand \(6 lines\)")

    # Fresh view: `:o10` reaches the EOF gap (old 10 is new 9) and expands it in full; the reload
    # brings back the full EOF expander that `:3` partially expanded.
    tui.cmd("e").wait_for(r"expand \(7 lines\)").keys("g")
    tui.cmd("o10").wait_for(r"▶[^\n]*\b10\s+row 10\b[^\n]*│[^\n]*\b9\s+row 10\b")
    tui.quit()
