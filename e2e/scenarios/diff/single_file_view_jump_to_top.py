#!/usr/bin/env python3
# Covers #1011: in single-file view, `g` jumps to the top of the current file rather than the first file in the diff.
from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    r = repos.empty_repo(s.dir / "repo")
    base = "".join(f"line {i}\n" for i in range(1, 61))
    repos.write(r / "alpha.txt", "alpha before\n")
    repos.write(r / "beta.txt", base)
    repos.git(r, "add", "-A")
    repos.git(r, "commit", "-qm", "base")

    changed = "".join(f"line {i} changed\n" for i in range(1, 61))
    repos.write(r / "alpha.txt", "alpha after\n")
    repos.write(r / "beta.txt", changed)

    tui = s.start("-w", cwd=r)
    tui.wait_for("Files · 0/2").keys("Escape").settle()
    tui.cmd("focus").wait_for("FOCUS")
    tui.keys("}").wait_for(r"┌ beta\.txt ").wait_for(r"▶\s+@@ -1,60").reject("alpha after")

    tui.keys("G").wait_for(r"▶\s+60\b.*line 60 changed").wait_gone(r"@@ -1,60")
    tui.keys("g").wait_for(r"┌ beta\.txt ").wait_for(r"▶\s+@@ -1,60").reject("alpha after")
    tui.quit()
