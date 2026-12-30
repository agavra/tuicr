#!/usr/bin/env python3
# Moving the mouse with no button held must not cost a frame: tuicr asks for button-motion tracking (1002), not
# any-motion (1003), and draws nothing for a motion report a terminal sends anyway. Redrawing per hover report cost
# about 100 frames/s while the pointer moved.
from e2e.tui import tmux

from e2e import TUICR_BIN, Scenario, repos, scenario, ttyrelay

FLAGS = "#{mouse_all_flag} #{mouse_button_flag} #{mouse_sgr_flag}"


@scenario
def main(s: Scenario) -> None:
    repo = repos.git_repo(s.dir / "repo")
    log = s.dir / "frames.jsonl"
    tui = s.start_cmd(ttyrelay.argv(log, TUICR_BIN, "--no-update-check", "-r", "HEAD~2..HEAD"), cwd=repo)
    tui.wait_for("Files · 0/8").keys("Escape").settle(quiet=1.0)

    def flags() -> str:
        return tmux("display-message", "-p", "-t", tui.session, FLAGS).stdout.strip()

    tracking = flags()
    before = len(ttyrelay.frames(log))
    # Send >32 hover reports (past the event-loop drain cap), then Ctrl-l as a deterministic fence:
    # once Ctrl-l's repaint lands, every preceding hover report has been processed and must have drawn 0 frames.
    for col in range(40, 80):
        tui.type(f"\x1b[<35;{col};10M")  # SGR motion, no button held
    tui.keys("C-l").settle(quiet=0.5)
    after_fence = len(ttyrelay.frames(log))
    hover_frames = after_fence - before - 1  # subtract the single Ctrl-l repaint
    assert (tracking, hover_frames) == ("0 1 1", 0), (
        f"mouse hover is not free: tracking flags (any-motion button-motion sgr) = {tracking!r}, want '0 1 1'; "
        f"40 hover reports drew {hover_frames} frames, want 0"
    )
    # Input still flows: a click on the diff's title row moves focus there and draws.
    tui.click(100, 3).settle()
    assert len(ttyrelay.frames(log)) > after_fence, "a click after the hovering drew nothing"
    tui.quit()
    assert flags() == "0 0 0", f"mouse tracking left on after exit: {flags()!r}"
