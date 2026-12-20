#!/usr/bin/env python3
# #1028 (part of #247), replacing #912's narrow-and-widen scenario: a reviewed mark belongs to the
# diff it was made on.
# A mark made on the whole range must not show on one commit's different diff of the file, and must
# still be there after widening back. Baseline kept the whole-range mark on the narrowed diff.
from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    r = repos.fresh(s.dir / "repo")
    repos.run(r, "git", "init", "-q", "-b", "main", str(r))
    repos.write(r / "a.txt", "one\n")
    repos.write(r / "b.txt", "x\n")
    repos.git(r, "add", "-A")
    repos.git(r, "commit", "-qm", "c1")
    repos.write(r / "a.txt", "one\ntwo\n")
    repos.write(r / "b.txt", "x2\n")
    repos.git(r, "commit", "-qam", "c2")
    repos.write(r / "a.txt", "one\ntwo\nthree\n")
    repos.git(r, "commit", "-qam", "c3")
    tui = s.start("-r", "HEAD~2..HEAD", cwd=r)
    tui.wait_for("Files · 0/2").keys("Escape")
    tui.cursor_on("three").keys("{").settle()
    tui.keys("r").wait_for("Files · 1/2")
    tui.keys(")").wait_for(r"Commit Message \(").settle()
    # c2 alone: its commit message, a.txt and b.txt; c2's diff of a.txt was never reviewed
    tui.expect("Files · 0/3").reject(r"▣ M a\.txt")
    tui.keys(")").wait_gone(r"Commit Message \(").settle()
    tui.expect("Files · 1/2")  # the whole-range mark is lost after widening back otherwise
    tui.quit()
