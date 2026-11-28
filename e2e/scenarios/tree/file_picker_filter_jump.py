#!/usr/bin/env python3
# <leader>p opens the file picker; / filters; Enter jumps; Esc closes without moving.
from e2e import Scenario, scenario


@scenario
def main(s: Scenario) -> None:
    tui = s.diff()
    tui.keys(";p").wait_for(r"Go to File \(8/8\)")
    tui.keys("/").keys("tabs")
    tui.wait_for(r"Go to File \(1/8\)")
    tui.keys("Enter").wait_gone("Go to File").wait_for(r"┌ tabs\.txt ─")
    # Esc closes without moving
    tui.keys(";p").wait_for(r"Go to File \(8/8\)").keys("j", "Escape")
    tui.wait_gone("Go to File").expect(r"┌ tabs\.txt ─")
    # j then Enter jumps to the selected file
    tui.keys(";p").wait_for("Go to File").keys("j", "Enter")
    tui.wait_gone("Go to File").wait_for(r"┌ src/lib\.rs ─")
    tui.quit()


@scenario
def fuzzy_match(s: Scenario) -> None:
    """Fuzzy matching ranks partial matches best-first; "tb" matches tabs.txt even though
    "tb" is not a substring of it."""
    tui = s.diff()
    tui.keys(";p").wait_for(r"Go to File \(8/8\)")
    # "tb" is not a substring of tabs.txt (tabs has ta/ab/bs, not tb), but fuzzy
    # matches t at 0, b at 2.
    tui.keys("/").keys("t", "b")
    tui.wait_for(r"Go to File \(2/8\)")
    # tabs.txt ranks first; data.bin also matches the t..b subsequence
    tui.keys("Enter").wait_gone("Go to File").wait_for(r"┌ tabs\.txt ─")
    tui.quit()


@scenario
def ctrl_w_delete_word(s: Scenario) -> None:
    """Ctrl-w deletes the previous word in the file-picker filter draft."""
    tui = s.diff()
    tui.keys(";p").wait_for(r"Go to File \(8/8\)")
    tui.keys("/").type("src main.rs")
    tui.wait_for(r"Go to File \(0/8\)")
    # Ctrl-w deletes "main.rs", leaving "src " which matches src/main.rs and src/lib.rs
    tui.keys("C-w").wait_for(r"Go to File \(2/8\)")
    # Ctrl-w again deletes "src ", restoring all files
    tui.keys("C-w").wait_for(r"Go to File \(8/8\)")
    tui.keys("Escape")
    tui.wait_gone("Go to File")
    tui.quit()
