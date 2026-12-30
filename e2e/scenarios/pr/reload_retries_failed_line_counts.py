#!/usr/bin/env python3
# win-line-counts: a same-head reload retries a failed EOF line-count request.
from e2e.core import E2E_DIR

from e2e import Scenario, scenario


@scenario
def main(s: Scenario) -> None:
    failure = s.dir / "blob-failure"
    failure.parent.mkdir(parents=True)
    failure.touch()
    texts = E2E_DIR / "data/github/trailing_context/contents"
    tui = s.pr_open(env={"E2E_GH_BLOB_FAILURE_FILE": str(failure), "E2E_GH_BLOB_TEXTS": str(texts)})
    tui.wait_forge_log("injected failure: blob line counts", notes=True)
    tui.wait_for("new line").settle().reject(r"expand \(2 lines\)")
    failure.unlink()

    tui.cmd("e").wait_for("Reloaded PR")
    tui.wait_for(r"expand \(2 lines\)")
    assert tui.forge_count(r"object\(expression") == 2, "same-head reload must retry the failed blob batch"
    tui.quit()
