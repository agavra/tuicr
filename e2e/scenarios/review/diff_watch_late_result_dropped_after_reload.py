#!/usr/bin/env python3
# Covers audit finding s02-003: a watch tick that read the files before a manual `:e` but answers after it must be
# dropped. Its older content used to replace what `:e` had just shown.
from e2e.core import GIT

from e2e import Scenario, repos, scenario, wait_cmd

# `git` for tuicr. The watcher reads a changed diff twice (a probe, then the real fetch). Hold both reads that saw
# "edit two" after git ran, until <dir>/release1 and <dir>/release2 exist; every other call passes straight through.
# The captured outputs stay in the scenario's scratch directory.
HOLDING_GIT = """#!/bin/sh
out="{dir}/out.$$"
"{git}" "$@" > "$out"; rc=$?
if grep -aq "edit two" "$out"; then
  for n in 1 2; do
    if mkdir "{dir}/held$n" 2>/dev/null; then
      tries=0
      while [ ! -e "{dir}/release$n" ] && [ $tries -lt 600 ]; do sleep 0.05; tries=$((tries + 1)); done
      break
    fi
  done
fi
cat "$out"
exit $rc
"""


@scenario
def main(s: Scenario) -> None:
    repo = repos.empty_repo(s.dir / "repo")
    repos.write(repo / "f.txt", "base\n")
    repos.git(repo, "add", "-A")
    repos.git(repo, "commit", "-qm", "base")
    repos.write(repo / "f.txt", "edit one\n")
    hold = s.dir / "hold"
    repos.write(hold / "bin" / "git", HOLDING_GIT.format(dir=hold, git=GIT)).chmod(0o755)
    s.pre_path.insert(0, str(hold / "bin"))
    repos.write(s.dir / "config/tuicr/config.toml", 'backend = "cli"\ndiff_watch_interval_ms = 2000\n')
    tui = s.start("-w", cwd=repo, keep=True)
    tui.wait_for("edit one")

    repos.write(repo / "f.txt", "edit two\n")
    wait_cmd(10, (hold / "held1").exists)
    (hold / "release1").touch()
    wait_cmd(10, (hold / "held2").exists)  # the watcher now holds "edit two" as its result
    repos.write(repo / "f.txt", "edit three\n")
    tui.cmd("e").wait_for("edit three")
    (hold / "release2").touch()
    tui.reject("edit two", window=1.5)  # else: the older watch result replaced the reload
    tui.expect("edit three").quit()
