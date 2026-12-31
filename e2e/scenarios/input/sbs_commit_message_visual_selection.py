#!/usr/bin/env python3
# Covers s09-004: in side-by-side, a visual-selection highlight on a commit-message row used to use the right-column
# geometry. The full-width prose starts at `inner.x + 3`, so the painted highlight sat on the empty right half and
# never covered the LEFT half of the message where the cursor was navigating.
from e2e import Scenario, repos, scenario, sgr

MSG = "SELTOKEN " + "xxxxxx " * 5 + "ENDTOKEN"


@scenario
def main(s: Scenario) -> None:
    repo = repos.empty_repo(s.dir / "repo")
    repos.write(repo / "a.txt", "one\n")
    repos.git(repo, "add", "-A")
    repos.git(repo, "commit", "-qm", "initial")
    repos.write(repo / "a.txt", "one\ntwo\n")
    repos.git(repo, "commit", "-qam", f"feat: add\n\n{MSG}")

    repos.write(s.dir / "config/tuicr/config.toml", 'diff_view = "side-by-side"\n')
    tui = s.start("-r", "HEAD", cwd=repo, keep=True)
    tui.wait_for(r"Commit Message \([0-9a-f]+\)").keys("Escape")
    # Reference row (a non-selected diff row) to source the expected
    # visual-selection bg from a later selection attempt on normal content.
    tui.cursor_on("SELTOKEN")
    tui.keys("v").settle(0.2)
    # The commit-message row the visual selection is active on.
    scr = tui.screen(colors=True).split("\n")
    sel_row = next((ln for ln in scr if "SELTOKEN" in sgr.plain(ln)), "")
    assert sel_row, f"no commit-message row with SELTOKEN on screen\n{tui.screen()}"
    cells = sgr.cells(sel_row)
    plain = sgr.plain(sel_row)
    pos = plain.find("SELTOKEN")
    sel_cell_bgs = [cells[pos + i][2] for i in range(len("SELTOKEN"))]
    # Find where the overlay actually painted on this row (any bg not shared with the far-right end of the pane).
    pane_tail_cells = cells[plain.rfind(" ") :]
    tail_bgs = {bg for _, _, bg in pane_tail_cells if bg}
    # The overlay bg must appear on at least one SELTOKEN cell. If `sel_cell_bgs` only contains the row-wide
    # cursor-line bg, the overlay painted to the right half instead.
    assert any(bg not in tail_bgs for bg in sel_cell_bgs), (
        f"visual-selection highlight did not add a distinct bg to the 'SELTOKEN' cells on a commit-message row — "
        f"the overlay used the right-column geometry and painted the empty right half instead of the LEFT-half "
        f"message prose.\nSELTOKEN bgs={sel_cell_bgs!r} tail bgs={tail_bgs!r}"
    )
    tui.quit()
