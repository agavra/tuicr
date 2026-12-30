#!/usr/bin/env python3
# Covers #1072.
# GitHub emoji shortcodes render as emoji in the PR description, PR comments and remote review threads; inline code
# and GitHub-only custom emoji (`:octocat:`) stay as text.
from e2e import Scenario, scenario


@scenario
def main(s: Scenario) -> None:
    tui = s.pr_open("emoji_shortcodes")
    tui.wait_for(r"Ships it 🚀 with `?:rocket:`? kept in code and :octocat: kept as text")
    tui.wait_for("Thanks ❤️ for this")
    tui.wait_for("👍 remote thread approves")
    tui.reject(r"Ships it :rocket:")
    tui.quit()
