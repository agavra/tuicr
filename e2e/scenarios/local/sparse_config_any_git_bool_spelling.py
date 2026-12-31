#!/usr/bin/env python3
# Covers slop audit s07-003: Git reads `True`, `0x2`, `1K` and a key without a value as true, tuicr only read a few
# lowercase spellings, so a hand-edited sparse checkout was opened with libgit2, which does not support it, instead of
# the Git CLI backend.
from e2e import Scenario, flows, repos, scenario


@scenario
def main(s: Scenario) -> None:
    git = flows.GitCalls(s)
    for number, value in enumerate((" = true", " = True", "", " = 0x2", " = 1K")):
        name, line = f"case{number}", f"sparseCheckout{value}"
        repo = repos.git_repo(s.dir / name)
        with (repo / ".git" / "config").open("a") as config:
            config.write(f"[core]\n\t{line}\n")
        assert repos.git(repo, "config", "--bool", "core.sparseCheckout") == "true", f"precondition: {line}"
        tui = s.start(cwd=repo, name=f"{s.name}_{name}")
        tui.wait_for("Unstaged changes")
        assert git.cli_backend(f"{s.name}_{name}"), f"`{line}` did not select the Git CLI backend"
        tui.quit()
