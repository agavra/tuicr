#!/usr/bin/env python3
# Covers the viewport-indicator follow-up: the Sessions tab shows Top/XX%/Bot/All and updates on resize.
from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo = repos.empty_repo(s.dir / "repo")
    for i in range(13):
        repos.write(repo / "history.txt", f"history {i}\n")
        repos.git(repo, "add", "-A")
        repos.git(repo, "commit", "-qm", f"history commit {i:02}")

    # Save distinct reviews through the real TUI so the Sessions list exercises normal persistence and scoping.
    for count in range(1, 13):
        tui = s.start("-r", f"HEAD~{count}..HEAD", cwd=repo, keep=True, rows=12)
        tui.wait_for("Files ·").comment(f"saved review {count}", key="C").quit()

    tui = s.start(cwd=repo, keep=True, rows=12)
    tui.wait_for("Unstaged changes").keys("Tab", "Tab").wait_for("12 saved").settle()
    tui.check(r"^└─+ Top ┘$", "the Sessions tab must show Top at the beginning")
    tui.keys(*(["j"] * 9)).settle()
    tui.check(r"^└─+ [0-9]+% ┘$", "the Sessions tab must show a percentage between the ends")
    tui.keys(*(["j"] * 20)).settle()
    tui.check(r"^└─+ Bot ┘$", "the Sessions tab must show Bot at the final review")
    tui.keys(*(["k"] * 20)).settle()
    tui.check(r"^└─+ Top ┘$", "the Sessions tab must show Top after returning to the beginning")
    tui.resize(160, 30).settle()
    tui.check(r"^└─+ All ┘$", "the Sessions tab must show All when all reviews are visible")
    tui.quit()
