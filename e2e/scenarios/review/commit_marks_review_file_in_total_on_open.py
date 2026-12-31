#!/usr/bin/env python3
# PR #1030 review: a session saved with each commit's own mark but no whole-review mark (as #1028 left it) opens with
# the file reviewed in total, in the TUI and in `tuicr review list`. Baseline showed it partly reviewed (◩).
import json
from pathlib import Path

from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    r = repos.fresh(s.dir / "repo")
    repos.run(r, "git", "init", "-q", "-b", "main", str(r))
    repos.write(r / "a.txt", "one\n")
    repos.git(r, "add", "-A")
    repos.git(r, "commit", "-qm", "c1")
    repos.write(r / "a.txt", "one\ntwo\n")
    repos.git(r, "commit", "-qam", "c2")
    repos.write(r / "a.txt", "one\ntwo\nthree\n")
    repos.git(r, "commit", "-qam", "c3")
    tui = s.start("-r", "HEAD~2..HEAD", cwd=r)
    tui.wait_for("Files · 0/1").keys("Escape")
    tui.keys(")").wait_for(r"Commit Message \(").settle()  # c2 alone
    tui.cursor_on(r"═══ a\.txt").keys("r").wait_for("Files · 1/2")
    tui.keys("(").settle()  # c3 alone
    tui.cursor_on(r"═══ a\.txt").keys("r").wait_for("Files · 1/2")
    tui.save().quit()

    # Take the whole-review mark out, keeping each commit's own: a session saved before marks added up.
    [review] = json.loads(s.cli("review", "list", "--repo", r))
    session = Path(review["path"])
    data = json.loads(session.read_text())
    files = data["files"].values() if isinstance(data["files"], dict) else data["files"]
    [a] = [f for f in files if f["path"] == "a.txt"]
    a["reviewed"] = False
    a["reviewed_diffs"].remove(a["content_hash"])
    session.write_text(json.dumps(data))
    (session.parent.parent / "index.json").unlink()  # its cached counts predate the edit; rebuilt on the next read
    [review] = json.loads(s.cli("review", "list", "--repo", r))
    assert review["reviewed_count"] == 0, f"setup: the whole-review mark is still saved: {review}"

    tui = s.start("-r", "HEAD~2..HEAD", cwd=r, keep=True)
    tui.wait_for(r"M a\.txt").settle()
    tui.check(r"▣ M a\.txt", "a file reviewed in each commit does not open reviewed in total")
    tui.quit()
    [review] = json.loads(s.cli("review", "list", "--repo", r))
    assert review["reviewed_count"] == 1, f"review list counts a.txt unreviewed: {review}"
