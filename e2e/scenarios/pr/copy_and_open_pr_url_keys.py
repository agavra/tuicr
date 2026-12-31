#!/usr/bin/env python3
# Covers #1074.
# Covers #546 follow-up:
# - on the selector's Pull Requests tab `Y` copies and `O` opens the highlighted PR's URL (not the first row's),
#   like gh-dash;
# - in PR mode `;y` copies the open PR's URL, and `;o` and `:open-url` hand it to the system opener as a single
#   argument, saying so on the status line.
# The opener and clipboard are recording fakes; the fixture lists both PRs.
from e2e import Scenario, repos, scenario

URL1 = "https://github.com/octo/demo/pull/1"
URL2 = "https://github.com/octo/demo/pull/2"


@scenario
def main(s: Scenario) -> None:
    clipboard = s.fake_clipboard()
    opener = s.fake_opener()
    repo = repos.pr_repo(s.dir / "repo")
    tui = s.start(cwd=repo, env={"E2E_VARIANT": "second_pr"})
    tui.wait_for("Pull Requests").settle().keys("Tab").wait_for("#2 ").keys("j").settle()

    # highlighted-PR actions target #2, not the first row.
    tui.keys("Y").wait_for(f"{URL2} copied to clipboard")
    assert clipboard.text() == URL2, f"Y copied {clipboard.text()!r}, not the highlighted PR's URL"

    tui.keys("O").wait_for(f"Opened {URL2}")
    assert opener.urls() == [URL2], f"O opened {opener.urls()}, not the highlighted PR's URL"

    tui.quit()

    # PR mode on PR #1: ;y copies, ;o and :open-url hand the URL to the system opener.
    tui = s.pr_open(name=f"{s.name}_pr_mode")
    tui.keys(";y").wait_for(f"{URL1} copied to clipboard")
    assert clipboard.text() == URL1, f";y copied {clipboard.text()!r}, not the PR URL"

    tui.keys(";o").wait_for(f"Opened {URL1}")
    assert opener.urls(2) == [URL2, URL1], f";o opened {opener.urls()}, not the PR URL"

    tui.cmd("open-url")
    assert opener.urls(3) == [URL2, URL1, URL1], f":open-url opened {opener.urls()}, not the PR URL"
    tui.quit()
