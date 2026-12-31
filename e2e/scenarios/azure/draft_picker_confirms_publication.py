#!/usr/bin/env python3
# Covers PR 8: Azure's Draft picker warns before posting comments and reports immediate publication.
from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo = repos.pr_repo(s.dir / "repo", origin="https://dev.azure.com/octo/project/_git/demo")
    base = repos.git(repo, "rev-parse", "HEAD")
    repos.write(repo / "README.md", "# demo\nreview this line\n")
    repos.git(repo, "commit", "-qam", "feature")
    head = repos.git(repo, "rev-parse", "HEAD")
    hold = s.dir / "hold"
    hold.mkdir()
    (hold / "gate").touch()

    tui = s.start(
        "pr",
        "1",
        cwd=repo,
        env={"E2E_AZURE_BASE": base, "E2E_AZURE_HEAD": head, "E2E_HOLD_DIR": str(hold)},
    )
    tui.wait_for("review this line")
    tui.comment("Azure publication test", key=";c")
    mark = tui.forge_mark()
    tui.cmd("submit").wait_for("> Comment").keys("k").wait_for("> Draft").keys("Enter")
    tui.wait_for("This will publish your comments immediately|Pushing pending review")
    tui.check(
        "This will publish your comments immediately", "Azure Draft picker skips the immediate-publication warning"
    )
    assert not tui.mutations("az", since=mark), "Azure comments posted before confirmation"

    tui.keys("y").wait_for("Publishing comments…")
    tui.wait_forge_log("HELD Azure thread", notes=True, since=mark)
    posts = tui.mutations("az", since=mark)
    assert len(posts) == 1, posts
    assert posts[0]["body"]["status"] == "active", posts
    assert posts[0]["body"]["comments"][0]["content"] == "Azure publication test", posts
    (hold / "release").touch()
    tui.wait_for("Published Azure DevOps comments")
    tui.quit()
