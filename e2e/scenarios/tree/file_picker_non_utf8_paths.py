#!/usr/bin/env python3
# Covers audit findings s02-008 and s10-001: two paths that differ only in bytes that are not UTF-8 look the same in the
# `<leader>p` picker, but picking the second row must open the second file. It used to open the first.
import subprocess

from e2e.core import GIT

from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo = repos.empty_repo(s.dir / "repo")
    repos.write(repo / "readme.txt", "base\n")
    repos.git(repo, "add", "-A")
    repos.git(repo, "commit", "-qm", "base")
    # Straight into the index: macOS file systems refuse such names, git objects do not.
    entries = b""
    for name, text in ((b"a\xfe.rs", "FIRST BODY\n"), (b"a\xff.rs", "SECOND BODY\n")):
        blob = repos.git(repo, "hash-object", "-w", str(repos.write(s.dir / "blob", text)))
        entries += b"100644 " + blob.encode() + b"\t" + name + b"\0"
    subprocess.run([GIT, "-C", str(repo), "update-index", "-z", "--index-info"], input=entries, check=True)
    repos.git(repo, "commit", "-qm", "two unprintable names")

    tui = s.start("-r", "HEAD~1..HEAD", cwd=repo)
    tui.wait_for("Files · 0/3").wait_for("FIRST BODY").keys("Escape")
    tui.keys(";f").wait_gone("SECOND BODY")  # single-file view: only the current file's body is shown
    # rows: the commit message, then the two files
    tui.keys(";p").wait_for(r"Go to File \(\d/\d\)").keys("j", "j", "Enter").wait_gone("Go to File")
    tui.wait_for("(FIRST|SECOND) BODY").settle()
    tui.check("SECOND BODY", "picking the second of two same-looking paths opened the first")
    tui.quit()
