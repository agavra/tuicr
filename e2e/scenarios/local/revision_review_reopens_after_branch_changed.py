#!/usr/bin/env python3
# #247: reopening `-r base..HEAD` after HEAD gained a commit finds the review saved before, without `:e`:
# unchanged files keep their marks, changed ones reset. Baseline keyed the session by the resolved commits
# only, so the new range opened an empty review.
from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    r = repos.empty_repo(s.dir / "repo")
    repos.write(r / "a.txt", "a1\n")
    repos.write(r / "b.txt", "b1\n")
    repos.git(r, "add", "-A")
    repos.git(r, "commit", "-qm", "base")
    repos.git(r, "branch", "base")
    repos.write(r / "a.txt", "a1\na2\n")
    repos.git(r, "commit", "-qam", "change a")
    repos.write(r / "b.txt", "b1\nb2\n")
    repos.git(r, "commit", "-qam", "change b")

    tui = s.start("-r", "base..HEAD", cwd=r)
    tui.wait_for("Files · 0/2").keys("Escape")
    tui.cursor_on(r"═══ a\.txt").keys("r").wait_for("Files · 1/2")
    tui.cursor_on(r"═══ b\.txt").keys("r").wait_for("Files · 2/2")
    tui.save().quit()

    repos.write(r / "a.txt", "a1\na2\na3\n")
    repos.git(r, "commit", "-qam", "change a again")

    tui = s.start("-r", "base..HEAD", cwd=r, keep=True)
    tui.wait_for(r"Files · \d/2").settle()
    tui.expect("Files · 1/2").expect(r"✓ b\.txt")  # opens an empty review otherwise
    tui.quit()
