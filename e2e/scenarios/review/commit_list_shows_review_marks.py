#!/usr/bin/env python3
# #247: each commit row shows how much of its own changes is reviewed, counted like its single-commit
# view: ◩ for some, ✓ for every file and its message, also after a restart. Baseline showed no mark.
from e2e import Scenario, repos, scenario

C2_REVIEWED = r"✓\s+[0-9a-f]{7}\s.*\bc2\b"
C2_PARTLY = r"◩\s+[0-9a-f]{7}\s.*\bc2\b"
C3_MARKED = r"[✓◩]\s+[0-9a-f]{7}\s.*\bc3\b"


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
    tui.expect(C2_PARTLY).reject(C3_MARKED)
    tui.keys("{").settle().keys("r").wait_for("Files · 2/2")  # back up to the commit message
    tui.expect(C2_REVIEWED).reject(C3_MARKED)
    tui.save().quit()

    tui = s.start("-r", "HEAD~2..HEAD", cwd=r, keep=True)
    tui.wait_for("Files · ").expect(C2_REVIEWED)  # the row mark is read back on restart otherwise
    tui.quit()
