#!/usr/bin/env python3
# Covers the viewport-indicator feature request: the tree uses its rendered rows, after filtering and collapsing.
from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo = repos.empty_repo(s.dir / "repo")
    repos.write(repo / "base.txt", "base\n")
    repos.git(repo, "add", "-A")
    repos.git(repo, "commit", "-qm", "base")
    for i in range(60):
        repos.write(repo / "files" / f"file-{i:02}.txt", "new\n")
    repos.git(repo, "add", "-A")
    repos.write(s.dir / "config" / "tuicr" / "config.toml", "show_commits = false\n")
    tui = s.start("-w", cwd=repo, keep=True, rows=24)
    tui.wait_for("Files · 0/60").keys(";h").settle()
    tui.check(r"└─+ Top ┘", "file tree viewport must show Top at the beginning")
    tui.keys(*(["j"] * 30)).settle()
    tui.check(r"└─+ [0-9]+% ┘", "file tree viewport must show a percentage between the ends")
    tui.keys(*(["j"] * 60)).settle()
    tui.check(r"└─+ Bot ┘", "file tree viewport must show Bot at the end")
    tui.keys("O").settle()
    tui.check(r"└─+ All ┘", "a collapsed tree that fits must show All on the same frame")
    tui.keys("o", "i").type("file-00").keys("Enter").settle()
    tui.check(r"└.*i:file-00.* All ┘", "filtered tree rows must determine All without hiding the filter")
    tui.keys("I").settle()
    tui.check(r"└─+ Top ┘", "clearing the tree filter must restore Top")
    tui.quit()
