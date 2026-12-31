#!/usr/bin/env python3
# Covers PR 2, s11-006: displacement warns that q had a built-in action.
from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo = repos.git_repo(s.dir / "repo")
    repos.write(s.dir / "config" / "tuicr" / "config.toml", '[keys.normal]\nqq = "quit"\n')
    tui = s.start("-w", cwd=repo, keep=True).wait_for("replaces 'q'")
    tui.check(r"replaces 'q' \(quit-hint\)", "keymap warning mislabeled the built-in q action")
    tui.keys("q", "q").wait_exit()
