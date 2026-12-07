#!/usr/bin/env python3
# GitHub refuses the diff of a PR above 300 files or 20,000 lines (HTTP 406), and caps the file list at 3,000 files.
# When the checkout holds the PR's base and head, `tuicr pr` must diff them locally and show the PR anyway.
from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo = repos.pr_repo(s.dir / "repo")
    base = repos.git(repo, "rev-parse", "HEAD")
    repos.write(repo / "README.md", "# demo\nnew line\nsecond line\n")
    repos.write(repo / "src/greet.rs", 'pub fn greet() {\n    println!("hello from the local checkout");\n}\n')
    repos.git(repo, "add", "-A")
    repos.git(repo, "commit", "-qm", "Add greeting")
    head = repos.git(repo, "rev-parse", "HEAD")
    repos.git(repo, "checkout", "-q", base)
    env = {"E2E_BASE_OID": base, "E2E_HEAD_OID": head, "E2E_DIFF_TOO_LARGE": "1"}
    tui = s.start("pr", "1", cwd=repo, env=env)
    # the PR did not open from the local checkout after GitHub refused the diff
    tui.wait_for("hello from the local checkout")
    tui.forge_reject('"pr", "diff"')
    tui.keys(":q", "Enter")
    tui.wait_exit()
