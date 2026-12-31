#!/usr/bin/env python3
# Covers slop audit s07-001: with `backend = "cli"`, `:stage` on `f[1].txt` handed the name to `git add` as a glob, so
# the unreviewed `f1.txt` it matches was staged too. Only the reviewed file may be staged.
from e2e import Scenario, flows, repos, scenario, wait_cmd


@scenario
def main(s: Scenario) -> None:
    repo = repos.empty_repo(s.dir / "repo")
    repos.write(repo / "f[1].txt", "bracket old\n")
    repos.write(repo / "f1.txt", "plain old\n")
    repos.git(repo, "add", "-A")
    repos.git(repo, "commit", "-qm", "base")
    repos.write(repo / "f[1].txt", "bracket new\n")
    repos.write(repo / "f1.txt", "plain new\n")
    repos.write(s.dir / "config/tuicr/config.toml", 'backend = "cli"\n')

    def cached() -> list[str]:
        return repos.git(repo, "diff", "--cached", "--name-only").splitlines()

    git = flows.GitCalls(s)
    tui = s.start("-w", cwd=repo, keep=True)  # keep the config written above
    tui.wait_for("bracket new").expect("plain new").keys("Escape")
    assert git.cli_backend(), f'backend = "cli" did not take effect; git calls: {git.calls()}'
    tui.cursor_on("bracket new").keys("r").wait_for("Files · 1/2")
    tui.cmd("stage")
    wait_cmd(10, lambda: "f[1].txt" in cached())  # barrier: :stage wrote the reviewed file into the index
    assert cached() == ["f[1].txt"], f":stage staged files that were not reviewed: {cached()}"
    tui.quit()
