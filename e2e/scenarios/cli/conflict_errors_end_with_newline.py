#!/usr/bin/env python3
# Covers PR 2, s01-008: merged flag conflicts end the diagnostic line.
import subprocess

from e2e import TUICR_BIN, Scenario, scenario


@scenario
def main(s: Scenario) -> None:
    s.dir.mkdir(parents=True, exist_ok=True)
    for args, conflict in (
        (("--remote", "a", "tui", "--repo-url", "https://github.com/o/r"), b"--remote cannot be used with --repo-url"),
        (("--theme", "dark", "review", "list"), b"TUI options cannot be used"),
    ):
        result = subprocess.run([TUICR_BIN, *args], cwd=s.dir, capture_output=True, check=False)
        assert result.returncode != 0 and conflict in result.stderr, result
        assert result.stderr.endswith(b"\n"), f"conflict diagnostic left the shell on the same line: {result.stderr}"
