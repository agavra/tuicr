#!/usr/bin/env python3
# Covers slop audit s07-004: with `backend = "cli"` a `diff.<driver>.textconv` filter from the user's config rewrote the
# diff, so the review showed converted text on line numbers that do not exist in the file. The review shows the file.
from e2e import Scenario, flows, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo = repos.empty_repo(s.dir / "repo")
    repos.write(repo / ".gitattributes", "*.txt diff=shout\n")
    repos.write(repo / "a.txt", "alpha\nbeta\n")
    repos.git(repo, "add", "-A")
    repos.git(repo, "commit", "-qm", "base")
    # upper-cases the text below an extra first line, so both the text and the line numbers differ from the file
    convert = repos.write(s.dir / "shout.sh", '#!/bin/sh\necho CONVERTED\ntr a-z A-Z < "$1"\n')
    repos.git(repo, "config", "diff.shout.textconv", f"sh '{convert}'")
    repos.write(repo / "a.txt", "alpha\ngamma\n")
    assert "+GAMMA" in repos.git(repo, "diff"), "precondition: git diff applies the textconv filter"

    repos.write(s.dir / "config/tuicr/config.toml", 'backend = "cli"\n')
    git = flows.GitCalls(s)
    tui = s.start("-w", cwd=repo, keep=True)  # keep the config written above
    tui.wait_for(r"a\.txt \[M\]").wait_for("(?i)gamma")
    assert git.cli_backend(), f'backend = "cli" did not take effect; git calls: {git.calls()}'
    tui.check(r"2 ▌ gamma", "the changed line is not shown as the file has it, on its own line 2")
    tui.reject("GAMMA|CONVERTED")
    tui.quit()
