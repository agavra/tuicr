#!/usr/bin/env python3
# PR #1030 review: in `-r … -w`, a.txt reviewed on each row. An edit to it, then `:e` with no commit selected (a full
# reload), must leave the new edit unreviewed once a single commit is shown again. Red against an earlier draft of
# this branch, which kept the unstaged row's older diff through that reload, so its mark reviewed the new edit.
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
    repos.write(r / "a.txt", "one\ntwo\nseen edit\n")
    tui = s.start("-r", "HEAD~1..HEAD", "-w", cwd=r)
    tui.wait_for("Files · 0/1").keys("Escape")
    tui.keys(")").wait_for(r"Commit Message \(").settle()  # c2 alone
    tui.cursor_on(r"═══ a\.txt").keys("r").wait_for("Files · 1/2")
    tui.keys("(").wait_gone(r"Commit Message \(").wait_for("seen edit")  # unstaged alone
    tui.cursor_on(r"═══ .*a\.txt").keys("r").wait_for(r"▣ M a\.txt")
    repos.write(r / "a.txt", "one\ntwo\nseen edit\nunseen edit\n")
    tui.keys(";k").keys("Space").settle()  # no commit selected
    tui.cmd("e").wait_for("unseen edit").settle()
    tui.keys(";k").keys("j").wait_for("▸.*c2").keys("Enter").wait_for(r"Commit Message \(").settle()  # c2 alone
    tui.keys(")").wait_gone(r"Commit Message \(").settle()  # every row
    tui.check(r"[▢◩] M a\.txt", "the edit made before the full reload is reviewed in total unseen")
    tui.quit()
