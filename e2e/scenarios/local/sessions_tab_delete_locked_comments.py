#!/usr/bin/env python3
# Sessions tab: deleting the open review drops forge-locked comments too, so they are neither shown nor written back.
import json

from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo = repos.git_repo(s.dir / "repo")
    # Leave only the unstaged change, so the next start loads this same review.
    repos.git(repo, "reset", "-q")
    tui = s.start("-w", cwd=repo)
    tui.wait_for("unstaged line").cursor_on("unstaged line")
    tui.comment("locked note")
    tui.quit()

    # Mark the saved comment as forge-locked, as a PR submit leaves it.
    path = s.session_files()[0]
    saved = json.loads(path.read_text())
    for file in saved["files"].values():
        for comments in file.get("line_comments", {}).values():
            for comment in comments:
                if comment["content"] == "locked note":
                    comment["lifecycle_state"] = "submitted"
    assert "submitted" in json.dumps(saved), saved
    path.write_text(json.dumps(saved))

    tui = s.start("-w", cwd=repo, keep=True)
    tui.wait_for("unstaged line")
    tui.cmd("sessions").wait_for("1 comments")
    tui.keys("d", "d").wait_for(r"Delete this saved review\?")
    tui.keys("y").wait_gone("1 comments")
    assert not s.session_has("locked note", allow_missing=True), "dd left the session this TUI has open"
    # Back in the review the deleted locked comment is gone; saving must not write it back.
    tui.keys("Escape").wait_for("unstaged line").reject("locked note")
    tui.save()
    assert not s.session_has("locked note", allow_missing=True), "saving brought the deleted locked comment back"
    assert s.session_comments() == [], f"saved comments: {s.session_comments()}"
    tui.quit()
