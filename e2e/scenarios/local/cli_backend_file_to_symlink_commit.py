#!/usr/bin/env python3
# With the git CLI backend (`backend = "cli"`, also what sparse-checkout repos use), a commit that turns a file into
# a symlink opens as a deletion and an addition of that path. Git's `--raw` lists the typechange as one `T` record
# but `--patch` prints two blocks, so pairing them used to fail the whole review: "1 raw records but 2 patch blocks".
from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    d = s.dir
    repo = repos.empty_repo(d / "repo")
    repos.write(repo / "target.txt", "the target\n")
    repos.write(repo / "swap", "plain file body\n")
    repos.git(repo, "add", "-A")
    repos.git(repo, "commit", "-qm", "base")
    (repo / "swap").unlink()
    (repo / "swap").symlink_to("target.txt")
    repos.git(repo, "add", "-A")
    repos.git(repo, "commit", "-qm", "turn swap into a symlink")
    repos.write(d / "config/tuicr/config.toml", 'backend = "cli"\n')

    # Loading the diff happens before the terminal is needed, so a closed-stdin run shows the load error, if any.
    r = s.cli_result("--no-update-check", "-r", "HEAD", cwd=repo)
    assert "raw records but" not in r.out, f"typechange commit failed to load:\n{r.out}"

    tui = s.start("-r", "HEAD", cwd=repo, keep=True)  # keep the config written above
    tui.wait_for(r"Commit Message \([0-9a-f]+\)").expect("turn swap into a symlink")
    tui.expect(r"swap \[D\]").expect(r"swap \[A\]")
    tui.expect(r"1 ▌ plain file body").expect(r"1 ▌ target\.txt")
    tui.quit()
