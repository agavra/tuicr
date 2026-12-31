#!/usr/bin/env python3
# Covers #1078: `--stdin` accepts blank context lines produced by Git with diff.suppressBlankEmpty=true.
import subprocess
from pathlib import Path

from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo = repos.git_repo(s.dir / "repo")
    target = Path(repo) / "README.md"
    original = target.read_text(encoding="utf-8")
    target.write_text(original + "\n// piped via --stdin\n", encoding="utf-8")
    diff = subprocess.check_output(["git", "-c", "diff.suppressBlankEmpty=true", "diff"], cwd=repo, text=True)
    assert "\n\n" in diff, f"expected a blank context line in diff:\n{diff}"
    target.write_text(original, encoding="utf-8")

    tui = s.start_stdin(diff, cwd=repo)
    tui.wait_for(r"piped via --stdin").wait_for(r"Files · 0/1").wait_for(r"README\.md")
    tui.quit()
