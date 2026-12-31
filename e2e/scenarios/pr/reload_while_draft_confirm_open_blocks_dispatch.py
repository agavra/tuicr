#!/usr/bin/env python3
# #1105: a same-head `:e` reload that lands merged while an `y`-confirmation is open must not let its `y` dispatch the
# stale action.
# - submit approve / submit request-changes / submit draft: confirmation closes with the read-only warning and no
#   review POST goes out.
# - :draft / :ready: prompt closes with the read-only warning and no `gh pr ready` call goes out.
from e2e.forge import reload_merged_under_confirm

from e2e import Scenario, pr_comment, scenario


@scenario
def main(s: Scenario) -> None:
    d = s.dir
    d.mkdir(parents=True, exist_ok=True)
    cases = [
        # (kind, name, initial_variant, status_barrier, command, prompt, warning)
        (
            "submit",
            "approve",
            "threads_and_commits",
            "Status: OPEN",
            "submit approve",
            r"Submit review to GitHub\?",
            "Cannot submit Approve: PR is merged",
        ),
        (
            "submit",
            "request-changes",
            "threads_and_commits",
            "Status: OPEN",
            "submit request-changes",
            r"Submit review to GitHub\?",
            "Cannot submit Request changes: PR is merged",
        ),
        (
            "submit",
            "draft",
            "threads_and_commits",
            "Status: OPEN",
            "submit draft",
            r"Push pending GitHub review\?",
            r"Cannot submit Draft \(pending review\): PR is merged",
        ),
        (
            "ready",
            "to-draft",
            "threads_and_commits",
            "Status: OPEN",
            "draft",
            r"Convert PR back to draft\?",
            "Cannot change draft state: PR is merged",
        ),
        (
            "ready",
            "to-ready",
            "draft_pr",
            "Status: OPEN · Draft",
            "ready",
            r"Mark PR ready for review\?",
            "Cannot change draft state: PR is merged",
        ),
    ]
    for kind, name, initial, status, command, prompt, warning in cases:
        variant, hold = d / f"{name}.variant", d / f"{name}.hold"
        variant.write_text(f"{initial}\n")
        hold.mkdir(exist_ok=True)
        tui = s.pr_open(env={"E2E_VARIANT_FILE": str(variant), "E2E_HOLD_DIR": str(hold)}, name=name)
        tui.wait_for(status)
        if kind == "submit":
            pr_comment(tui, f"{name} race note")
        mark = tui.forge_mark()
        reload_merged_under_confirm(tui, variant, hold, command, prompt)
        # The confirmation outlived the reload: y must refuse instead of dispatching.
        tui.keys("y").wait_for(warning).wait_gone(prompt)
        if kind == "submit":
            assert tui.posts(since=mark) == [], f"{command} on a merged PR posted: {tui.posts(since=mark)}"
        else:
            tui.forge_reject(r'"pr", "ready"', since=mark)
        tui.quit()
