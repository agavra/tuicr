#!/usr/bin/env python3
# Covers PR 4 (s06-033): a missing Gerrit revision ref does not hide current discussions.
import json

from e2e.forge import gerrit_serve

from e2e import Scenario, scenario


@scenario
def main(s: Scenario) -> None:
    repo, url = gerrit_serve(s, "threads", change=7)
    data = s.dir / "gerrit" / "change.json"
    change = json.loads(data.read_text())
    del change["revisions"][change["current_revision"]]["ref"]
    data.write_text(json.dumps(change))
    tui = s.start("pr", "7", cwd=repo, env={"GERRIT_URL": url})
    tui.wait_for(r"a\.txt").keys("}")
    tui.cmd("comments all").wait_for("SECOND-REOPEN")
    tui.cmd("comments unresolved").settle()
    tui.check("SECOND-REOPEN", "Gerrit hid an unresolved thread because the current patch set was unknown")
    tui.quit()
