#!/usr/bin/env python3
# Covers PR 4 review: GitLab can post on an added line when the selected parent is newer than the MR base.
import json

from e2e import Scenario, pr_comment, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo = repos.pr_repo(s.dir / "repo", origin="https://gitlab.com/octo/demo.git")
    base = repos.git(repo, "rev-parse", "HEAD")
    repos.write(repo / "README.md", "# demo\nfirst commit\n")
    repos.git(repo, "commit", "-qam", "First PR commit")
    parent = repos.git(repo, "rev-parse", "HEAD")
    repos.write(repo / "src/greet.rs", 'pub fn greet() {\n    println!("hello from the PR");\n}\n')
    repos.git(repo, "add", "src/greet.rs")
    repos.git(repo, "commit", "-qm", "Add greeting")
    head = repos.git(repo, "rev-parse", "HEAD")
    tui = s.start("pr", "1", cwd=repo, env={"E2E_GL_SUBSET_COMMITS": json.dumps([base, parent, head])})
    tui.wait_for("First PR commit").keys("(").wait_for(rf"Commit Message \({head[:7]}\)")
    pr_comment(tui, "right side of the selected commit")
    tui.cmd("submit comment").wait_for("Submit review to GitLab").keys("y")
    tui.wait_for("Submitted GitLab review|no merge request diff version")
    tui.check("Submitted GitLab review #73", "GitLab should submit a right-side comment from a strict subset")
    [post] = tui.forge_posts("glab")
    position = post["payload"]["position"]
    assert position["head_sha"] == head and position["base_sha"] == base and position["new_line"] == 1
    tui.quit()
