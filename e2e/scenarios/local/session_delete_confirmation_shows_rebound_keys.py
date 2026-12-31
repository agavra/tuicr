#!/usr/bin/env python3
# Covers PR 8 (UI modal fixes): the saved-session confirmation advertises the configured choices.
from e2e import Scenario, repos, scenario

CONFIG = """\
[keys.confirm]
y = "none"
Y = "none"
n = "none"
N = "none"
"<CR>" = "none"
"<Esc>" = "none"
a = "yes"
b = "no"
"""


@scenario
def main(s: Scenario) -> None:
    repo = repos.git_repo(s.dir / "repo")
    repos.write(s.dir / "config" / "tuicr" / "config.toml", CONFIG)
    tui = s.start(cwd=repo, keep=True, rows=45)
    tui.wait_for("Unstaged changes").keys("Enter")
    tui.wait_for("unstaged line").comment("keep this draft", key="C")
    tui.quit()
    tui = s.start(cwd=repo, keep=True, rows=45)
    tui.wait_for("Unstaged changes").keys("Tab", "Tab").wait_for("1 comments")
    tui.keys("d", "d").wait_for("Delete this saved review")
    tui.check(r"\[a\].*\[b\]", "session confirmation does not advertise rebound keys a and b")
    tui.keys("b").wait_gone("Delete this saved review").expect("1 comments")
    tui.quit()
