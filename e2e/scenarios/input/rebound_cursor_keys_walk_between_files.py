#!/usr/bin/env python3
# Covers PR 2, s01-006: custom cursor keys can walk between files with kitty key releases.
import sys
from pathlib import Path

from e2e import TUICR_BIN, Scenario, repos, scenario, ttyrelay


@scenario
def main(s: Scenario) -> None:
    repo = repos.git_repo(s.dir / "repo")
    repos.write(
        s.dir / "config" / "tuicr" / "config.toml",
        'single_file_view = true\n[keys.normal]\n"<C-n>" = "cursor-down"\n"<C-p>" = "cursor-up"\n',
    )
    # Use the existing pty relay with kitty flags ahead of its device attributes reply.
    relay_code = (
        Path(ttyrelay.__file__).read_text().replace(r'DA1_ONLY = b"\x1b[?1;2c"', r'DA1_ONLY = b"\x1b[?0u\x1b[?1;2c"')
    )
    relay = repos.write(s.dir / "kitty_relay.py", relay_code)
    tui = s.start_cmd(
        [sys.executable, str(relay), "--da1-only", str(s.dir / "relay.jsonl"), TUICR_BIN, "--no-update-check", "-w"],
        cwd=repo,
        keep=True,
    )
    tui.wait_for("unstaged line").keys("Escape").cursor_on("unstaged line")
    # The count overflows the first file. A repeat without a release must stay there.
    tui.type("99\x1b[110;5:1u").type("\x1b[110;5:2u").settle()
    tui.check("unstaged line", "a held key walked into another file")
    tui.type("\x1b[110;5:3u\x1b[110;5:1u").settle()
    tui.check("staged addition", "releasing rebound Ctrl+n did not allow walking to the next file")
    tui.type("99\x1b[112;5:1u\x1b[112;5:3u\x1b[112;5:1u").settle()
    tui.check("unstaged line", "releasing rebound Ctrl+p did not allow walking to the previous file")
    tui.quit()
