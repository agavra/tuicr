#!/usr/bin/env python3
# Covers slop audit s07-002: during a merge conflict `git ls-files` prints a conflicted path once per index stage, and
# `-A` (--all-files) listed the file three times. It must be listed once.
import subprocess

from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo = repos.empty_repo(s.dir / "repo")
    repos.write(repo / "clash.txt", "base\n")
    repos.write(repo / "calm.txt", "calm\n")
    repos.git(repo, "add", "-A")
    repos.git(repo, "commit", "-qm", "base")
    repos.git(repo, "checkout", "-qb", "topic")
    repos.write(repo / "clash.txt", "topic\n")
    repos.git(repo, "commit", "-qam", "topic")
    repos.git(repo, "checkout", "-q", "main")
    repos.write(repo / "clash.txt", "main\n")
    repos.git(repo, "commit", "-qam", "main")
    subprocess.run(["git", "merge", "-q", "topic"], cwd=repo, capture_output=True)  # stops at the conflict
    stages = repos.git(repo, "ls-files", "-u").splitlines()
    assert len(stages) == 3, f"precondition: clash.txt has three index stages: {stages}"

    tui = s.start("-A", cwd=repo)
    tui.wait_for(r"▢ calm\.txt").expect(r"▢ clash\.txt")
    tui.check(r"Files · 0/2", "a conflicted file is not listed exactly once")
    tui.quit()
