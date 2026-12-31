#!/usr/bin/env python3
# PR #1030 review: c4 and c3 selected, a file reviewed in each of them shows reviewed; `:clear` drops those marks,
# so it shows unreviewed at once. Red against an earlier draft of this branch, whose in-memory selection mark `:clear`
# never refreshed: it kept showing ▣ with no mark left.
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
    tui.keys("(").wait_for(r"Commit Message \(").settle()  # c4 alone
    tui.cursor_on(r"═══ a\.txt").keys("r").wait_for("Files · 1/2")
    tui.keys(")").settle()  # c3 alone
    tui.cursor_on(r"═══ a\.txt").keys("r").wait_for("Files · 1/2")
    tui.keys(";k").keys("k").wait_for("▸.*c4").keys("Space")  # c4 and c3
    tui.wait_gone(r"Commit Message \(").keys("Escape").wait_for(r"▣ M a\.txt")
    tui.cmd("clear").settle()
    tui.check(r"▢ M a\.txt", "the selection still shows reviewed after :clear")
    tui.quit()
