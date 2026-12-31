#!/usr/bin/env python3
# Covers PR 4 (s06-032): a legacy Gerrit link opens its instance and is rejected from an unrelated checkout.
from e2e.forge import gerrit_serve

from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo, url = gerrit_serve(s, "root", host="127.0.0.1", project="actual/project")
    tui = s.start("pr", f"{url}/#/c/1", cwd=repo, env={"GERRIT_URL": url})
    tui.wait_for(r"a\.txt")
    tui.save()
    stored = s.session()["pr_session_key"]["repository"]
    assert (stored["owner"], stored["name"]) == ("actual", "project"), "legacy URL should use Gerrit's actual project"
    tui.quit()

    other = repos.pr_repo(s.dir / "other")
    result = s.cli_result("--no-update-check", "pr", f"{url}/#/c/1", cwd=other, env={"GERRIT_URL": url})
    assert result.rc != 0 and "matching Gerrit checkout" in result.out, (
        f"legacy Gerrit URL should require a matching Gerrit checkout: {result.out}"
    )
