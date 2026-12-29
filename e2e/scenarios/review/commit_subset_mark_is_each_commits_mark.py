#!/usr/bin/env python3
# PR #1030 review: with 2 of 3 commits selected, a file reviewed in each of them shows reviewed, not partly
# reviewed; unreviewing it there unreviews it in each of them. Baseline showed ◩, and the unmark took the
# whole-review mark off while every commit kept its own.
from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    r = repos.fresh(s.dir / "repo")
    repos.run(r, "git", "init", "-q", "-b", "main", str(r))
    repos.write(r / "a.txt", "one\n")
    repos.git(r, "add", "-A")
    repos.git(r, "commit", "-qm", "c1")
    for n, line in ((2, "two"), (3, "three"), (4, "four")):
        with open(r / "a.txt", "a") as f:
            f.write(f"{line}\n")
        repos.git(r, "commit", "-qam", f"c{n}")
    tui = s.start("-r", "HEAD~3..HEAD", cwd=r)
    tui.wait_for("Files · 0/1").keys("Escape")
    tui.keys(")").wait_for(r"Commit Message \(").settle()  # c2 alone
    for _ in range(2):  # c2, then c3
        tui.cursor_on(r"═══ a\.txt").keys("r").wait_for("Files · 1/2")
        tui.keys("(").settle()
    tui.cursor_on(r"═══ a\.txt").keys("r").wait_for("Files · 1/2")  # c4
    tui.keys(";k").keys("j").wait_for("▸.*c3").keys("Space")  # c4 and c3
    tui.wait_gone(r"Commit Message \(").keys("Escape").settle()
    tui.check(r"▣ M a\.txt", "a file reviewed in each selected commit is not shown reviewed")
    tui.cursor_on(r"═══ .*a\.txt").keys("r").wait_for(r"▢ M a\.txt")
    tui.keys(")").wait_for(r"Commit Message \(").settle()  # c3 alone
    tui.check(r"▢ M a\.txt", "unmarking c4 and c3 left c3 reviewed")
    tui.keys(")").settle()  # c2 alone: left out of the unmark
    tui.check(r"▣ M a\.txt", "unmarking c4 and c3 unmarked c2")
    tui.keys(")").wait_gone(r"Commit Message \(").settle()  # every commit
    tui.check("Files · 0/1", "the whole review is still reviewed")
    tui.quit()
