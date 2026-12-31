#!/usr/bin/env python3
# Covers atomic saved-review mark application on save failure.
import json

from e2e import Scenario, because, flows, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo = repos.empty_repo(s.dir / "repo")
    repos.write(repo / "a.txt", "old content\n")
    repos.git(repo, "add", ".")
    repos.git(repo, "commit", "-qm", "base")
    base = repos.git(repo, "rev-parse", "HEAD")
    repos.write(repo / "a.txt", "reviewed content\n")
    repos.git(repo, "commit", "-qam", "source")
    old = repos.git(repo, "rev-parse", "HEAD")
    tui = s.start("-r", f"{base}..{old}", cwd=repo)
    tui.wait_for("Files ·").keys("Escape")
    tui.cursor_on("reviewed content").keys("r")
    tui.save().quit()
    source_path = s.session_files()[0]
    source_bytes = source_path.read_bytes()

    repos.write(repo / "b.txt", "unreviewed content\n")
    repos.git(repo, "add", ".")
    repos.git(repo, "commit", "-qm", "destination")
    new = repos.git(repo, "rev-parse", "HEAD")
    tui = s.start("-r", f"{base}..{new}", cwd=repo, keep=True)
    tui.wait_for("Files · 0/2").keys("Escape")
    destination_path = next(p for p in s.session_files() if p != source_path)
    before = destination_path.read_bytes()
    tui.cmd("apply-review")
    with because(":apply-review must open a source picker before attempting a save"):
        tui.wait_for("Apply reviewed state")
    with flows.read_only_store(s):
        tui.keys("Enter").wait_for("Reviewed state not applied")
        assert destination_path.read_bytes() == before, "failed save wrote destination marks"
        assert source_path.read_bytes() == source_bytes, "failed save wrote the source"
    # The source remains selected so the user can retry after fixing storage.
    tui.keys("Enter").wait_for("Applied reviewed state")
    saved = json.loads(destination_path.read_text())
    assert saved["files"]["a.txt"]["reviewed"], "retry did not apply the file mark"
    assert not saved["files"]["b.txt"]["reviewed"], "retry marked a new file"
    assert source_path.read_bytes() == source_bytes
    tui.quit()
