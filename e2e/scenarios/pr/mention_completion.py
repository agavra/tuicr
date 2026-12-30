#!/usr/bin/env python3
# Covers #1073.
# `@` mention completion in a GitHub PR's comment box: `@` at a word start opens a popup of the PR's participants
# (author, requested reviewer, reviewer, commenter) at once, while the repository's mentionable users load once in
# the background; they join the popup (with display names) when they arrive. Typing filters by login, then by name;
# Tab inserts `@login `.
import shutil

from e2e import Scenario, scenario


@scenario
def main(s: Scenario) -> None:
    hold = s.dir / "hold"
    shutil.rmtree(hold, ignore_errors=True)
    hold.mkdir(parents=True)
    tui = s.pr_open("mention_completion", env={"E2E_HOLD_DIR": str(hold)})
    (hold / "gate").touch()  # after the open: the gate also parks the PR's file and commit calls
    tui.keys("}").cursor_on("1[╭ ]▌ pub fn greet")
    tui.keys("c").type("thanks @")
    # participants show while the users fetch is parked on the forge: typing never waits for the network
    tui.wait_for("@alice").wait_for("@bob").wait_for("@carol").wait_for("@dave")
    tui.wait_forge_log('"note": "HELD mentionable_users', notes=True)  # else: `@` never fetched repository users
    tui.check("@bob", "participants vanished while the users fetch is in flight").reject("@erin")
    (hold / "release").touch()
    tui.wait_for(r"@erin +Erin Example").wait_for(r"@alice +Alice Liddell")  # repository users join, with names
    tui.type("ex").wait_gone("@alice")  # `ex` matches no login, only Erin's display name
    tui.wait_for("@erin").keys("Tab").wait_gone("Erin Example")
    tui.type("please @c").wait_for("@carol").keys("Escape").wait_gone("@carol")
    tui.wait_for("Enter:save")  # Esc closed the popup, not the comment box
    tui.keys("BSpace", "BSpace", "BSpace", "Enter")
    tui.save()
    assert s.session_comments() == ["thanks @erin please"], f"want the mention inserted: {s.session_comments()}"
    assert tui.forge_count("mentionableUsers") == 1, "repository users are fetched once per session"
    tui.quit()
