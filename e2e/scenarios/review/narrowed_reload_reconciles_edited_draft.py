#!/usr/bin/env python3
# Covers #1028 (part of #247, maintainer review on #1104): `-r --file` drafts are the same on-disk file in
# every commit selection. Editing one while narrowed and pressing `:e` must still reconcile it against the
# whole review, clearing its stale reviewed mark and replacing its whole-review content hash.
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
    r = three_commit_repo(s.dir / "repo")
    draft = repos.write(r / "notes-draft.txt", "Draft v1\n")
    tui = s.start("-r", "HEAD~2..HEAD", "--file", "notes-draft.txt", cwd=r)
    tui.wait_for("Draft v1")
    tui.keys(")").wait_for(r"Commit Message \(").settle()  # c2 alone; drafts stay visible
    tui.cursor_on("Draft v1").keys("r").wait_for(r"▣ A notes-draft\.txt")
    tui.save()
    before = s.session()["files"]["notes-draft.txt"]
    assert before["reviewed"], f"test setup: the draft should start reviewed: {before}"

    repos.write(draft, "Draft v2\n")
    tui.cmd("e").wait_for("Draft v2").settle()
    tui.save().quit()

    fr = s.session()["files"]["notes-draft.txt"]
    assert not fr["reviewed"], f"edited draft stayed reviewed through a narrowed reload: {fr}"
    assert fr["content_hash"] != before["content_hash"], (
        f"narrowed reload kept the old draft content hash: before={before}, after={fr}"
    )
