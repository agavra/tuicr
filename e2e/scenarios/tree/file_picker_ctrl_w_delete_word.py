#!/usr/bin/env python3
# <leader>p file picker (#1089):
# - Ctrl-w deletes the previous word in the / filter draft; Esc cancels the draft, a second Esc closes the picker.
# - Fuzzy find with /: "tb" is not a substring of tabs.txt but fuzzy-matches it; Enter jumps, Esc closes without
#   moving, and j+Enter jumps to the highlighted row.
from e2e import Scenario, scenario


@scenario
def main(s: Scenario) -> None:
    tui = s.diff()

    # Ctrl-w draft flow first.
    tui.keys(";p").wait_for(r"Go to File \(8/8\)")
    tui.keys("/").type("src main.rs")
    tui.wait_for(r"Go to File \(0/8\)")
    # Ctrl-w deletes "main.rs", leaving "src " which matches src/main.rs and src/lib.rs
    tui.keys("C-w").wait_for(r"Go to File \(2/8\)")
    # Ctrl-w again deletes "src ", restoring all files
    tui.keys("C-w").wait_for(r"Go to File \(8/8\)")
    # Esc once cancels the filter draft (picker stays open); Esc again closes the picker
    tui.keys("Escape").keys("Escape")
    tui.wait_gone("Go to File")

    # Reopen the picker in the same review for the fuzzy / Enter / Esc / j+Enter flow.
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
