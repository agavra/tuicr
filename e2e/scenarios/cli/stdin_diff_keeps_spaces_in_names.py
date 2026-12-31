#!/usr/bin/env python3
# Covers slop audit s08-013: `--stdin` trimmed file names, so the review of `trail ` or of a rename to ` lead.txt` was
# stored under a name the file does not have.
import subprocess

from e2e import TUICR_BIN, Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo = repos.empty_repo(s.dir / "repo")
    repos.write(repo / "trail ", "old\n")
    repos.write(repo / "before.txt", "same\n")
    repos.git(repo, "add", "-A")
    repos.git(repo, "commit", "-qm", "base")
    repos.write(repo / "trail ", "new\n")
    repos.git(repo, "mv", "before.txt", " lead.txt")
    diff = subprocess.check_output(["git", "diff", "HEAD", "-M"], cwd=repo, text=True)
    assert "+++ b/trail \t\n" in diff and "rename to  lead.txt\n" in diff, f"precondition: git's own format\n{diff}"

    patch = repos.write(s.dir / "piped.diff", diff)
    tui = s.start_cmd(["sh", "-c", f"'{TUICR_BIN}' --no-update-check --stdin < '{patch}'"], cwd=repo)
    tui.wait_for("Files · 0/2")
    tui.save()
    names = sorted(s.session()["files"])
    assert names == [" lead.txt", "trail "], f"the session names other files: {names}"
    tui.quit()
