#!/usr/bin/env python3
# Covers recovery of legacy whole-file hunk coverage when applying a saved review.
import json

from e2e import Scenario, because, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo = repos.empty_repo(s.dir / "repo")
    lines = [f"line {i}\n" for i in range(70)]
    repos.write(repo / "a.txt", "".join(lines))
    repos.git(repo, "add", ".")
    repos.git(repo, "commit", "-qm", "base")
    base = repos.git(repo, "rev-parse", "HEAD")
    lines[10] = "reviewed in legacy source\n"
    repos.write(repo / "a.txt", "".join(lines))
    repos.git(repo, "commit", "-qam", "old review")
    old = repos.git(repo, "rev-parse", "HEAD")
    tui = s.start("-r", f"{base}..{old}", cwd=repo)
    tui.wait_for("Files ·").keys("Escape")
    tui.cursor_on("reviewed in legacy source").keys("r")
    tui.save().quit()
    source_path = s.session_files()[0]
    source = json.loads(source_path.read_text())
    # Emulate a legacy review, saved before whole-file marks recorded hunk coverage.
    for review in source["files"].values():
        review.pop("reviewed_diff_hunks", None)
    source_path.write_text(json.dumps(source))
    source_bytes = source_path.read_bytes()

    lines[50] = "new hunk stays open\n"
    repos.write(repo / "a.txt", "".join(lines))
    repos.git(repo, "commit", "-qam", "new review")
    new = repos.git(repo, "rev-parse", "HEAD")
    tui = s.start("-r", f"{base}..{new}", cwd=repo, keep=True)
    tui.wait_for("Files ·").keys("Escape")
    tui.cmd("apply-review")
    with because(":apply-review must allow selecting a legacy saved review"):
        tui.wait_for("Apply reviewed state")
    tui.keys("Enter").wait_for("Applied reviewed state")
    destination_path = next(p for p in s.session_files() if p != source_path)
    destination = json.loads(destination_path.read_text())
    assert len(destination["files"]["a.txt"]["reviewed_hunks"]) == 1, "legacy whole-file coverage not recovered"
    assert not destination["files"]["a.txt"]["reviewed"], "legacy import hid the new hunk"
    assert source_path.read_bytes() == source_bytes, "legacy reconstruction rewrote the source"
    tui.cursor_on("new hunk stays open")

    # The same old mark becomes unverifiable if its commits are unavailable.
    source["commit_range"] = ["0" * len(old)]
    source_path.write_text(json.dumps(source))
    unavailable_bytes = source_path.read_bytes()
    tui.cmd("apply-review").wait_for("Apply reviewed state").keys("Enter")
    tui.wait_for("file marks lack verifiable hunk coverage")
    assert source_path.read_bytes() == unavailable_bytes, "failed recovery changed the source"
    after = json.loads(destination_path.read_text())
    assert after["files"]["a.txt"]["reviewed_hunks"] == destination["files"]["a.txt"]["reviewed_hunks"], (
        "unverified coverage changed destination marks"
    )
    tui.quit()
