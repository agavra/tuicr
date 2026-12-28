#!/usr/bin/env python3
# #1028 (part of #247): `:e` while narrowed to one commit is a reload of that partial view. It must not
# promote a mark made on the commit's diff into the whole-review `reviewed` flag (which the exit
# summary and `tuicr review list` count), nor lose a whole-range mark made before narrowing.
from pathlib import Path

from e2e import Scenario, repos, scenario


def three_commit_repo(path: Path) -> Path:
    r = repos.fresh(path)
    repos.run(r, "git", "init", "-q", "-b", "main", str(r))
    repos.write(r / "a.txt", "one\n")
    repos.git(r, "add", "-A")
    repos.git(r, "commit", "-qm", "c1")
    repos.write(r / "a.txt", "one\ntwo\n")
    repos.git(r, "commit", "-qam", "c2")
    repos.write(r / "a.txt", "one\ntwo\nthree\n")
    repos.git(r, "commit", "-qam", "c3")
    return r


@scenario
def main(s: Scenario) -> None:
    # A mark made on one commit stays scoped to that commit after a narrowed reload.
    r = three_commit_repo(s.dir / "repo")
    tui = s.start("-r", "HEAD~2..HEAD", cwd=r)
    tui.wait_for("Files · 0/1").keys("Escape")
    tui.keys(")").wait_for(r"Commit Message \(").settle()  # c2 alone
    tui.cursor_on("two").keys("r").wait_for("Files · 1/2")
    tui.cmd("e").wait_for("Reloaded").settle()
    tui.keys(")").wait_for("Files · 0/1").settle()  # back to the whole range
    tui.expect("Files · 0/1").reject(r"▣ M a\.txt")
    tui.save().quit()
    fr = s.session()["files"]["a.txt"]
    assert not fr["reviewed"], f"narrowed mark became the whole-review reviewed flag: {fr}"

    # A whole-range mark survives a narrowed reload and counts again after widening.
    r = three_commit_repo(s.dir / "repo_reverse")
    name = f"{s.name}_reverse"
    tui = s.start("-r", "HEAD~2..HEAD", cwd=r, name=name)
    tui.wait_for("Files · 0/1").keys("Escape")
    tui.cursor_on("three").keys("r").wait_for("Files · 1/1")
    tui.save()
    whole_hash = s.session(name)["files"]["a.txt"]["content_hash"]
    tui.keys(")").wait_for(r"Commit Message \(").settle()  # c2 alone
    tui.expect("Files · 0/2").reject(r"▣ M a\.txt")
    tui.cmd("e").wait_for("Reloaded").settle()
    tui.keys(")").wait_for("Files · 1/1").settle()  # back to the whole range
    tui.save().quit()
    fr = s.session(name)["files"]["a.txt"]
    assert fr["reviewed"], f"whole-range mark was lost by a narrowed reload: {fr}"
    assert fr["content_hash"] == whole_hash, f"narrowed reload replaced the whole-review hash: {fr}"
