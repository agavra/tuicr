#!/usr/bin/env python3
# PR #1030 review: c2 edits a.txt, c3 renames it to b.txt. Reviewing b.txt on c3 alone must not review it in total:
# c2's edit, listed under a.txt, is unseen. Baseline matched commits by the final path only and skipped c2.
from e2e import Scenario, repos, scenario

LINES = "".join(f"line {n}\n" for n in range(1, 11))


@scenario
def main(s: Scenario) -> None:
    r = repos.fresh(s.dir / "repo")
    repos.run(r, "git", "init", "-q", "-b", "main", str(r))
    repos.write(r / "a.txt", LINES)
    repos.git(r, "add", "-A")
    repos.git(r, "commit", "-qm", "c1")
    repos.write(r / "a.txt", LINES + "edited in c2\n")
    repos.git(r, "commit", "-qam", "c2")
    repos.git(r, "mv", "a.txt", "b.txt")
    repos.git(r, "commit", "-qm", "c3")
    tui = s.start("-r", "HEAD~2..HEAD", cwd=r)
    tui.wait_for("Files · 0/1").expect(r"b\.txt").keys("Escape")
    tui.keys(")").wait_for(r"Commit Message \(").keys("(").wait_for(r"═══ .*b\.txt").settle()  # c3 alone
    tui.cursor_on(r"═══ .*b\.txt").keys("r").wait_for("Files · 1/2")
    tui.keys(")").wait_for(r"═══ .*a\.txt").settle()  # c2 alone
    tui.keys(")").wait_gone(r"Commit Message \(").settle()  # every commit
    tui.check("Files · 0/1", "reviewing the rename alone reviewed c2's edit of a.txt")
    # Reviewing c2's edit too reviews the renamed file in total.
    tui.keys(")").wait_for(r"═══ .*a\.txt").settle()  # c2 alone
    tui.cursor_on(r"═══ .*a\.txt").keys("r").wait_for("Files · 1/2")
    tui.keys(")").wait_gone(r"Commit Message \(").settle()
    tui.check("Files · 1/1", "a file reviewed in each commit across its rename is not reviewed in total")
    tui.quit()
