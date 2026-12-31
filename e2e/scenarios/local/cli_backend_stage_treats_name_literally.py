#!/usr/bin/env python3
# Covers slop audit s07-001: with `backend = "cli"`, `:stage` on `f[1].txt` handed the name to `git add` as a glob, so
# the unreviewed `f1.txt` it matches was staged too. Only the reviewed file may be staged, also when the environment
# sets another pathspec mode, which Git refuses to combine with literal names.
from pathlib import Path

from e2e import Scenario, flows, repos, scenario


def cached(repo: Path) -> list[str]:
    return repos.git(repo, "diff", "--cached", "--name-only").splitlines()


@scenario
def main(s: Scenario) -> None:
    git = flows.GitCalls(s)
    for mode in ("", "GIT_GLOB_PATHSPECS", "GIT_ICASE_PATHSPECS"):
        name = f"{s.name}_{mode}"
        repo = repos.empty_repo(s.dir / f"repo{mode}")
        repos.write(repo / "f[1].txt", "bracket old\n")
        repos.write(repo / "f1.txt", "plain old\n")
        repos.git(repo, "add", "-A")
        repos.git(repo, "commit", "-qm", "base")
        repos.write(repo / "f[1].txt", "bracket new\n")
        repos.write(repo / "f1.txt", "plain new\n")
        repos.write(s.path_of(name) / "config/tuicr/config.toml", 'backend = "cli"\n')

        tui = s.start("-w", cwd=repo, name=name, keep=True, env={mode: "1"} if mode else None)
        tui.wait_for("bracket new").expect("plain new").keys("Escape")
        assert git.cli_backend(name), f'backend = "cli" did not take effect; git calls: {git.calls(name)}'
        tui.cursor_on("bracket new").keys("r").wait_for("Files · 1/2")
        tui.cmd("stage").wait_for("Staged 1 reviewed file|[Ff]ailed|fatal")
        assert cached(repo) == ["f[1].txt"], f":stage with {mode or 'no mode'} set staged {cached(repo)}"
        tui.quit()
