#!/usr/bin/env python3
# Covers s09-003: side-by-side commit-message rows are full-width prose rendered OUTSIDE sbs_meta, so
# `max_content_width` excluded them; the scroll_x cap could stay 0 even when the message was wider than the pane,
# and `l` could not pan the message horizontally.
from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo = repos.empty_repo(s.dir / "repo")
    repos.write(repo / "a.txt", "one\n")
    repos.git(repo, "add", "-A")
    repos.git(repo, "commit", "-qm", "initial")
    repos.write(repo / "a.txt", "one\ntwo\n")
    long_msg = "HEAD " + "x" * 200 + " TAIL"
    repos.git(repo, "commit", "-qam", f"feat: probe\n\n{long_msg}")

    repos.write(s.dir / "config/tuicr/config.toml", 'diff_view = "side-by-side"\nwrap = false\n')
    tui = s.start("-r", "HEAD", cwd=repo, keep=True)
    tui.wait_for(r"Commit Message \([0-9a-f]+\)").keys("Escape")
    tui.cursor_on("HEAD xxxxx")
    tui.cmd("set nowrap")
    # `TAIL` is past the pane's right edge before any pan: a 160-col pane is too narrow to show it.
    assert "TAIL" not in tui.screen(), "TAIL already visible before scrolling — test premise broken"
    # Scroll right well past one screen; the message row MUST pan accordingly.
    for _ in range(40):
        tui.keys("l")
    tui.settle(0.2)
    assert "TAIL" in tui.screen(), (
        "pressing `l` 40 times did not pan the commit-message prose into view: SBS horizontal-scroll bound its cap "
        "to sbs_meta widths, which excluded the commit-message row.\n" + tui.screen()
    )
    tui.quit()
