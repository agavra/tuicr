#!/usr/bin/env python3
# Covers PR 4 review: an empty page ends review pagination when the server counts hidden drafts.
from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo = repos.pr_repo(s.dir / "repo", origin="https://gitea.example.com/octo/demo.git")
    env = {"E2E_GT_SHORT_REVIEW_PAGE": "1", "E2E_GT_HIDDEN_REVIEW": "1"}
    result = s.cli_result("--no-update-check", "pr", "1", cwd=repo, env=env)
    assert "tuicr-session: gt:octo/demo/pr/1" in result.out, f"Gitea should open despite hidden drafts: {result.out}"
    tui = s.start("pr", "1", name="reviews", cwd=repo, env=env).wait_for("review from page three")
    tui.forge_expect(r"reviews\?page=4")
    tui.quit()
