#!/usr/bin/env python3
# Opening ONE historical commit reviews exactly that commit — its message and its own files, nothing from later commits
# or the working tree — whether we land on it from the startup selector (Enter on a commit row, no Space range), from
# `-r HEAD`, or from `-r <full-middle-sha>`.
from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo = repos.git_repo(s.dir / "repo")

    # startup selector: Enter on the "feat" commit row
    tui = s.start(cwd=repo, name=f"{s.name}_selector")
    tui.wait_for("Unstaged changes")
    tui.keys("j", "j", "j")  # rows: unstaged, staged, fix, feat, base -> cursor on "feat"
    tui.keys("Enter")
    tui.wait_for(r"Commit Message \([0-9a-f]+\)")
    tui.expect("feat: touch every file kind").expect("Files · 0/8")
    tui.expect(r"▢ M README\.md").expect(r"▢ D gone\.txt")
    tui.keys("Escape")
    tui.expect("second line")  # README.md's change from this very commit
    tui.reject("unstaged line")  # working-tree edit
    tui.reject(r"staged\.txt")
    tui.reject("fix: greeting")  # a later commit
    tui.reject(r"main\.rs")  # only touched by the later commit (the tree shows it as `main.rs` under `src/`)
    tui.quit()

    # `-r HEAD`: single ref reviews the tip commit against its parent, not the history up to it.
    tui = s.start("-r", "HEAD", cwd=repo, name=f"{s.name}_head")
    tui.wait_for(r"Commit Message \([0-9a-f]+\)").expect("fix: greeting").expect("Files · 0/2")
    tui.expect(r"src/main\.rs")
    tui.reject(r"README\.md").reject("feat: touch every file kind")  # an earlier commit
    tui.keys("Escape").expect("hello")
    tui.quit()

    # `-r <full-sha>` on the middle commit: its own seven files plus the message row (0/8), not the later commit's.
    sha = repos.git(repo, "rev-parse", "HEAD~1")
    tui = s.start("-r", sha, cwd=repo, name=f"{s.name}_sha")
    tui.wait_for(r"Commit Message \([0-9a-f]+\)").expect("feat: touch every file kind").expect("Files · 0/8")
    tui.expect(r"▢ M README\.md").expect(r"▢ D gone\.txt")
    tui.reject("fix: greeting").reject(r"main\.rs")  # the tree shows src/main.rs as `main.rs` under `src/`
    tui.quit()
