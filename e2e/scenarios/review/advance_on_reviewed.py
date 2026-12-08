#!/usr/bin/env python3
# Covers #575: with `advance_on_reviewed = true`, `r` moves on to the next unreviewed file and `R` to the next
# unreviewed hunk; unmarking a file leaves the cursor where it is.
from e2e import Scenario, because, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo = repos.git_repo(s.dir / "repo")
    repos.write(s.dir / "config" / "tuicr" / "config.toml", "advance_on_reviewed = true\n")
    tui = s.start("-r", "HEAD~2..HEAD", cwd=repo, keep=True).wait_for("Files · 0/8").keys("Escape")
    tui.keys("g").wait_for(r"┌ README\.md ─")
    with because("`r` did not move on to the next file"):
        tui.keys("r").wait_for("Files · 1/8").wait_for(r"┌ data\.bin ─")
    # back on the reviewed file, `r` unmarks it and stays
    tui.keys("g").wait_for(r"┌ README\.md ─")
    tui.keys("r").wait_for("Files · 0/8").expect(r"┌ README\.md ─")
    # `R` folds README.md's hunk and lands on the next hunk, gone.txt's (data.bin is binary, it has none)
    tui.cursor_on("second line")
    with because("`R` did not move on to the next hunk"):
        tui.keys("R").wait_for("Hunk marked reviewed").wait_for(r"▶ +@@ -1,2 \+0,0 @@").expect(r"┌ gone\.txt ─")
    tui.quit()
