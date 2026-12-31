#!/usr/bin/env python3
# PR #1030 review: c3 reviewed alone, the all-commits view shows the file partly reviewed (◩). Reviewing it there,
# then unreviewing it, must bring ◩ back (red against an earlier draft of this branch, which unmarked each commit on
# that unmark, dropping c3's own mark). Once each commit reviews it, though, unreviewing it in the all-commits view
# unreviews it in each commit, or the next load would review it in total again; baseline left each commit's mark.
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
    tui.keys("(").wait_for(r"Commit Message \(").settle()  # c3 alone
    tui.cursor_on(r"═══ a\.txt").keys("r").wait_for("Files · 1/2")
    tui.keys(")").settle()  # c2 alone
    tui.keys(")").wait_gone(r"Commit Message \(").wait_for(r"◩ M a\.txt")  # every commit
    tui.cursor_on(r"═══ .*a\.txt").keys("r").wait_for(r"▣ M a\.txt")
    tui.keys("r").settle()
    tui.check(r"◩ M a\.txt", "reviewing and unreviewing the whole review dropped c3's own mark")
    tui.keys(")").wait_for(r"Commit Message \(").settle()  # c2 alone
    tui.cursor_on(r"═══ a\.txt").keys("r").wait_for("Files · 1/2")
    tui.keys(")").wait_gone(r"Commit Message \(").wait_for(r"▣ M a\.txt")  # every commit: reviewed in total
    tui.cursor_on(r"═══ .*a\.txt").keys("r").settle()
    tui.check(r"▢ M a\.txt", "unreviewing the whole review left each commit's own mark")
    tui.keys("(").wait_for(r"Commit Message \(").settle()  # c3 alone
    tui.check(r"▢ M a\.txt", "unreviewing the whole review left c3 reviewed")
    tui.quit()
