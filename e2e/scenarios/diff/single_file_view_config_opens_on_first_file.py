#!/usr/bin/env python3
# Covers #1087 / #1088: with `single_file_view = true`, `tuicr pr` opens on the first file even when the PR has a long
# wrapping description above the files. The first screen showing the review has the first file's first hunk at the top,
# the cursor on it, and the file named in the diff title (or the header when the diff is the sole pane), never the
# stale "PR Description" / "Overview".
import time

from e2e import Failure, Scenario, Tui, grep, repos, scenario

FIRST_HUNK = r"@@ -1,2 \+1,3 @@"  # first hunk of README.md, the first file in the PR diff
DIFF_TITLE = r"┌ README\.md "
HEADER_TITLE = r"^\s*tuicr\s+README\.md\s"
READY = r"PR Mode · octo/demo#1"
CONFIG = "single_file_view = true\n"


def first_review_screen(tui: Tui, timeout: float = 20) -> str:
    """The first complete screen showing the loaded review (polled every 20 ms, no settle in between, so a stale
    first frame fixed by a later redraw still fails)."""
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        scr = tui.screen()
        if grep(READY, scr) and grep(r"^\s*NORMAL\b", scr):  # the status row is the last one drawn
            return scr
        time.sleep(0.02)
    raise Failure(f"no review screen within {timeout:g}s", tui.screen())


@scenario
def main(s: Scenario) -> None:
    repo = repos.pr_repo(s.dir / "repo", origin="https://github.com/octo/demo.git")
    repos.write(s.dir / "config" / "tuicr" / "config.toml", CONFIG)
    tui = s.start(
        "pr", "1", cwd=repo, env={"E2E_VARIANT": "long_pr_body_commits"}, keep=True
    )  # no wait: first frame is the point
    scr = first_review_screen(tui)
    assert grep(FIRST_HUNK, scr), f"first frame does not show the first file at the top:\n{scr}"
    assert grep(r"▶\s+" + FIRST_HUNK, scr), f"first frame cursor is not on the first file's first hunk:\n{scr}"
    assert grep(DIFF_TITLE, scr), f"first frame's diff title is not the first file:\n{scr}"
    assert not grep(r"PR Description", scr), f"first frame has a stale PR Description title:\n{scr}"
    tui.settle().reject(r"PR Description")
    tui.quit()

    # With the file list and commit selector hidden the diff is the sole pane,
    # so its title lives in the top header; the first frame must name the file
    # there too, not the stale overview.
    repos.write(
        s.path_of("sole") / "config" / "tuicr" / "config.toml",
        CONFIG + "show_file_list = false\nshow_commits = false\n",
    )
    sole = s.start("pr", "1", cwd=repo, env={"E2E_VARIANT": "long_pr_body_commits"}, keep=True, name="sole")
    scr = first_review_screen(sole)
    assert grep(FIRST_HUNK, scr), f"sole-pane first frame does not show the first file at the top:\n{scr}"
    assert grep(r"▶\s+" + FIRST_HUNK, scr), (
        f"sole-pane first frame cursor is not on the first file's first hunk:\n{scr}"
    )
    assert grep(HEADER_TITLE, scr), f"sole-pane first frame header does not name the first file:\n{scr}"
    assert not grep(r"^\s*tuicr\s+Overview\s", scr), f"sole-pane first frame header shows a stale Overview:\n{scr}"
    sole.settle().reject(r"^\s*tuicr\s+Overview\s")
    sole.quit()
