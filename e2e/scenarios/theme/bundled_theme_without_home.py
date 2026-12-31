#!/usr/bin/env python3
# Covers slop audit s08-003: `--theme dark` exited 2 with "Could not determine theme directory" when neither HOME nor
# XDG_CONFIG_HOME was set, although a bundled theme needs no directory. An unknown name still reports the problem.
# Runs outside a repository, so tuicr stops with its repository error (exit 1) before it writes any session file.
from e2e import Scenario, grep, repos, scenario

NO_HOME = {"HOME": "", "XDG_CONFIG_HOME": ""}


@scenario
def main(s: Scenario) -> None:
    plain = repos.fresh(s.dir / "plain")
    r = s.cli_result("--no-update-check", "--theme", "nord-dark", cwd=plain, env=NO_HOME)
    assert not grep("theme directory", r.out), f"a bundled theme needed the theme directory (exit {r.rc}):\n{r.out}"
    assert r.rc == 1 and grep("Not a repository", r.out), f"expected the repository error, got {r.rc}:\n{r.out}"
    r = s.cli_result("--no-update-check", "--theme", "nosuch-theme", cwd=plain, env=NO_HOME)
    assert r.rc == 2 and grep("Could not determine theme directory", r.out), f"unknown theme: {r.rc}\n{r.out}"
