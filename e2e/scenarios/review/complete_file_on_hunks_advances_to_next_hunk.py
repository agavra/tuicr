#!/usr/bin/env python3
# Covers #1115: with `complete_file_on_hunks` and `advance_on_reviewed` on and reviewed files hidden, `R` on the last
# hunk of a file moves on to the next unreviewed hunk, past files that have none.
from e2e import Scenario, because, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo = repos.git_repo(s.dir / "repo")
    repos.write(
        s.dir / "config" / "tuicr" / "config.toml",
        "complete_file_on_hunks = true\nadvance_on_reviewed = true\nshow_reviewed = false\n",
    )
    tui = s.start("-r", "HEAD~2..HEAD", cwd=repo, keep=True).wait_for("Files · 0/8").keys("Escape")
    tui.keys("g").wait_for(r"┌ README\.md ─")
    tui.cursor_on("second line")
    # data.bin comes next but is binary, so the next hunk is gone.txt's
    with because("`R` on the last hunk did not move on to the next unreviewed hunk"):
        tui.keys("R").wait_for("Files · 1/8").wait_for(r"▶ +@@ -1,2 \+0,0 @@").expect(r"┌ gone\.txt ─")
    tui.quit()
