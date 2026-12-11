#!/usr/bin/env python3
# A leading `~/` in the `editor` config expands against `$HOME` while preserving basename detection.
from pathlib import Path

from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    d = s.dir
    repo = repos.git_repo(d / "repo")
    readme = (repo / "README.md").resolve()

    log = d / "tilde.args"
    stub = repos.write(
        d / "home/bin/nvim",
        f'#!/bin/sh\nprintf "%s\\n" "$@" > "{log}"\nfor last; do :; done\nprintf "edited by tilde\\n" >> "$last"\n',
    )
    stub.chmod(0o755)
    repos.write(d / "config/tuicr/config.toml", 'editor = "~/bin/nvim"\n')
    tui = s.start("-w", cwd=repo, keep=True)
    tui.wait_for("unstaged line").keys("Escape").cursor_on("unstaged line")
    tui.keys("e")
    tui.wait_for("edited by tilde")
    args = log.read_text().splitlines()
    assert len(args) == 2 and args[0] == "+5" and Path(args[1]).resolve() == readme, f"tilde editor got: {args}"
    tui.quit()
