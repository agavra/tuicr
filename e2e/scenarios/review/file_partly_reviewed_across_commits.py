#!/usr/bin/env python3
# #247: a file reviewed in some of the selected commits that change it, but not all, shows as partly
# reviewed (◩), including after a restart. Baseline showed it plainly unreviewed (▢).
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
    tui.keys(")").wait_for(r"Commit Message \(").settle()  # c2 alone
    tui.cursor_on(r"═══ a\.txt").keys("r").wait_for("Files · 1/2")
    tui.keys(")").wait_gone(r"Commit Message \(").settle()  # every commit
    tui.expect("Files · 0/1").expect(r"◩ M a\.txt").expect(r"═══ ◩ a\.txt")
    tui.save().quit()

    tui = s.start("-r", "HEAD~2..HEAD", cwd=r, keep=True)
    tui.wait_for("Files · 0/1").expect(r"◩ M a\.txt")  # partial marks are read back otherwise
    tui.quit()
