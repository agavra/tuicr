#!/usr/bin/env python3
# Covers #1115, both facets:
# - with `complete_file_on_hunks = true`, marking the last unreviewed hunk of a file with `R` automatically marks the
#   file itself as reviewed (default: reviewed files visible, no auto-advance);
# - with `advance_on_reviewed` on and reviewed files hidden too, `R` on the last hunk moves on to the next unreviewed
#   hunk, past files that have none (e.g. the binary data.bin).
from e2e import Scenario, because, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo = repos.git_repo(s.dir / "repo")

    # default visible / no-advance: automatic file progress only.
    cfg_default = s.path_of(f"{s.name}_default") / "config" / "tuicr" / "config.toml"
    repos.write(cfg_default, "complete_file_on_hunks = true\n")
    tui = (
        s.start("-r", "HEAD~2..HEAD", cwd=repo, keep=True, name=f"{s.name}_default")
        .wait_for("Files · 0/8")
        .keys("Escape")
    )
    tui.keys("g").wait_for(r"┌ README\.md ─")
    tui.cursor_on("second line")
    with because("`R` on the last hunk did not automatically mark README.md reviewed"):
        tui.keys("R").wait_for("Files · 1/8")
    tui.quit()

    # advance_on_reviewed + show_reviewed=false: jump past the binary file to the next unreviewed hunk.
    cfg_advance = s.path_of(f"{s.name}_advance") / "config" / "tuicr" / "config.toml"
    repos.write(
        cfg_advance,
        "complete_file_on_hunks = true\nadvance_on_reviewed = true\nshow_reviewed = false\n",
    )
    tui = s.diff(keep=True, name=f"{s.name}_advance")
    tui.keys("g").wait_for(r"┌ README\.md ─")
    tui.cursor_on("second line")
    # data.bin comes next but is binary, so the next hunk is gone.txt's
    with because("`R` on the last hunk did not move on to the next unreviewed hunk"):
        tui.keys("R").wait_for("Files · 1/8").wait_for(r"▶ +@@ -1,2 \+0,0 @@").expect(r"┌ gone\.txt ─")
    tui.quit()
