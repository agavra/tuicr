#!/usr/bin/env python3
# Covers s09-002: side-by-side renders commit-message rows as a single full-width prose span and used to emit it
# without passing the search needle through, so `/needle` never tinted a match that lived in the commit message.
from e2e import Scenario, repos, scenario, sgr


@scenario
def main(s: Scenario) -> None:
    repo = repos.empty_repo(s.dir / "repo")
    repos.write(repo / "a.txt", "one\n")
    repos.git(repo, "add", "-A")
    repos.git(repo, "commit", "-qm", "initial")
    repos.write(repo / "a.txt", "one\ntwo\n")
    repos.git(repo, "commit", "-qam", "feat: add a line\n\nword BODYHIT more BODYHIT end of line prose.")

    repos.write(s.dir / "config/tuicr/config.toml", 'diff_view = "side-by-side"\n')
    tui = s.start("-r", "HEAD", cwd=repo, keep=True)
    tui.wait_for(r"Commit Message \([0-9a-f]+\)").keys("Escape")
    tui.wait_for("BODYHIT")
    tui.keys("/").type("BODYHIT").keys("Enter")
    tui.wait_for(r"\[1/1\]")
    # Compare the colour of the second BODYHIT run (never on the cursor row) to a neighbouring word so a search match
    # proves itself even if the first match sits under the cursor-line highlight.
    scr_rows = tui.screen(colors=True).split("\n")
    row = next((ln for ln in scr_rows if "BODYHIT" in sgr.plain(ln) and "end of line" in sgr.plain(ln)), "")
    assert row, f"no commit-message row with both matches on screen\n{tui.screen()}"
    cells = sgr.cells(row)
    # Find the START of "end" so we can read the character right before (a space), compare against the start of the
    # second BODYHIT run.
    plain = sgr.plain(row)
    second_hit = plain.rfind("BODYHIT")
    tail_word = plain.find("end", second_hit)
    assert second_hit >= 0 and tail_word > 0, f"could not locate the second BODYHIT or 'end' on row\n{row!r}"
    hit_cell = cells[second_hit]
    neighbour_cell = cells[tail_word]
    assert (hit_cell[1], hit_cell[2]) != (neighbour_cell[1], neighbour_cell[2]), (
        f"the second BODYHIT run has the same colour as 'end' on the same row: side-by-side commit-message search "
        f"highlighting never ran.\nhit={hit_cell!r} neighbour={neighbour_cell!r}\n{row!r}"
    )
    tui.quit()
