#!/usr/bin/env python3
# Covers audit finding s02-002: while the diff of a newly selected commit is still loading, the previous diff stays on
# screen, so `:submit` must refuse instead of anchoring comments from the old diff to the new commit.
from e2e import Scenario, pr_comment, scenario


@scenario
def main(s: Scenario) -> None:
    d = s.dir
    d.mkdir(parents=True, exist_ok=True)
    variant, hold = d / "variant", d / "hold"
    variant.write_text("threads_and_commits\n")
    hold.mkdir()
    tui = s.pr_open(env={"E2E_VARIANT_FILE": str(variant), "E2E_HOLD_DIR": str(hold)})
    pr_comment(tui, "anchored in the whole PR diff")
    # draft_pr has no per-commit answers, so the fake serves (and holds) its PR-wide patch for the range.
    variant.write_text("draft_pr\n")
    (hold / "gate").touch()
    tui.keys(";k").keys("j", "Enter")  # select bbbbbbb
    tui.wait_forge_log('"note": "HELD', count=1, notes=True).wait_for("Loading range diff")
    tui.expect("hello from the PR")  # still the whole PR's diff
    tui.cmd("submit comment").wait_for("Submit review to GitHub|still loading")
    tui.check("still loading", "submit mapped the old diff's comments onto the newly selected commit")
    assert not tui.posts(), "a review was posted while the selected commit's diff was loading"
    # Once the selected diff is on screen the submit goes ahead, against that commit.
    (hold / "gate").unlink()
    (hold / "release").touch()
    tui.wait_for(r"Commit Message \(bbbbbbb\)")
    tui.cmd("submit comment").wait_for("Submit review to GitHub").expect("Inline: 1").keys("y")
    tui.wait_for("Submitted GitHub review #1001")
    posts = tui.posts()
    assert len(posts) == 1, f"expected exactly one review POST: {posts}"
    assert posts[0]["payload"]["commit_id"] == "b" * 40, posts[0]["payload"]
    tui.quit()
