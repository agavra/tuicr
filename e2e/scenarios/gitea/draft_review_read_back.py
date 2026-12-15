#!/usr/bin/env python3
# Gitea drafts read-back: the PENDING review created by `:submit draft` is read back (its summary body),
# so the post-submit prune does not delete the local review-level comment. Before: the PENDING summary was filtered out.
from e2e import Scenario, scenario


@scenario
def main(s: Scenario) -> None:
    tui = s.forge_open("https://gitea.example.com/octo/demo.git")
    tui.keys(";c").wait_for("ctrl-s save").keys("gt overall draft").settle().keys("Enter")
    tui.wait_for("Review comment added")
    tui.cmd("submit draft").wait_for("Push pending|Submit review to").keys("y")
    tui.wait_for(r"Pushed pending Gitea/Forgejo review", 15)
    tui.forge_expect(r'pulls/1/reviews"\], "stdin": \{.*gt overall draft')  # else: no review POST
    # the PENDING review is read back and listed in the PR description panel (not pruned/hidden)
    tui.wait_for("gitea/forgejo @me pending")  # else: pending review summary not read back
    # the body shown is the read-back's (inside the pending-review box), not only the local comment
    lines = tui.screen().splitlines()
    at = next(i for i, ln in enumerate(lines) if "gitea/forgejo @me pending" in ln)
    assert any("gt overall draft" in ln for ln in lines[at + 1 : at + 3]), "\n".join(lines[at : at + 3])
    tui.quit()
