#!/usr/bin/env python3
# Covers audit f084: a stale host-aware manifest entry whose PR session file is missing must not block PR opening.
from e2e import Scenario, because, pr_comment, scenario


@scenario
def main(s: Scenario) -> None:
    first = s.pr_open()
    pr_comment(first, "persist this session")
    first.quit()
    files = s.session_files()
    assert len(files) == 1, files
    files[0].unlink()  # leave index.json stale, as after a crash between unlink and manifest update

    second = s.start("pr", "1", cwd=s.dir / "repo", env={"E2E_VARIANT": "threads_and_commits"}, keep=True)
    with because("a missing host-aware PR session file must not block opening the PR"):
        second.wait_for("PR Description", 20)
    second.quit()
