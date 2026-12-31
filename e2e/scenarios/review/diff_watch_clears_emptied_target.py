#!/usr/bin/env python3
# Covers #872 / #696 and the wrap-across-empty follow-up: the watcher clears an emptied staged review and restores later
# changes. Exercise both cycles in one pane: first a stage/empty/restage of a long line with wrap enabled where the user
# never reopens the selector (wrap_lines must survive the empty transition), then the empty-selector-row/reselection
# path.
from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo = repos.git_repo(s.dir / "repo")
    repos.write(s.dir / "config/tuicr/config.toml", "diff_watch_interval_ms = 200\n")
    repos.write(repo / "long.txt", "word " * 60 + "TAIL_BEFORE\n")
    repos.git(repo, "add", "long.txt")

    tui = s.start(cwd=repo, keep=True)
    tui.wait_for("Unstaged changes").keys("j", "Enter").wait_for(r"long\.txt")
    tui.cmd("set wrap").wait_for("TAIL_BEFORE")

    # empty the staged review while wrap stays on; the watcher must notice.
    repos.git(repo, "commit", "-qm", "commit staged (long)")
    tui.wait_for("No staged changes", 15)

    # restage new long content without reopening the selector; wrap must be preserved.
    repos.write(repo / "long.txt", "word " * 60 + "TAIL_AFTER\n")
    repos.git(repo, "add", "long.txt")
    tui.wait_for(r"long\.txt", 15).wait_for("TAIL_AFTER", 15)

    # same pane: now re-exercise the selector-reopen / reselection path with a fresh "staged addition" target.
    repos.git(repo, "commit", "-qm", "commit staged (tail_after)")
    tui.wait_for("No staged changes", 15)
    repos.write(repo / "staged.txt", "staged addition fresh\n")
    repos.git(repo, "add", "staged.txt")
    tui.wait_for("staged addition fresh", 15)
    repos.git(repo, "commit", "-qm", "commit staged target")
    tui.wait_for("No staged changes", 15).wait_gone("staged addition fresh")
    tui.cmd("commits").wait_for(r"Staged changes.*\(no changes\)")
    tui.keys("j", "Enter").wait_gone(r"Staged changes.*\(no changes\)")  # the selector closed
    repos.write(repo / "staged.txt", "replacement staged line\n")
    repos.git(repo, "add", "staged.txt")
    tui.wait_for("replacement staged line", 15)
    tui.quit()
