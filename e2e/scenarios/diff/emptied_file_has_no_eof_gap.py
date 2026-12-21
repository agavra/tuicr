#!/usr/bin/env python3
# Covers audit finding T2-4: a modified file truncated to empty has a deletion-only hunk
# `@@ -1,10 +0,0 @@`. The new side has zero lines, so no end-of-file context expander may appear
# after the hunk.
from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    r = repos.empty_repo(s.dir / "repo")
    repos.write(r / "a.txt", "".join(f"row {i}\n" for i in range(1, 11)))
    repos.git(r, "add", "-A")
    repos.git(r, "commit", "-qm", "base")
    repos.write(r / "a.txt", "")
    tui = s.start("-w", cwd=r)
    tui.wait_for("row 10").expect(r"@@ -1,10 \+0,0 @@")
    tui.reject(r"expand \(")
    tui.quit()
