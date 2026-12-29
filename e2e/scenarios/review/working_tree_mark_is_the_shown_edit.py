#!/usr/bin/env python3
# PR #1030 review: in `-r … -w`, `r` on the unstaged row marks the edit on screen, not one made on disk since.
# Red against an earlier draft of this branch, which refetched the row on `r` and marked the newer edit too; it
# guards the working-tree rows' cache against that.
from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    r = repos.fresh(s.dir / "repo")
    repos.run(r, "git", "init", "-q", "-b", "main", str(r))
    repos.write(r / "a.txt", "one\n")
    repos.git(r, "add", "-A")
    repos.git(r, "commit", "-qm", "c1")
    repos.write(r / "a.txt", "one\ntwo\n")
    repos.git(r, "commit", "-qam", "c2")
    repos.write(r / "a.txt", "one\ntwo\nseen edit\n")
    tui = s.start("-r", "HEAD~1..HEAD", "-w", cwd=r)
    tui.wait_for("Files · 0/1").keys("Escape")
    tui.keys(")").wait_for(r"Commit Message \(").keys("(").wait_gone(r"Commit Message \(")  # unstaged alone
    tui.wait_for("seen edit").settle()
    repos.write(r / "a.txt", "one\ntwo\nunseen edit\n")
    tui.cursor_on(r"═══ .*a\.txt").keys("r").wait_for(r"▣ M a\.txt")
    tui.cmd("e").settle()
    tui.check(r"▢ M a\.txt", "the edit made after the view was loaded got marked")
    tui.expect("unseen edit")
    tui.quit()
