#!/usr/bin/env python3
# `ZZ` reports a failed save and stays open, like `:wq`, instead of quitting and losing the unsaved mark: the mark is
# still shown and a later `:w` saves it. Covers #936 and #978.
from e2e import Scenario, flows, scenario


@scenario
def main(s: Scenario) -> None:
    tui = s.diff()
    with flows.read_only_store(s):
        tui.keys("r").wait_for("Reviewed mark not saved")
        tui.keys("ZZ")
        tui.wait_for("Save failed")
        assert tui.alive(), "ZZ quit after the failed save"
        tui.expect("Files · 1/8")  # the unsaved mark is still there
    assert not s.session_reviewed("README.md"), "the mark was saved although the store was read-only"
    # once the store is writable again, the kept mark is what gets saved
    tui.save()
    assert s.session_reviewed("README.md"), "the reviewed mark kept after the failed ZZ was not saved"
    tui.quit()
