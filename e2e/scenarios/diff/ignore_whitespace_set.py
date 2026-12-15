#!/usr/bin/env python3
# `:set ignorewhitespace` (= true) ignores all whitespace, `= false`
# compares normally, `= auto` chooses by extension, and `!` toggles
# between ignore-all and normal. Setting an already-active mode reports the
# current mode again but does not reload the diff or reopen the backend.
# `.rs` files ignore whitespace in auto mode; switching to normal makes a
# whitespace-only change visible again.
from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo = repos.empty_repo(s.dir / "repo")
    repos.write(repo / "src" / "lib.rs", "pub fn a() -> u32 { 2 }\n")
    repos.git(repo, "add", "-A")
    repos.git(repo, "commit", "-qm", "c1")
    # Whitespace-only change: extra spaces around the number.
    repos.write(repo / "src" / "lib.rs", "pub fn a() -> u32 {  2 }\n")
    repos.git(repo, "add", "-A")
    repos.git(repo, "commit", "-qm", "c2")

    tui = s.start("-r", "HEAD~1..HEAD", cwd=repo)
    # Default mode is normal: the whitespace-only change is visible, and no
    # ignore-whitespace status message is on screen yet.
    tui.wait_for("u32 {  2 }")
    assert "u32 {  2 }" in tui.screen(), "normal comparison should show whitespace-only change in src/lib.rs"
    assert "Ignore whitespace" not in tui.screen()

    # `set ignorewhitespace` (= true): ignore all whitespace, hidden again.
    tui.cmd("set ignorewhitespace").wait_for("Ignore whitespace: ignore all")
    assert "u32 {  2 }" not in tui.screen(), "ignore-all mode should hide whitespace-only change in src/lib.rs"

    # Setting the same mode again reports the current mode but does not
    # reload the diff: the change stays hidden.
    tui.cmd("set ignorewhitespace").wait_for("Ignore whitespace: ignore all")
    assert "u32 {  2 }" not in tui.screen(), "change stays hidden after re-setting ignore-all"

    # `set noignorewhitespace`: back to normal comparison, change reappears.
    tui.cmd("set noignorewhitespace").wait_for("Ignore whitespace: normal")
    assert "u32 {  2 }" in tui.screen(), "normal comparison should show whitespace-only change in src/lib.rs"

    # `ignorewhitespace = false` is an alias for `noignorewhitespace`, but the
    # mode is already normal, so it reports the mode without reloading: the
    # change stays visible.
    tui.cmd("set ignorewhitespace = false").wait_for("Ignore whitespace: normal")
    assert "u32 {  2 }" in tui.screen(), "change stays visible after re-setting normal"

    # `set ignorewhitespace`: ignore all again, hidden again.
    tui.cmd("set ignorewhitespace").wait_for("Ignore whitespace: ignore all")
    assert "u32 {  2 }" not in tui.screen(), "ignore-all mode should hide whitespace-only change in src/lib.rs"

    # Toggle with !: ignore-all -> normal, change reappears.
    tui.cmd("set ignorewhitespace!").wait_for("Ignore whitespace: normal")
    assert "u32 {  2 }" in tui.screen(), "toggle from ignore-all should show normal comparison"

    # Toggle again: normal -> ignore-all, hidden again.
    tui.cmd("set ignorewhitespace!").wait_for("Ignore whitespace: ignore all")
    assert "u32 {  2 }" not in tui.screen(), "toggle from normal should show ignore-all comparison"

    # Switch to auto: hidden again.
    tui.cmd("set ignorewhitespace = auto").wait_for("Ignore whitespace: auto")
    assert "u32 {  2 }" not in tui.screen(), "auto mode should hide whitespace-only change in src/lib.rs"

    # `set ignorewhitespace = auto` again (same mode): reports the mode
    # without reloading; the change stays hidden.
    tui.cmd("set ignorewhitespace = auto").wait_for("Ignore whitespace: auto")
    assert "u32 {  2 }" not in tui.screen(), "change stays hidden after re-setting auto"

    # Toggle from auto: seeds to ignore-all, hidden again.
    tui.cmd("set ignorewhitespace!").wait_for("Ignore whitespace: ignore all")
    assert "u32 {  2 }" not in tui.screen(), "toggle from auto should seed to ignore-all"

    tui.quit()
