#!/usr/bin/env python3
# Covers applying hunk marks after amending a stack's base and rebasing unchanged commits.
import json
import re

from e2e import Scenario, because, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo = repos.empty_repo(s.dir / "repo")
    lines = [f"context {i}\n" for i in range(100)]
    repos.write(repo / "stack.txt", "".join(lines))
    repos.git(repo, "add", ".")
    repos.git(repo, "commit", "-qm", "foundation")
    foundation = repos.git(repo, "rev-parse", "HEAD")
    commits = []
    for index, position in enumerate((10, 40, 70)):
        lines[position] = f"reviewed in stack commit {index}\n"
        repos.write(repo / "stack.txt", "".join(lines))
        repos.git(repo, "commit", "-qam", f"stack commit {index}")
        commits.append(repos.git(repo, "rev-parse", "HEAD"))
    old_base, old_middle, old_head = commits

    tui = s.start("-r", f"{foundation}..{old_head}", cwd=repo)
    tui.wait_for("Files ·").keys("Escape")
    # Mark a hunk in each individual commit, not just in the cumulative diff.
    tui.keys(")")
    for index, commit in enumerate(commits):
        tui.wait_for(re.escape(f"Commit Message ({commit[:7]}"))
        tui.cursor_on(f"reviewed in stack commit {index}").keys("R").wait_for(r"✓ @@")
        if index < len(commits) - 1:
            tui.keys("(")
    tui.save().quit()
    source_path = s.session_files()[0]
    source_bytes = source_path.read_bytes()
    source = json.loads(source_bytes)
    expected = set(source["files"]["stack.txt"]["reviewed_hunks"])
    assert len(expected) == 3, "the source must contain one reviewed hunk per stack commit"

    # Insert before every reviewed hunk in the base, outside the upper commits'
    # patch context, so rebasing shifts their line numbers without conflicts.
    repos.git(repo, "switch", "-qc", "amended-base", old_base)
    repos.write(repo / "stack.txt", "new base amendment\n" + (repo / "stack.txt").read_text())
    repos.git(repo, "commit", "--amend", "--no-edit", "-q", "-a")
    new_base = repos.git(repo, "rev-parse", "HEAD")
    repos.git(repo, "rebase", "--onto", new_base, old_base, "main")
    new_middle, new_head = repos.git(repo, "rev-list", "--reverse", f"{new_base}..HEAD").splitlines()
    assert new_base != old_base and new_middle != old_middle and new_head != old_head, (
        "amending the base must rewrite every commit ID"
    )
    unchanged = repos.git(repo, "range-diff", "--no-color", f"{old_base}..{old_head}", f"{new_base}..{new_head}")
    assert len(re.findall(r"^\d+: +[0-9a-f]+ = \d+: +[0-9a-f]+", unchanged, re.MULTILINE)) == 2, (
        f"the two upper patches must remain unchanged after the conflict-free rebase:\n{unchanged}"
    )

    # Full commit-ID ranges differ, so startup cannot carry over the old review.
    tui = s.start("-r", f"{foundation}..{new_head}", cwd=repo, keep=True)
    tui.wait_for("Files ·").keys("Escape")
    destination_path = next(p for p in s.session_files() if p != source_path)
    before = json.loads(destination_path.read_text())
    assert not before["files"]["stack.txt"]["reviewed_hunks"], "destination already had imported marks"
    tui.cmd("apply-review")
    with because("applying review marks after amending the stack base must offer the saved source"):
        tui.wait_for("Apply reviewed state")
    tui.keys("Enter").wait_for("Applied reviewed state: 0 file marks, 3 hunk marks")
    destination = json.loads(destination_path.read_text())
    review = destination["files"]["stack.txt"]
    assert set(review["reviewed_hunks"]) == expected, "rebasing lost or misapplied the saved hunk marks"
    assert not review["reviewed"], "imported marks must not hide the new base amendment"
    assert destination["commit_range"][-1] == new_head, "applying switched to the old stack"
    assert source_path.read_bytes() == source_bytes, "applying changed the source review"
    tui.cursor_on("new base amendment")

    # The amended base keeps the old hunk marked and the new hunk open.
    tui.keys(")").wait_for(re.escape(f"Commit Message ({new_base[:7]}")).wait_for(r"✓ @@")
    tui.cursor_on("new base amendment")
    tui.reject("reviewed in stack commit 0")
    for index, commit in enumerate((new_middle, new_head), start=1):
        tui.keys("(").wait_for(re.escape(f"Commit Message ({commit[:7]}")).wait_for(r"✓ @@")
        tui.reject(f"reviewed in stack commit {index}")
    tui.quit()

    tui = s.start("-r", f"{foundation}..{new_head}", cwd=repo, keep=True)
    tui.wait_for("Files ·").keys("Escape")
    persisted = json.loads(destination_path.read_text())
    assert set(persisted["files"]["stack.txt"]["reviewed_hunks"]) == expected, "reopen lost transferred marks"
    tui.cursor_on("new base amendment")
    tui.quit()
