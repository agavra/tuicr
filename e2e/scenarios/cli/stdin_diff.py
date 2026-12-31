#!/usr/bin/env python3
import subprocess
from pathlib import Path

from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo = repos.git_repo(s.dir / "repo")
    target = Path(repo) / "README.md"
    original = target.read_text(encoding="utf-8")
    target.write_text(original + "\n// piped via --stdin\n", encoding="utf-8")
    diff = subprocess.check_output(["git", "diff"], cwd=repo, text=True)
    target.write_text(original, encoding="utf-8")

    tui = s.start_stdin(diff, cwd=repo)
    tui.wait_for(r"piped diff").wait_for(r"Files · 0/1").wait_for(r"README\.md").wait_for(r"7 ▌ // piped via --stdin")
    tui.quit()
