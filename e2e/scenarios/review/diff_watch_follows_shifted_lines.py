#!/usr/bin/env python3
# Covers audit finding s02-004: lines inserted above an unstaged hunk in both the index and the worktree leave the
# hunk's text alone and only move it. The diff watcher must still pick that up, or the line numbers on screen (and any
# comment anchored to them) go stale.
import os
import shutil

from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo = repos.empty_repo(s.dir / "repo")
    base = "".join(f"row {i}\n" for i in range(1, 41))
    prefix = "new a\nnew b\nnew c\n"
    f, index = repo / "f.txt", repo / ".git" / "index"
    repos.write(f, base)
    repos.git(repo, "add", "f.txt")
    repos.git(repo, "commit", "-qm", "base")
    # Build the shifted index and worktree file up front, so both can be swapped in between two watch ticks.
    repos.write(f, prefix + base)
    repos.git(repo, "add", "f.txt")
    shutil.copy(index, s.dir / "index.shifted")
    shifted = repos.write(s.dir / "f.shifted", (prefix + base).replace("row 30\n", "row 30 EDITED\n"))
    repos.write(f, base)
    repos.git(repo, "add", "f.txt")
    repos.write(f, base.replace("row 30\n", "row 30 EDITED\n"))

    repos.write(s.dir / "config/tuicr/config.toml", "diff_watch_interval_ms = 500\n")
    tui = s.start(cwd=repo, keep=True)
    tui.wait_for("Unstaged changes").keys("Enter").wait_for("30 ▌ row 30 EDITED")
    os.replace(s.dir / "index.shifted", index)
    os.replace(shifted, f)
    tui.wait_for("33 ▌ row 30 EDITED")  # else: the watcher kept the old line numbers
    tui.reject("new a")  # the prefix is staged: not part of the unstaged diff
    tui.quit()
