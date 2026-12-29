#!/usr/bin/env python3
# PR #1030 review: in `-r … -w`, reviewing a file in each commit must not review it in total while the working tree
# edits it too: those edits were never seen. Baseline left the staged/unstaged rows out of the commit-by-commit check.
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
    repos.write(r / "a.txt", "one\ntwo\nthree\n")
    repos.git(r, "commit", "-qam", "c3")
    repos.write(r / "a.txt", "one\ntwo\nthree\nunseen edit\n")
    tui = s.start("-r", "HEAD~2..HEAD", "-w", cwd=r)
    tui.wait_for("Files · 0/1").keys("Escape")
    tui.keys(")").wait_for(r"Commit Message \(").settle()  # c2 alone
    tui.cursor_on(r"═══ a\.txt").keys("r").wait_for("Files · 1/2")
    tui.keys("(").wait_for("three").settle()  # c3 alone
    tui.cursor_on(r"═══ a\.txt").keys("r").wait_for("Files · 1/2")
    tui.keys(")").settle()  # c2 alone
    tui.keys(")").wait_gone(r"Commit Message \(").settle()  # everything
    tui.check(r"◩ M a\.txt", "the commit marks reviewed the unseen working-tree edit")
    tui.expect("Files · 0/1").expect("unseen edit")
    tui.quit()
