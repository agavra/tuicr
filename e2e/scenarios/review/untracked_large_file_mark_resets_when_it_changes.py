#!/usr/bin/env python3
# A reviewed mark on an untracked file too large to show must reset when the file changes.
# Baseline hashed every version alike (zero blob id), so the mark survived any change.
from e2e import Scenario, repos, scenario

LARGE = 10 * 1024 * 1024 + 1


@scenario
def main(s: Scenario) -> None:
    r = repos.empty_repo(s.dir / "repo")
    repos.write(r / "keep.txt", "keep\n")
    repos.git(r, "add", "-A")
    repos.git(r, "commit", "-qm", "base")
    repos.write(r / "huge.log", "x" * LARGE)

    tui = s.start("-w", cwd=r)
    tui.wait_for("Files · 0/1").keys("Escape")
    tui.cursor_on(r"═══ huge\.log").keys("r").wait_for("Files · 1/1")

    repos.write(r / "huge.log", "x" * (LARGE + 1))
    tui.cmd("e").settle()
    tui.wait_for("Files · 0/1")  # the mark survives the change otherwise
    tui.quit()
