#!/usr/bin/env python3
# <leader>p file picker: fuzzy find with / filter (#1089).
# "tb" is not a substring of tabs.txt but fuzzy-matches it; Enter jumps, Esc closes without moving.
from e2e import Scenario, scenario


@scenario
def main(s: Scenario) -> None:
    """Fuzzy `/` filter ranks partial matches best-first; Enter jumps to the top match;
    Esc closes the picker without moving the diff selection."""
    tui = s.diff()
    tui.keys(";p").wait_for(r"Go to File \(8/8\)")
    # "tb" is not a substring of tabs.txt (tabs has ta/ab/bs, not tb), but fuzzy
    # matches t at 0, b at 2 → 2 matches, tabs.txt ranked first. On base this is
    # still substring filtering, so it shows 0/8 and the wait_for below times out.
    tui.keys("/").keys("t", "b")
    tui.wait_for(r"Go to File \(2/8\)")
    tui.keys("Enter").wait_gone("Go to File").wait_for(r"┌ tabs\.txt ─")
    # Esc closes without moving
    tui.keys(";p").wait_for(r"Go to File \(8/8\)").keys("j", "Escape")
    tui.wait_gone("Go to File").expect(r"┌ tabs\.txt ─")
    # j then Enter jumps to the selected file
    tui.keys(";p").wait_for("Go to File").keys("j", "Enter")
    tui.wait_gone("Go to File").wait_for(r"┌ src/lib\.rs ─")
    tui.quit()
