#!/usr/bin/env python3
# <leader>p file picker: Ctrl-w deletes a word in the / filter draft (#1089).
# Ctrl-w/Alt-Backspace delete the previous word; Esc closes without moving.
from e2e import Scenario, scenario


@scenario
def main(s: Scenario) -> None:
    """Ctrl-w deletes the previous word in the file-picker filter draft."""
    tui = s.diff()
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
    tui.quit()
