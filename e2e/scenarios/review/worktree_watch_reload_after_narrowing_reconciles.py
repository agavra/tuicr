#!/usr/bin/env python3
# Covers #1028 (part of #247, maintainer review on #1104): in a `tuicr -w` review, diff-watch fills the
# commit pane and `)` narrows the selection, but the watch worker still fetches the full working tree.
# That fetch is whole-review content, so a real worktree edit must reconcile its reviewed mark instead
# of being kept as a stale partial-view mark.
from pathlib import Path

from e2e import Scenario, repos, scenario


def repo_with_worktree_edit(path: Path) -> Path:
    r = repos.fresh(path)
    repos.run(r, "git", "init", "-q", "-b", "main", str(r))
    repos.write(r / "a.txt", "one\n")
    repos.git(r, "add", "-A")
    repos.git(r, "commit", "-qm", "c1")
    repos.write(r / "a.txt", "one\ntwo\n")
    repos.git(r, "commit", "-qam", "c2")
    repos.write(r / "a.txt", "one\ntwo\nworktree\n")
    return r


@scenario
def main(s: Scenario) -> None:
    repo = repo_with_worktree_edit(s.dir / "repo")
    repos.write(s.dir / "config" / "tuicr" / "config.toml", "diff_watch_interval_ms = 200\n")
    tui = s.start("-w", cwd=repo, keep=True)
    tui.wait_for("worktree")
    # A first outside edit proves a watch tick ran, so the commit pane now
    # holds the history that `)` narrows.
    with open(repo / "a.txt", "a") as f:
        f.write("first edit\n")
    tui.wait_for("first edit", 15).settle()
    tui.cursor_on("first edit").keys("r").wait_for("Files · 1/1")
    tui.save()
    whole_hash = s.session()["files"]["a.txt"]["content_hash"]
    tui.keys(")").wait_for(r"Commit Message \(").settle()

    # A real working-tree edit must land as the whole-review diff, not be
    # skipped because the commit selection is strict.
    with open(repo / "a.txt", "a") as f:
        f.write("second edit\n")
    tui.wait_for("second edit", 15).settle()
    tui.save().quit()

    fr = s.session()["files"]["a.txt"]
    assert not fr["reviewed"], f"a real worktree edit kept the stale reviewed mark: {fr}"
    assert fr["content_hash"] != whole_hash, (
        f"the worktree content hash did not change after the edit: before={whole_hash}, after={fr}"
    )
