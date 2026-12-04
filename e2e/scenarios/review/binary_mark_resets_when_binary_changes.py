#!/usr/bin/env python3
# A reviewed mark on a binary file must reset when the binary changes, as it does for text files.
# Baseline gave every diff without hunks the same content hash, so the mark survived any change.
from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    r = repos.empty_repo(s.dir / "repo")
    repos.write(r / "data.bin", "\0one\n")
    repos.git(r, "add", "-A")
    repos.git(r, "commit", "-qm", "base")
    repos.git(r, "branch", "base")
    repos.write(r / "data.bin", "\0two\n")
    repos.git(r, "commit", "-qam", "change data")
    repos.write(r / "notes.txt", "n1\n")
    repos.git(r, "add", "-A")
    repos.git(r, "commit", "-qm", "add notes")

    tui = s.start("-r", "base..HEAD", cwd=r)
    tui.wait_for("Files · 0/2").keys("Escape")
    tui.cursor_on(r"═══ data\.bin").keys("r").wait_for("Files · 1/2")

    repos.write(r / "data.bin", "\0three\n")
    repos.git(r, "commit", "-qam", "change data again")

    tui.cmd("e").wait_for("new commits")
    tui.wait_for("Files · 0/2")  # the mark survives the binary change otherwise
    tui.quit()
