#!/usr/bin/env python3
# Covers PR 2, s01-004: e hands known windowed editors the cursor line.
from e2e import Scenario, repos, scenario, wait_file


@scenario
def main(s: Scenario) -> None:
    repo = repos.git_repo(s.dir / "repo")
    args = s.dir / "editor.args"
    editor = repos.write(
        s.dir / "zed",
        f'#!/bin/sh\nprintf "%s\\n" "$@" > "{args}.tmp"\nmv "{args}.tmp" "{args}"\n',
    )
    editor.chmod(0o755)
    tui = s.start("-w", cwd=repo, env={"EDITOR": str(editor)})
    tui.wait_for("unstaged line").keys("Escape").cursor_on("unstaged line").keys("e")
    wait_file(args)
    assert args.read_text().splitlines() == [f"{repo.resolve()}/README.md:5"], (
        f"zed did not open at line 5: {args.read_text()}"
    )
    tui.quit()
