#!/usr/bin/env python3
# Covers explicit application of saved hunk and whole-file marks to a new review.
import json

from e2e import Scenario, because, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo = repos.empty_repo(s.dir / "repo")
    original = [f"context {i}\n" for i in range(85)]
    for name in ("hunks.txt", "whole.txt", "existing.txt"):
        repos.write(repo / name, "".join(original))
    repos.git(repo, "add", ".")
    repos.git(repo, "commit", "-qm", "base")
    base = repos.git(repo, "rev-parse", "HEAD")
    hunks = original.copy()
    hunks[10] = "explicit reviewed\n"
    hunks[40] = "will change again\n"
    whole = original.copy()
    whole[10] = "file reviewed first\n"
    whole[40] = "file reviewed second\n"
    repos.write(repo / "hunks.txt", "".join(hunks))
    repos.write(repo / "whole.txt", "".join(whole))
    repos.git(repo, "commit", "-qam", "source review")
    source_head = repos.git(repo, "rev-parse", "HEAD")

    tui = s.start("-r", f"{base}..{source_head}", cwd=repo)
    tui.wait_for("Files ·").keys("Escape")
    tui.cursor_on("explicit reviewed").comment("do not copy source question")
    tui.keys("g").settle().cursor_on("explicit reviewed").keys("R").wait_for(r"✓ @@")
    tui.cursor_on("file reviewed first").keys("r")
    tui.save().quit()
    source_path = s.session_files()[0]
    source_bytes = source_path.read_bytes()
    source = json.loads(source_bytes)
    assert len(source["files"]["hunks.txt"]["reviewed_hunks"]) == 1
    assert source["files"]["whole.txt"]["reviewed"], "source whole-file mark was not saved"

    hunks[40] = "new unreviewed edit\n"
    whole[70] = "new unreviewed hunk\n"
    repos.write(repo / "hunks.txt", "inserted before all hunks\n" + "".join(hunks))
    repos.write(repo / "whole.txt", "".join(whole))
    existing = original.copy()
    existing[10] = "destination reviewed\n"
    repos.write(repo / "existing.txt", "".join(existing))
    repos.git(repo, "commit", "-qam", "destination review")
    destination_head = repos.git(repo, "rev-parse", "HEAD")
    # Use full commit IDs so the range expression differs from the source's;
    # reusing a symbolic range would carry over state automatically at startup.
    tui = s.start("-r", f"{base}..{destination_head}", cwd=repo, keep=True)
    tui.wait_for("Files ·").keys("Escape")
    tui.cursor_on("destination reviewed").keys("r")
    tui.cursor_on("explicit reviewed").comment("keep destination comment")
    tui.save()
    destination_path = next(p for p in s.session_files() if p != source_path)
    before_apply = destination_path.read_bytes()
    tui.cmd("apply-review")
    with because(":apply-review must open a saved-review source picker"):
        tui.wait_for("Apply reviewed state")
    tui.keys("/").type("no-such-saved-review").wait_for("No source reviews match")
    tui.keys("Escape").wait_gone("No source reviews match")
    tui.keys("Escape").wait_for("^ NORMAL ")
    assert destination_path.read_bytes() == before_apply, "cancelling applied marks"
    tui.cmd("apply-review").wait_for("Apply reviewed state")
    tui.keys("Enter").wait_for("Applied reviewed state")
    tui.save()

    destination = json.loads(destination_path.read_text())
    assert len(destination["files"]["hunks.txt"]["reviewed_hunks"]) == 1, "shifted explicit hunk not imported"
    assert len(destination["files"]["whole.txt"]["reviewed_hunks"]) == 2, "whole-file coverage not imported"
    assert not destination["files"]["whole.txt"]["reviewed"], "new hunk was incorrectly file-reviewed"
    assert destination["files"]["existing.txt"]["reviewed"], "destination mark lost"
    assert destination["files"]["hunks.txt"]["line_comments"], "destination comment lost"
    assert "do not copy source question" not in destination_path.read_text(), "source comments were copied"
    assert destination["commit_range"][-1] == destination_head, "applying switched the range"
    assert source_path.read_bytes() == source_bytes, "applying changed the source review"
    tui.cursor_on("new unreviewed edit")
    tui.cursor_on("new unreviewed hunk")
    tui.cmd("apply-review").wait_for("Apply reviewed state").keys("Enter").wait_for("No matching reviewed changes")
    tui.quit()

    tui = s.start("-r", f"{base}..{destination_head}", cwd=repo, keep=True)
    tui.wait_for("Files ·").keys("Escape")
    persisted = json.loads(destination_path.read_text())
    assert persisted["files"]["whole.txt"]["reviewed_hunks"] == destination["files"]["whole.txt"]["reviewed_hunks"]
    tui.quit()
