#!/usr/bin/env python3
# win-line-counts: narrowing to an amended jj change refreshes the EOF line count.
from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    s.use_jj()
    repo = repos.fresh(s.dir / "repo")
    repos.run(repo, "jj", "--quiet", "git", "init", ".")
    path = repo / "lines.txt"
    tail = "".join(f"tail line {n}\n" for n in range(2, 21))
    repos.write(path, "base\n" + tail)
    repos.run(repo, "jj", "--quiet", "new", "-m", "parent")
    repos.write(path, "parent\n" + tail)
    repos.run(repo, "jj", "--quiet", "new", "-m", "working copy")
    repos.write(path, "working copy\n" + tail)

    tui = s.start("-r", "@-::@", cwd=repo)
    tui.wait_for(r"expand \(16 lines\)")
    repos.write(path, "working copy\nextra one\nextra two\nextra three\n" + tail)
    tui.keys("(").wait_for("extra three")
    tui.wait_for(r"expand \(16 lines\)")
    tui.quit()
