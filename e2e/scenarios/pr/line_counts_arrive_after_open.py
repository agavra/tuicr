#!/usr/bin/env python3
# win-line-counts: a stalled blob read must leave the PR interactive, and a
# same-head reload must reuse the completed counts.
from e2e.core import E2E_DIR

from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    hold = s.dir / "hold"
    hold.mkdir(parents=True, exist_ok=True)
    (hold / "blob-gate").touch()
    repo = repos.pr_repo(s.dir / "repo")
    texts = E2E_DIR / "data/github/trailing_context/contents"
    tui = s.start("pr", "1", cwd=repo, env={"E2E_HOLD_DIR": str(hold), "E2E_GH_BLOB_TEXTS": str(texts)})
    tui.wait_forge_log("HELD blob line counts", notes=True)
    try:
        tui.wait_for("PR Description", 3)  # PR opens while its blob read is held
        tui.reject(r"expand \(2 lines\)")
        tui.cmd("diff").wait_for("side-by-side", 3)
    finally:
        (hold / "release").touch()
    tui.wait_forge_log("RELEASED blob line counts", notes=True)
    tui.wait_for(r"expand \(2 lines\)")
    tui.cmd("e").wait_for("Reloaded PR", 10)
    assert tui.forge_count(r"object\(expression") == 1, "same-head reload repeated the blob batch"
    tui.forge_reject(r":src/greet\.rs|/contents/src/greet\.rs")
    tui.quit()
