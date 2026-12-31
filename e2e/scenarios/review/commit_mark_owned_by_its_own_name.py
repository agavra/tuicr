#!/usr/bin/env python3
# PR #1030 review: c2 edits a.txt, c3 renames it to b.txt. After reviewing c3 and c2 together, then reviewing and
# unreviewing c2 alone, c2 is unreviewed: reviewing c3 and c4 must not review b.txt in total. Baseline kept c2's
# mark under b.txt, where c2's own view never reads or clears it.
import re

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
    repos.write(r / "b.txt", LINES + "edited in c2\nedited in c4\n")
    repos.git(r, "commit", "-qam", "c4")
    tui = s.start("-r", "HEAD~3..HEAD", cwd=r)
    tui.wait_for("Files · 0/1").keys("Escape")
    tui.keys(";k").keys("j").wait_for("▸.*c3").keys("Enter").wait_for(r"Commit Message \(")  # c3 alone
    tui.keys(";k").keys("j").wait_for("▸.*c2").keys("Space").wait_gone(r"Commit Message \(")  # c3 and c2
    tui.keys("Escape").cursor_on(r"═══ .*b\.txt").keys("r").wait_for(r"▣ R b\.txt")
    tui.keys(")").wait_for(r"═══ .*a\.txt").settle()  # c2 alone
    tui.cursor_on(r"═══ .*a\.txt").keys("r").wait_for(r"▣ M a\.txt").keys("r").wait_for(r"▢ M a\.txt")
    for _ in range(2):  # c3, then c4: reviewed whether or not the c3+c2 mark already reviewed c3
        tui.keys("(").wait_for(r"═══ .*b\.txt").settle()
        if re.search(r"▢ \w b\.txt", tui.screen()):
            tui.cursor_on(r"═══ .*b\.txt").keys("r").wait_for(r"▣ \w b\.txt")
    tui.keys("(").wait_gone(r"Commit Message \(").settle()  # every commit
    tui.check("Files · 0/1", "b.txt is reviewed in total while c2 is unreviewed")
    tui.quit()
