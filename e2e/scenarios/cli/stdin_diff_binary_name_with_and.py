#!/usr/bin/env python3
# Covers slop audit s08-014: `--stdin` split Git's `Binary files a/X and b/X differ` line at the first " and b/", so the
# binary file `plan and b/note.bin` was reviewed as a rename of `plan` to a name that does not exist.
import subprocess

from e2e import TUICR_BIN, Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo = repos.empty_repo(s.dir / "repo")
    name = "plan and b/note.bin"
    repos.write(repo / name, b"\x00old")
    repos.git(repo, "add", "-A")
    repos.git(repo, "commit", "-qm", "base")
    repos.write(repo / name, b"\x00new")
    diff = subprocess.check_output(["git", "diff"], cwd=repo, text=True)
    assert f"Binary files a/{name} and b/{name} differ" in diff, f"precondition: git's own format\n{diff}"

    patch = repos.write(s.dir / "piped.diff", diff)
    tui = s.start_cmd(["sh", "-c", f"'{TUICR_BIN}' --no-update-check --stdin < '{patch}'"], cwd=repo)
    tui.wait_for("Files · 0/1")
    tui.save()
    names = list(s.session()["files"])
    assert names == [name], f"the session names another file: {names}"
    tui.quit()
