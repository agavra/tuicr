#!/usr/bin/env python3
# Covers #1115: with `complete_file_on_hunks = true`, marking the last unreviewed hunk of a file
# reviewed with `R` automatically marks the file itself as reviewed.
from e2e import Scenario, because, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo = repos.git_repo(s.dir / "repo")
    repos.write(s.dir / "config" / "tuicr" / "config.toml", "complete_file_on_hunks = true\n")
    tui = s.start("-r", "HEAD~2..HEAD", cwd=repo, keep=True).wait_for("Files · 0/8").keys("Escape")
    tui.keys("g").wait_for(r"┌ README\.md ─")
    tui.cursor_on("second line")
    with because("`R` on the last hunk did not automatically mark README.md reviewed"):
        tui.keys("R").wait_for("Files · 1/8")
    tui.quit()
