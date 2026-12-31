#!/usr/bin/env python3
# Covers PR 4 review: GitLab refuses right-side context coordinates from a different subset parent.
import json

from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo = repos.pr_repo(s.dir / "repo", origin="https://gitlab.com/octo/demo.git")
    base = repos.git(repo, "rev-parse", "HEAD")
    repos.write(repo / "README.md", "Earlier addition\n# demo\nold line\n")
    repos.git(repo, "commit", "-qam", "First PR commit")
    parent = repos.git(repo, "rev-parse", "HEAD")
    repos.write(repo / "README.md", "Earlier addition\n# demo\nchanged in selected commit\n")
    repos.git(repo, "commit", "-qam", "Change last line")
    head = repos.git(repo, "rev-parse", "HEAD")
    tui = s.start("pr", "1", cwd=repo, env={"E2E_GL_SUBSET_COMMITS": json.dumps([base, parent, head])})
    tui.wait_for("First PR commit").keys("(").wait_for(rf"Commit Message \({head[:7]}\)")
    tui.wait_for("changed in selected commit").keys("}").cursor_on("# demo")
    tui.comment("right-side context comment")
    tui.cmd("submit comment").wait_for("Submit review to GitLab").keys("y")
    tui.wait_for("Submitted GitLab review|no merge request diff version")
    tui.check(
        "no merge request diff version", "GitLab should reject context coordinates from a different subset parent"
    )
    assert not tui.forge_posts("glab"), "invalid context coordinates should be rejected before POST"
    tui.quit()
