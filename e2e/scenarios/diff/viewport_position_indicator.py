#!/usr/bin/env python3
# Covers the viewport-indicator feature request: diff position is Top/Bot/All/XX%, including side-by-side and
# the header fallback when the diff is the only pane.
from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo = repos.empty_repo(s.dir / "repo")
    repos.write(repo / "long.txt", "".join(f"row {i}\n" for i in range(120)))
    repos.git(repo, "add", "-A")
    repos.git(repo, "commit", "-qm", "base")
    repos.write(repo / "long.txt", "".join(f"row {i} changed\n" for i in range(120)))
    repos.write(s.dir / "config" / "tuicr" / "config.toml", "show_commits = false\n")
    tui = s.start("-w", cwd=repo, keep=True, rows=24)
    tui.wait_for(r"@@ -1,120 \+1,120 @@").settle()
    tui.check(r" Top ┘$", "diff viewport must show Top at the beginning")
    tui.keys("g").settle()
    tui.check(r"  0% ┘$", "single-digit percentages must be right-aligned in a three-column field")

    for side_by_side in (False, True):
        if side_by_side:
            tui.cmd("diff").settle()
        tui.keys("g", "C-d", "C-d").settle()
        tui.check(r" [0-9]+% ┘$", "diff viewport must show a percentage between the ends")
        tui.keys("H").settle()
        tui.check(r" [0-9]+% ┘$", "cursor-only movement must not change the viewport indicator")
        tui.keys("G").settle()
        tui.check(r" Bot ┘$", "diff viewport must show Bot at the end")
        tui.keys("g", "C-y").settle()
        tui.check(r" Top ┘$", "diff viewport must show Top after returning to the beginning")

    tui.keys(";e").wait_gone("Files ·").settle()
    tui.check(r"^ tuicr .* Top ", "a borderless diff must show its position in the header")
    tui.keys("G").settle()
    tui.check(r"^ tuicr .* Bot ", "the borderless header indicator must follow scrolling")
    tui.keys(";e").wait_for("Files ·")
    tui.keys("g", "C-y").settle()
    tui.resize(160, 300).settle()
    tui.check(r" All ┘$", "a diff that fits in the viewport must show All")
    tui.quit()
