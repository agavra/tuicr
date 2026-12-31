#!/usr/bin/env python3
# PR #1030 review: c3 renames a.txt (edited by c2) to b.txt. Reviewing c3 and c2 together must not count a.txt as a
# reviewed file of its own in `tuicr review list`. Red against an earlier draft of this branch, which registered a.txt
# and marked it; since a subset mark leaves each commit's own diff alone, it guards against that.
import json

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
    tui.save().quit()

    [review] = json.loads(s.cli("review", "list", "--repo", r))
    assert review["reviewed_count"] == 0, f"a.txt counts as a reviewed file: {review}"
