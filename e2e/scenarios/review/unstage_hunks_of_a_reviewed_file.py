#!/usr/bin/env python3
# Covers #1020: `:unstage hunks` takes only the hunks marked with R out of the index, leaving unmarked hunks staged and
# the work tree untouched, so an unstaged hunk reappears in the unstaged diff. Without marks it warns instead of
# touching the index.
from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo = repos.fresh(s.dir / "repo")
    repos.run(repo, "git", "init", "-q", "-b", "main", str(repo))
    # Two edits twelve lines apart, so git keeps them in two hunks.
    repos.write(repo / "a.md", "".join(f"row {i}\n" for i in range(1, 21)))
    repos.write(repo / "b.md", "b one\n")
    repos.git(repo, "add", "-A")
    repos.git(repo, "commit", "-qm", "base")
    text = (repo / "a.md").read_text().replace("row 1\n", "one EDITED\n").replace("row 15\n", "fifteen EDITED\n")
    repos.write(repo / "a.md", text)
    repos.write(repo / "b.md", "b one\nb two\n")
    repos.git(repo, "add", "-A")

    def staged() -> str:
        return repos.git(repo, "diff", "--cached")

    def unstaged() -> str:
        return repos.git(repo, "diff")

    tui = s.start(cwd=repo)
    tui.wait_for("Unstaged changes.*\\(no changes\\)").wait_for("Staged changes")
    tui.keys("Enter").wait_for("one EDITED").wait_for("fifteen EDITED")

    # Nothing marked: the index stays as it is.
    tui.cmd("unstage hunks").wait_for("No reviewed hunks to unstage")
    assert "one EDITED" in staged(), f"an unmarked hunk left the index:\n{staged()}"

    # Mark the first hunk only. The cursor starts on the file header, so step
    # into the hunk before `R`.
    tui.keys("Escape").keys("j").keys("R").wait_for("Hunk marked reviewed")
    tui.cmd("unstage hunks").wait_for(r"Unstaged 1 hunk\(s\) in 1 file\(s\)")
    assert "one EDITED" not in staged(), f"the marked hunk stayed staged:\n{staged()}"
    assert "fifteen EDITED" in staged(), f"an unmarked hunk was unstaged:\n{staged()}"
    assert "b two" in staged(), f":unstage hunks touched another file:\n{staged()}"
    assert "one EDITED" in unstaged(), "the unstaged lines did not return to the work tree"

    # The second hunk follows once it is marked too.
    tui.keys("]").keys("R").wait_for("Hunk marked reviewed")
    tui.cmd("unstage hunks").wait_for(r"Unstaged 1 hunk\(s\) in 1 file\(s\)")
    assert "fifteen EDITED" not in staged(), f"the second hunk stayed staged:\n{staged()}"
    assert "b two" in staged(), f":unstage hunks unstaged an unmarked file:\n{staged()}"
    tui.quit()
