#!/usr/bin/env python3
# Covers #1074.
# Covers #546 follow-up: on the selector's Pull Requests tab `Y` copies and `O` opens the highlighted PR's URL (not
# the first row's), like gh-dash; the opener is a recording fake `open`/`xdg-open`.
from e2e import Scenario, repos, scenario

URL = "https://github.com/octo/demo/pull/2"


@scenario
def main(s: Scenario) -> None:
    clipboard = s.fake_clipboard()
    opener = s.fake_opener()
    repo = repos.pr_repo(s.dir / "repo")
    tui = s.start(cwd=repo, env={"E2E_VARIANT": "second_pr"})
    tui.wait_for("Pull Requests").settle().keys("Tab").wait_for("#2 ").keys("j").settle()

    tui.keys("Y").wait_for(f"{URL} copied to clipboard")
    assert clipboard.text() == URL, f"Y copied {clipboard.text()!r}, not the highlighted PR's URL"

    tui.keys("O").wait_for(f"Opened {URL}")
    assert opener.urls() == [URL], f"O opened {opener.urls()}, not the highlighted PR's URL"
    tui.quit()
