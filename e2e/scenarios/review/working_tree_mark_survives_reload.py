#!/usr/bin/env python3
# PR #1030 review: in `-r … -w`, with only the unstaged row reviewed, the all-commits view shows the file partly
# reviewed (◩), and still does after `:e`. Baseline dropped the row's cached diff on reload without fetching it again.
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
    repos.write(r / "a.txt", "one\ntwo\nunstaged edit\n")
    tui = s.start("-r", "HEAD~1..HEAD", "-w", cwd=r)
    tui.wait_for("Files · 0/1").keys("Escape")
    tui.keys(")").wait_for(r"Commit Message \(").keys("(").wait_gone(r"Commit Message \(")  # unstaged alone
    tui.wait_for("unstaged edit").cursor_on(r"═══ .*a\.txt").keys("r").wait_for(r"▣ M a\.txt")
    tui.keys("(", "(").wait_for("two").settle()  # staged alone, then every row
    tui.expect(r"◩ M a\.txt")
    tui.cmd("e").settle()
    tui.check(r"◩ M a\.txt", "the reload lost the unstaged row's mark")
    tui.quit()
