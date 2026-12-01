#!/usr/bin/env python3
# Covers #1020: :unstage resets only the reviewed files' index entries, reading `a[1].txt` as a literal path rather
# than a glob that would also match `a1.txt`; :unstage all then clears the rest. Working-tree content is never touched.
from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo = repos.fresh(s.dir / "repo")
    repos.run(repo, "git", "init", "-q", "-b", "main", str(repo))
    repos.write(repo / "base.txt", "base\n")
    repos.git(repo, "add", "-A")
    repos.git(repo, "commit", "-qm", "base")
    repos.write(repo / "a1.txt", "plain staged\n")
    repos.write(repo / "a[1].txt", "bracket staged\n")
    repos.git(repo, "add", "-A")

    def staged() -> list[str]:
        return repos.git(repo, "diff", "--cached", "--name-only").splitlines()

    tui = s.start(cwd=repo, keep=True)
    # With nothing unstaged, the selector starts on the staged row.
    tui.wait_for(r"Unstaged changes.*\(no changes\)").wait_for("Staged changes")
    tui.keys("Enter").wait_for("bracket staged").wait_for("plain staged")
    tui.keys("g", "}", "r").wait_for("Files · 1/2")
    tui.cmd("unstage").wait_for(r"Unstaged 1 reviewed file\(s\)").wait_gone("bracket staged")
    tui.expect("plain staged")
    assert staged() == ["a1.txt"], f"only the reviewed a[1].txt should be unstaged: {staged()}"

    tui.cmd("unstage all").wait_for("Unstaged all changes").wait_for("No staged changes")
    assert staged() == [], f"index should match HEAD: {staged()}"
    assert (repo / "a[1].txt").read_text() == "bracket staged\n"
    assert (repo / "a1.txt").read_text() == "plain staged\n"
    tui.quit()
