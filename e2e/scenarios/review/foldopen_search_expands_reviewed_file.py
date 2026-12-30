#!/usr/bin/env python3
# #1112: foldopen = ["search"] searches inside a collapsed reviewed file and expands the file on a match.
from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo = repos.empty_repo(s.dir / "repo")
    repos.write(repo / "a.txt", "alpha\n")
    repos.write(repo / "z_target.txt", "before\nafter\n")
    repos.git(repo, "add", ".")
    repos.git(repo, "commit", "-qm", "base")
    repos.write(repo / "a.txt", "changed alpha\n")
    repos.write(repo / "z_target.txt", "before\nHIDDEN_NEEDLE\nafter\n")
    repos.write(s.dir / "config" / "tuicr" / "config.toml", 'foldopen = ["search"]\n')

    tui = s.start("-w", cwd=repo, keep=True)
    tui.wait_for("changed alpha")
    tui.keys("G").wait_for(r"z_target\.txt")
    tui.keys("r").wait_for("Files · 1/2")
    tui.reject("HIDDEN_NEEDLE")
    tui.keys("/").type("HIDDEN_NEEDLE").keys("Enter")
    tui.wait_for(r"\[1/1\]|No matches for")
    tui.reject("No matches for")
    tui.wait_for("HIDDEN_NEEDLE")
    assert "HIDDEN_NEEDLE" in tui.cursor_row(), f"cursor not on the expanded match: {tui.cursor_row()!r}"
    tui.quit()
