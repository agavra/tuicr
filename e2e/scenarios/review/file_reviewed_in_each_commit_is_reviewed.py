#!/usr/bin/env python3
# #247: a file reviewed in every commit that changes it is reviewed in total, in the all-commits view
# and in `tuicr review list` (what agents read). Baseline kept those per-commit marks off the total.
import json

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
    tui.keys("(").settle()  # c3 alone
    tui.cursor_on(r"═══ a\.txt").keys("r").wait_for("Files · 1/2")
    tui.keys(")").settle()  # c2 alone
    tui.keys(")").wait_gone(r"Commit Message \(").settle()  # every commit
    tui.expect("Files · 1/1").expect(r"▣ M a\.txt")
    tui.save().quit()

    listed = json.loads(s.cli("review", "list", "--repo", r))
    # file_count also holds the two commit messages, registered while each commit was shown alone
    [review] = listed
    assert review["reviewed_count"] == 1, f"review list counts a.txt unreviewed: {review}"
