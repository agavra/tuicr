#!/usr/bin/env python3
# Covers 10WH win-nav-index: clearing the selection restores comment rows before the next hunk jump.
from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo = repos.fresh(s.dir / "repo")
    repos.git(repo, "init", "-q", "-b", "main")
    for version in ("base", "older", "newer"):
        repos.write(repo / "a.txt", f"a {version}\n")
        repos.write(repo / "b.txt", f"b {version}\n")
        repos.git(repo, "add", "-A")
        repos.git(repo, "commit", "-qm", version)

    tui = s.start("-r", "HEAD~2..HEAD", cwd=repo)
    tui.wait_for("Files · 0/2").keys("Escape")
    tui.keys(")").wait_for(r"Commit Message \(")
    tui.cursor_on("a older").comment("Note scoped to older commit", key="C")
    tui.keys("(").wait_for("a newer").wait_gone("Note scoped to older commit")
    tui.keys(";k", "Space").wait_for("Select at least one commit")
    tui.wait_for("Note scoped to older commit").keys("Escape")

    tui.cursor_on("a newer").keys("]").settle()
    tui.check(r"┌ b\.txt ─+ ", "the next hunk jump should land in b.txt after its offset changes")
    tui.check(r"▶ +@@", "the next hunk jump should put the cursor on the hunk header")
    tui.quit()
