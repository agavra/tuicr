#!/usr/bin/env python3
# Covers the viewport-indicator follow-up: the Pull Requests tab counts filtered rows and its load-more row.
from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo = repos.pr_repo(s.dir / "repo")
    tui = s.start(cwd=repo, rows=12, env={"E2E_LIST_ROWS": "45"})
    tui.wait_for("Pull Requests").keys("Tab").wait_for("30 loaded").settle()
    tui.check(r"^└─+ Top ┘$", "the Pull Requests tab must show Top at the beginning")
    tui.keys(*(["j"] * 12)).settle()
    tui.check(r"^└─+ [0-9]+% ┘$", "the Pull Requests tab must show a percentage between the ends")
    tui.keys(*(["j"] * 40)).wait_for("▸ .*load more pull requests").settle()
    tui.check(r"^└─+ Bot ┘$", "the PR load-more row must count as the end of the shown list")
    tui.keys("Enter").wait_for("45 loaded").settle()
    tui.check(r"^└─+ [0-9]+% ┘$", "loading more PRs must update the viewport position")
    tui.keys(*(["j"] * 50)).settle()
    tui.check(r"^└─+ Bot ┘$", "the Pull Requests tab must show Bot at the final PR")

    tui.keys("/").type("Row 45 ").keys("Enter").wait_for("▸ .*Row 45 ").settle()
    tui.check(r"^└─+ All ┘$", "a filtered PR list that fits must show All")
    tui.keys("/").keys("C-u").type("no matching PR").keys("Enter")
    tui.wait_for("No pull requests match").settle()
    tui.check(r"^└─+ All ┘$", "an empty filtered PR list must show All")
    tui.quit()
