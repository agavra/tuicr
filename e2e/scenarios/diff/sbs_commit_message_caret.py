#!/usr/bin/env python3
# Covers tuicr-audit-v031 f033: in side-by-side, the cursor on a commit-message line keeps its `▶` in the left slot.
# Commit-message lines are full-width prose with only a new-side line number, so the new-side caret overlay used to
# blank the left caret and stamp `▶` into the middle of the message text.
from e2e import Scenario, repos, scenario

BODY = "CARETPROBE " + "the quick brown fox jumps over the lazy dog " * 4


@scenario
def main(s: Scenario) -> None:
    repo = repos.empty_repo(s.dir / "repo")
    repos.write(repo / "a.txt", "one\n")
    repos.git(repo, "add", "-A")
    repos.git(repo, "commit", "-qm", "initial")
    repos.write(repo / "a.txt", "one\ntwo\n")
    repos.git(repo, "commit", "-qam", f"feat: probe\n\n{BODY.strip()}")

    repos.write(s.dir / "config" / "tuicr" / "config.toml", 'diff_view = "side-by-side"\n')
    tui = s.start("-r", "HEAD", cwd=repo, keep=True)
    tui.wait_for(r"Commit Message \([0-9a-f]+\)").keys("Escape")
    tui.cursor_on("CARETPROBE")
    row = tui.cursor_row()
    assert row.count("▶") == 1, f"the commit-message cursor row carries more than one caret:\n{row}"
    head, _, prose = row.partition("CARETPROBE")
    assert "▶" in head, f"the caret left the slot before the commit message:\n{row}"
    assert "▶" not in prose, f"a caret was stamped into the commit-message prose:\n{row}"
    tui.quit()
