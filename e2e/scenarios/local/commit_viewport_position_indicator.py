#!/usr/bin/env python3
# Covers the viewport-indicator feature request: inline history in either order and the Local target picker
# show viewport position, including short histories and expanding the shown rows.
from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo = repos.empty_repo(s.dir / "repo")
    for i in range(31):
        repos.write(repo / "history.txt", f"history {i}\n")
        repos.git(repo, "add", "-A")
        repos.git(repo, "commit", "-qm", f"history commit {i:02}")
    for order in ("descending", "ascending"):
        name = s.name + "_" + order
        repos.write(s.path_of(name) / "config" / "tuicr" / "config.toml", f'commit_order = "{order}"\n')
        tui = s.start("-r", "HEAD~20..HEAD", cwd=repo, name=name, keep=True, rows=24)
        tui.wait_for("Commits").keys(";k", *(["k"] * 25)).settle()
        tui.check(r"^└─+ Top ┘$", "inline commit history must show Top at the beginning")
        tui.keys(*(["j"] * 8)).settle()
        tui.check(r"^└─+ [0-9]+% ┘$", "inline commit history must show a percentage between the ends")
        tui.keys(*(["j"] * 25)).settle()
        tui.check(r"^└─+ Bot ┘$", "inline commit history must show Bot at the end")
        tui.keys(*(["k"] * 25)).settle()
        tui.check(r"^└─+ Top ┘$", "inline commit history must show Top when scrolled back")
        tui.quit()

    picker = s.start(cwd=repo, name=s.name + "_picker", rows=12)
    picker.wait_for("history commit 30").settle()
    picker.check(r"^└─+ Top ┘$", "the Local commit picker must show Top at the beginning")
    picker.keys(*(["j"] * 8)).settle()
    picker.check(r"^└─+ [0-9]+% ┘$", "the Local commit picker must show a percentage between the ends")
    picker.keys(*(["j"] * 60)).settle()
    picker.check(r"^└─+ Bot ┘$", "the Local commit picker must show Bot at the end")
    picker.keys("Enter").settle()
    picker.check(r"^└─+ [0-9]+% ┘$", "showing more commits must update the viewport position")
    picker.quit()

    short = s.start("-r", "HEAD~2..HEAD", cwd=repo, name=s.name + "_short")
    short.wait_for("Commits").settle()
    short.check(r"^└─+ All ┘$", "inline commit history that fits must show All")
    short.quit()
