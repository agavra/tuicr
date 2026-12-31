#!/usr/bin/env python3
# Covers slop audit s08-001: a user grammar whose variables refer to each other overflowed the stack in syntect and
# aborted tuicr at startup. It must be skipped with a warning, like any other broken grammar.
from e2e import Scenario, because, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo = repos.empty_repo(s.dir / "repo")
    repos.write(
        s.dir / "config/tuicr/syntaxes/Loop.sublime-syntax",
        "%YAML 1.2\n---\nname: Loop\nscope: source.loop\nfile_extensions: [loop]\n"
        "variables:\n  a: 'x{{b}}'\n  b: 'y{{a}}'\n"
        "contexts:\n  main:\n    - match: '{{a}}'\n      scope: keyword.control.loop\n",
    )
    repos.write(repo / "c.txt", "plainword\n")
    tui = s.start("--file", "c.txt", cwd=repo, keep=True)
    with because("tuicr did not start with a cyclic user grammar present"):
        tui.wait_for("plainword")
    with because("the cyclic grammar was not reported"):
        tui.wait_for("Failed to load syntax ")
    tui.quit()
