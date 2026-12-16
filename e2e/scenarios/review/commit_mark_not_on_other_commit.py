#!/usr/bin/env python3
# #1028 (part of #247): reviewing commit by commit, a file marked on c2 must show unreviewed on c3,
# which changes it differently, and marked again on c2. Baseline kept one mark per path for every commit.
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
    tui = s.start("-r", "HEAD~2..HEAD", cwd=r)
    tui.wait_for("Files · 0/1").keys("Escape")
    tui.keys(")").wait_for(r"Commit Message \(").settle()
    # c2 alone: its commit message and a.txt
    tui.cursor_on("two").keys("r").wait_for("Files · 1/2")
    tui.keys("(").settle()
    # c3 alone: c3's diff of a.txt was never reviewed
    tui.expect("Files · 0/2").reject(r"▣ M a\.txt")
    tui.keys(")").settle()
    tui.expect("Files · 1/2").expect(r"▣ M a\.txt")
    tui.quit()
