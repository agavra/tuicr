#!/usr/bin/env python3
# Covers PR 4 (s06-030): Gerrit only suggests a fetch command for a validated patch-set ref.
import json

from e2e.forge import gerrit_serve

from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    _, url = gerrit_serve(s, "root")
    data = s.dir / "gerrit" / "change.json"
    change = json.loads(data.read_text())
    revision = change["revisions"][change["current_revision"]]
    revision["ref"] = "refs/heads/unrelated"
    data.write_text(json.dumps(change))
    repo = repos.pr_repo(s.dir / "checkout", origin="ssh://gerrit.example.test:29418/proj")
    result = s.cli_result("--no-update-check", "pr", "1", cwd=repo, env={"GERRIT_URL": url})
    assert result.rc != 0 and "Could not find" in result.out, result.out
    assert "git fetch" not in result.out, "Gerrit suggested a fetch command for an invalid patch-set ref"
