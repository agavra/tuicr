#!/usr/bin/env python3
# Editor config supports `{file}` and `{line}` templates, defaulting `{line}` to 1 when no line is focused.
import json
import shlex
from pathlib import Path

from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    d = s.dir
    repo = repos.git_repo(d / "repo")
    readme = (repo / "README.md").resolve()

    log = d / "ed/tuicr-editor.args"
    stub = repos.write(
        d / "ed/tuicr-editor",
        f'#!/bin/sh\nprintf "%s\\n" "$@" > "{log}"\n'
        'for last; do :; done\nprintf "edited by template $2\\n" >> "$last"\n',
    )
    stub.chmod(0o755)
    editor_cmd = f"{shlex.quote(str(stub))} --line {{line}} {{file}}"
    repos.write(d / "config/tuicr/config.toml", f"editor = {json.dumps(editor_cmd)}\n")

    tui = s.start("-w", cwd=repo, keep=True)
    tui.wait_for("unstaged line").keys("Escape").cursor_on("unstaged line")
    tui.keys("e")
    tui.wait_for("edited by template 5")
    args = log.read_text().splitlines()
    assert len(args) == 3 and args[:2] == ["--line", "5"] and Path(args[2]).resolve() == readme, (
        f"template editor on line 5 got: {args}"
    )

    # On a non-line row (expander) there is no focused line, so `{line}` defaults to 1.
    log.unlink()
    tui.keys("g").wait_for(r"▶ +\.\.\. ↑ expand")
    tui.keys("e")
    tui.wait_for("edited by template 1")
    args = log.read_text().splitlines()
    assert len(args) == 3 and args[:2] == ["--line", "1"] and Path(args[2]).resolve() == readme, (
        f"template editor without line got: {args}"
    )
    tui.quit()
