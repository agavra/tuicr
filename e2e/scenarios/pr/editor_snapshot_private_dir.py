#!/usr/bin/env python3
# Covers the editor snapshot dir AND the snapshot cache dir name limit: `e` on a PR file the checkout lacks opens a
# read-only snapshot. It must live in a private (0700, user-owned) base directory named by the full head sha, not in a
# world-readable $TMPDIR/tuicr/snapshots/<repo>-pr<N>-<short>. With a 260-char owner the old
# `<slug>-pr1-<short>` dir exceeded NAME_MAX, so `e` failed to open the snapshot at all; using the long name here
# forces that path and still exercises the full private-snapshot checks inside `pr_editor_snapshot`.
from e2e.forge import pr_editor_snapshot

from e2e import Scenario, scenario


@scenario
def main(s: Scenario) -> None:
    pr_editor_snapshot(s, f"https://github.com/{'n' * 260}/demo.git")
