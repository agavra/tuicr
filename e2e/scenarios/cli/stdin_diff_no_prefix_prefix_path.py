#!/usr/bin/env python3
# Covers #1079: `--stdin` keeps paths from `git diff --no-prefix` that start with a letter Git uses as a diff prefix.
import os
import subprocess
from pathlib import Path

from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo = repos.empty_repo(s.dir / "repo")
    repos.write(repo / "a" / "config.txt", "old\n")
    repos.write(repo / "a" / "rock and roll.txt", "old\n")
    repos.git(repo, "add", "-A")
    repos.git(repo, "commit", "-qm", "add files under a/")
    repos.write(repo / "a" / "config.txt", "new\n")
    repos.write(repo / "a" / "rock and roll.txt", "new\n")
    diff = subprocess.check_output(["git", "diff", "--no-prefix"], cwd=repo, text=True)
    assert "diff --git a/config.txt a/config.txt" in diff, diff
    assert "diff --git a/rock and roll.txt a/rock and roll.txt" in diff, diff

    tuicr_bin = os.environ.get(
        "TUICR_BIN",
        str(Path(__file__).resolve().parents[3] / "target/release/tuicr"),
    )
    tui = s.start_cmd(
        ["sh", "-c", 'printf \'%s\' "$TUICR_STDIN_DIFF" | "$1" --no-update-check --stdin', "_", tuicr_bin],
        cwd=repo,
        env={"TUICR_STDIN_DIFF": diff},
    )
    tui.wait_for(r"a/config\.txt \[M\]").wait_for(r"a/rock and roll\.txt \[M\]").wait_for(r"Files · 0/2")
    tui.quit()
