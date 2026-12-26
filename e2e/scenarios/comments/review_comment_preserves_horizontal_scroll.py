#!/usr/bin/env python3
# Covers #711: in side-by-side, opening a review-level comment (`<leader>c`) keeps the diff's horizontal scroll,
# as a line, file or range comment does.
# The review comment box is not panned, so resetting the scroll would be pointless.
from e2e import Scenario, repos, scenario

# The row starts with a digit ruler, so its first visible digit names the pan offset.
AT_LEFT_EDGE = "▌0123456789"
PANNED_BY_4 = "▌456789"  # one `l` keypress pans 4 columns: the ruler now starts at digit 4


@scenario
def main(s: Scenario) -> None:
    repo = repos.empty_repo(s.dir / "repo")
    repos.write(repo / "ruler.txt", "seed\n")
    repos.git(repo, "add", "-A")
    repos.git(repo, "commit", "-qm", "base")
    # The 80 spaces make the row wider than the pane; a row that fits on screen cannot be panned horizontally.
    repos.write(repo / "ruler.txt", "0123456789" + " " * 80 + "\n")
    repos.git(repo, "commit", "-qam", "ruler row")

    tui = s.start("-r", "HEAD~1..HEAD", cwd=repo)
    tui.wait_for("Files · 0/2").keys("Escape")
    tui.cmd("set nowrap").cmd("diff").wait_for("Diff view mode: side-by-side")
    tui.wait_for(AT_LEFT_EDGE)
    tui.keys("l").wait_for(PANNED_BY_4)

    tui.keys(";c").wait_for("^ COMMENT ")
    tui.check(PANNED_BY_4, "opening a review comment reset the side-by-side horizontal scroll")
    tui.quit()
