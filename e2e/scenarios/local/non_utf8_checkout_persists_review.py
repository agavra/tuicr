#!/usr/bin/env python3
# Covers PR 2, s01-007: save, list, and reopen a repository under a non-UTF-8 path.
import errno
import json
import os
import sys

from e2e import TUICR_BIN, Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    s.dir.mkdir(parents=True, exist_ok=True)
    parent = s.dir / os.fsdecode(b"parent-\xff")
    try:
        parent.mkdir()
    except OSError as exc:
        if sys.platform == "darwin" and exc.errno in (errno.EILSEQ, errno.EINVAL):
            print("note: this macOS filesystem rejects non-UTF-8 paths")
            return
        raise

    repo = repos.git_repo(parent / "repo")
    # tmux's command interface expects Unicode. Decode the real path inside the pane.
    argv = [
        sys.executable,
        "-c",
        "import os, sys; os.chdir(bytes.fromhex(sys.argv[1])); os.execv(sys.argv[2], sys.argv[2:])",
        os.fsencode(repo).hex(),
        TUICR_BIN,
        "--no-update-check",
        "-w",
    ]
    tui = s.start_cmd(argv).wait_for("unstaged line")
    tui.cursor_on("unstaged line").comment("saved under a byte path").quit()
    sessions = json.loads(s.cli("review", "list", "--repo", repo, cwd=repo))
    assert len(sessions) == 1 and sessions[0]["comment_count"] == 1, f"could not find the saved review: {sessions}"
    tui = s.start_cmd(argv, keep=True).wait_for("saved under a byte path")
    tui.quit()
