#!/usr/bin/env python3
# Covers slop audit s07-005: in a sparse checkout an empty untracked directory made the selector offer "Unstaged
# changes" as if there were some, although there is nothing to review. It has changes once the directory holds a file.
from e2e import Scenario, repos, scenario

NO_CHANGES = r"Unstaged changes +\(no changes\)"


@scenario
def main(s: Scenario) -> None:
    repo = repos.empty_repo(s.dir / "repo")
    repos.write(repo / "src/a.txt", "a\n")
    repos.write(repo / "docs/b.txt", "b\n")
    repos.git(repo, "add", "-A")
    repos.git(repo, "commit", "-qm", "sparse base")
    repos.git(repo, "sparse-checkout", "set", "--no-cone", "/src/*")  # patterns: tuicr scans without pathspecs
    (repo / "src/empty").mkdir()

    tui = s.start(cwd=repo)
    tui.wait_for("sparse base").wait_for("Unstaged changes")
    tui.check(NO_CHANGES, "an empty untracked directory counts as an unstaged change")
    tui.quit()

    repos.write(repo / "src/empty/new.txt", "new\n")
    tui = s.start(cwd=repo, name=f"{s.name}_filled")
    tui.wait_for("sparse base").wait_for("Unstaged changes")
    tui.reject(NO_CHANGES)
    tui.quit()
