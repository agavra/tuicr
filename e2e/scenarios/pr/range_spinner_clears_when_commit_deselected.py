#!/usr/bin/env python3
# Covers audit finding s04-002: deselecting the only selected commit while its range diff loads drops the late result.
# The "Loading range diff" spinner must go with it; it used to stay for the rest of the review.
from e2e import Scenario, scenario


@scenario
def main(s: Scenario) -> None:
    d = s.dir
    d.mkdir(parents=True, exist_ok=True)
    variant, hold = d / "variant", d / "hold"
    variant.write_text("threads_and_commits\n")
    hold.mkdir()
    tui = s.pr_open(env={"E2E_VARIANT_FILE": str(variant), "E2E_HOLD_DIR": str(hold)})
    # draft_pr has no per-commit answers, so the fake serves (and holds) its PR-wide patch for the range.
    variant.write_text("draft_pr\n")
    (hold / "gate").touch()
    tui.keys(";k").keys("j", "Enter")  # select only bbbbbbb
    tui.wait_forge_log('"note": "HELD', count=1, notes=True).wait_for("Loading range diff")
    tui.keys("Space").wait_for("▢.*bbbbbbb")  # and deselect it
    (hold / "release").touch()
    tui.wait_forge_log('"note": "RELEASED', count=1, notes=True)
    tui.wait_gone("Loading range diff")  # else: the spinner outlived the request it stood for
    tui.expect("hello from the PR").reject(r"Commit Message \(bbbbbbb\)")  # the late diff was dropped
    tui.quit()
