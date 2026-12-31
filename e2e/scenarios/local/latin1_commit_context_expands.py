#!/usr/bin/env python3
# Covers slop audit s07-006: a commit touching a Latin-1 file opened, but expanding its hidden lines failed with
# "Review session corrupted: Invalid UTF-8 in file". The lines must be revealed, undecodable bytes replaced.
from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo = repos.empty_repo(s.dir / "repo")
    rows = [f"row {i}".encode() for i in range(1, 41)]
    rows[9] = b"caf\xe9 row 10"
    repos.write(repo / "latin.txt", b"\n".join(rows) + b"\n")
    repos.git(repo, "add", "-A")
    repos.git(repo, "commit", "-qm", "base")
    rows[29] = b"row 30 CHANGED"
    repos.write(repo / "latin.txt", b"\n".join(rows) + b"\n")
    repos.git(repo, "commit", "-qam", "edit a latin-1 file")

    tui = s.start("-r", "HEAD", cwd=repo)
    tui.wait_for("row 30 CHANGED").keys("Escape").cursor_on("row 30 CHANGED")
    tui.cmd("10").wait_for("▶ +10 +caf. row 10|corrupted")
    tui.check("▶ +10 +caf\ufffd row 10", "the hidden line of the Latin-1 file was not revealed")
    tui.quit()
