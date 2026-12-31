#!/usr/bin/env python3
# Covers slop audit s08-005: `--file <dir>` remembers its file list, and a reload followed a listed file that had since
# been replaced by a symlink, showing content from outside the reviewed directory (a FIFO hung the reload).
import os

from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    work = repos.fresh(s.dir / "tree")
    repos.write(work / "a.txt", "alpha text\n")
    repos.write(work / "b.txt", "beta text\n")
    repos.write(work / "c.txt", "gamma text\n")
    secret = repos.write(s.dir / "secret.txt", "outside secret\n")

    tui = s.start("--file", str(work), cwd=s.dir)
    tui.wait_for("alpha text").expect("beta text").expect("gamma text").keys("Escape")
    (work / "b.txt").unlink()
    (work / "b.txt").symlink_to(secret)
    repos.write(work / "a.txt", "alpha edited\n")
    tui.cmd("e").wait_for("alpha edited")  # barrier: the reload is on screen
    tui.reject("outside secret").reject(r"b\.txt")

    (work / "c.txt").unlink()
    os.mkfifo(work / "c.txt")
    repos.write(work / "a.txt", "alpha again\n")
    tui.cmd("e").wait_for("alpha again")  # a reload that opens the FIFO never gets here
    tui.reject(r"c\.txt")

    # the reviewed directory itself becomes a link to another one
    repos.write(s.dir / "other" / "a.txt", "outside secret\n")
    work.rename(s.dir / "moved")
    work.symlink_to(s.dir / "other")
    tui.cmd("e").wait_for("outside secret|No changes")
    tui.reject("outside secret")
    tui.quit()
