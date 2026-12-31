#!/usr/bin/env python3
# Covers audit finding s02-007: `tuicr -A` (--all-files) started in a subdirectory still marks generated files from the
# repository-root `.gitattributes`, whose patterns are relative to the root and not to the launch directory.
from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo = repos.git_repo(s.dir / "repo")
    repos.write(repo / ".gitattributes", "src/lib.rs linguist-generated\n")

    # Control: started at the root the file is marked.
    tui = s.start("-A", cwd=repo)
    tui.wait_for("Files · 0/7 · 1 generated")
    tui.quit()

    tui = s.start("-A", cwd=repo / "src")
    tui.wait_for("Files · 0/2").settle()
    tui.check("Files · 0/2 · 1 generated", "root .gitattributes ignored when started in a subdirectory")
    tui.keys(";f").wait_for(r"═ lib\.rs.*\[generated\]").expect("fn main")  # whole-review view: header badge
    tui.reject(r"main\.rs.*\[generated\]|pub fn a")
    tui.quit()
