#!/usr/bin/env python3
# `e` opens mitos (`ms`) at the cursor's line with the `path:line` syntax.
from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    d = s.dir
    repo = repos.git_repo(d / "repo")
    readme = (repo / "README.md").resolve()

    log = d / "ed/ms.args"
    stub = repos.write(
        d / "ed/ms",
        f'#!/bin/sh\nprintf "%s\\n" "$*" > "{log}"\n'
        'for last; do :; done\nf=${last%:*}\nprintf "edited by ms\\n" >> "$f"\n',
    )
    stub.chmod(0o755)

    tui = s.start("-w", cwd=repo, env={"EDITOR": str(stub)}, keep=True)
    tui.wait_for("unstaged line").keys("Escape").cursor_on("unstaged line")
    tui.keys("e")
    tui.wait_for("edited by ms")
    args = log.read_text().splitlines()
    assert args == [f"{readme}:5"], f"ms got: {args}"
    tui.quit()
