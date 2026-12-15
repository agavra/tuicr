#!/usr/bin/env python3
# Covers #1077: `-p .` and `-p ./src` normalize relative pathspecs against repo-relative display paths.
from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo = repos.git_repo(s.dir / "repo")
    repos.write(repo / "src" / "main.rs", 'fn main() { println!("edited"); }\n')

    tui = s.start("-p", ".", cwd=repo)
    tui.wait_for(r"README\.md \[M\]")
    tui.wait_for(r"staged\.txt")
    tui.quit()

    tui = s.start("-p", "./src", cwd=repo)
    tui.wait_for(r"src/main\.rs \[M\]")
    tui.reject(r"README\.md")
    tui.quit()
