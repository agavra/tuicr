#!/usr/bin/env python3
# Covers #1074.
# Covers #546 follow-up: in PR mode `;y` copies the open PR's URL, and `;o` and `:open-url` hand it to the system
# opener (a recording fake `open`/`xdg-open`) as a single argument, saying so on the status line.
from e2e import Scenario, scenario

URL = "https://github.com/octo/demo/pull/1"


@scenario
def main(s: Scenario) -> None:
    clipboard = s.fake_clipboard()
    opener = s.fake_opener()
    tui = s.pr_open()

    tui.keys(";y").wait_for(f"{URL} copied to clipboard")
    assert clipboard.text() == URL, f";y copied {clipboard.text()!r}, not the PR URL"

    tui.keys(";o").wait_for(f"Opened {URL}")
    assert opener.urls() == [URL], f";o opened {opener.urls()}, not the PR URL"

    tui.cmd("open-url")
    assert opener.urls(2) == [URL, URL], f":open-url opened {opener.urls()}, not the PR URL"
    tui.quit()
