#!/usr/bin/env python3
# Covers audit tuicr-audit-v031 f086: under --stdout the TUI draws on /dev/tty and stdout carries only the export,
# but an OSC 52 copy (`Y`) wrote its escape to stdout, corrupting the exported review. It must go to the terminal.
from e2e import TUICR_BIN, Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo = repos.git_repo(s.dir / "repo")
    repos.write(s.path_of(s.name) / "config/tuicr/config.toml", 'clipboard = ["osc52"]\n')
    out = s.dir / "stdout.txt"
    out.unlink(missing_ok=True)
    tui = s.start_cmd(
        ["sh", "-c", f"exec '{TUICR_BIN}' --no-update-check --stdout -r HEAD~2..HEAD >'{out}'"],
        cwd=repo,
        keep=True,
    )
    tui.wait_for("Files · 0/8").keys("Escape")
    tui.cursor_on("4 ▌ second line").comment("osc52 copy")
    tui.cursor_on("│  osc52 copy").keys("Y").wait_for(r"Comment copied to clipboard \(via terminal\)")
    tui.cmd("wq").wait_exit()
    raw = out.read_bytes()
    assert b"\x1b]52;" not in raw, f"OSC 52 escape leaked into the --stdout export: {raw!r}"
    assert b"`README.md:4` - osc52 copy" in raw, f"--stdout export missing the comment: {raw!r}"
