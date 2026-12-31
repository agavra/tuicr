#!/usr/bin/env python3
# Covers #1077 and the base `-p PATH` filter:
# - `-p README.md` reviews only that file of the working tree (staged and untracked files elsewhere left out).
# - `-p .` and `-p ./src` normalize relative pathspecs against repo-relative display paths.
from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo = repos.git_repo(s.dir / "repo")

    # exact file: a single file, no tree pane; staged and untracked files elsewhere are excluded.
    tui = s.start("-p", "README.md", cwd=repo, name=f"{s.name}_file")
    tui.wait_for(r"README\.md \[M\]").expect("unstaged line")
    tui.reject(r"staged\.txt|untracked\.txt")
    tui.quit()

    # add a src/main.rs edit used by the dot-prefix cases below.
    repos.write(repo / "src" / "main.rs", 'fn main() { println!("edited"); }\n')

    tui = s.start("-p", ".", cwd=repo, name=f"{s.name}_dot")
    tui.wait_for(r"README\.md \[M\]")
    tui.wait_for(r"staged\.txt")
    tui.quit()

    tui = s.start("-p", "./src", cwd=repo, name=f"{s.name}_dot_src")
    tui.wait_for(r"src/main\.rs \[M\]")
    tui.reject(r"README\.md")
    tui.quit()
