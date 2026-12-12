#!/usr/bin/env python3
# Covers audit finding f052 (tuicr-audit-v031): with `backend = "cli"` and the user's `diff.submodule=log`, a changed
# submodule pointer printed a `Submodule sub a..b:` log instead of a `diff --git` block, so the raw-record count no
# longer matched the patch blocks and the whole diff failed. tuicr must force `diff.submodule=short`.
from e2e import Scenario, flows, repos, scenario


@scenario
def main(s: Scenario) -> None:
    d = s.dir
    repo = repos.fresh(d / "repo")
    repos.git(repo, "init", "-q", "-b", "main")
    sub = repo / "sub"
    repos.git(repo, "init", "-q", "-b", "main", "sub")
    repos.write(sub / "s.txt", "one\n")
    repos.git(sub, "add", "s.txt")
    repos.git(sub, "commit", "-qm", "sub base")
    repos.write(repo / "a.txt", "alpha\n")
    repos.git(repo, "add", "a.txt", "sub")  # embedded repo: recorded as a gitlink (mode 160000)
    repos.git(repo, "commit", "-qm", "base")
    # working tree: a file edit and a moved submodule pointer
    repos.write(repo / "a.txt", "alpha\nbeta\n")
    repos.write(sub / "s.txt", "two\n")
    repos.git(sub, "commit", "-qam", "sub moved")
    repos.git(repo, "config", "diff.submodule", "log")
    repos.write(d / "config/tuicr/config.toml", 'backend = "cli"\n')
    git = flows.GitCalls(s)
    tui = s.start(cwd=repo, keep=True)  # keep the config written above
    tui.wait_for("Unstaged changes")
    assert git.cli_backend(), f'backend = "cli" did not take effect; git calls: {git.calls()}'
    tui.keys("Enter")
    tui.wait_for(r"a\.txt \[M\]")  # red: "Git emitted 2 raw records but 1 patch blocks"
    tui.expect(r"sub \[M\]")
    tui.reject("raw records")
    tui.quit()
