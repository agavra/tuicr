#!/usr/bin/env python3
# PR #1030 review: c2 adds a line that c3 replaces, so the c3+c2 diff never shows it. Reviewing c3 and c2 together
# must leave c2 alone unreviewed. Baseline marked each commit's own diff, showing the unseen line as reviewed.
from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    r = repos.fresh(s.dir / "repo")
    repos.run(r, "git", "init", "-q", "-b", "main", str(r))
    repos.write(r / "a.txt", "one\n")
    repos.git(r, "add", "-A")
    repos.git(r, "commit", "-qm", "c1")
    repos.write(r / "a.txt", "one\nnever shown together\n")
    repos.git(r, "commit", "-qam", "c2")
    repos.write(r / "a.txt", "one\nkept\n")
    repos.git(r, "commit", "-qam", "c3")
    repos.write(r / "a.txt", "one\nkept\nfour\n")
    repos.git(r, "commit", "-qam", "c4")
    tui = s.start("-r", "HEAD~3..HEAD", cwd=r)
    tui.wait_for("Files · 0/1").keys("Escape")
    tui.keys(";k").keys("j").wait_for("▸.*c3").keys("Enter").wait_for(r"Commit Message \(")  # c3 alone
    tui.keys(";k").keys("j").wait_for("▸.*c2").keys("Space").wait_gone(r"Commit Message \(")  # c3 and c2
    tui.keys("Escape").cursor_on(r"═══ .*a\.txt").keys("r").wait_for(r"▣ M a\.txt")
    tui.keys(")").wait_for(r"Commit Message \(").settle()  # c2 alone
    tui.check(r"▢ M a\.txt", "reviewing c3 and c2 together reviewed a line only c2 alone shows")
    tui.expect("never shown together")
    tui.quit()
