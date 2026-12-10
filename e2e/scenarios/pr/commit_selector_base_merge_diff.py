#!/usr/bin/env python3
# #1024: the base branch merged into the PR branch. Selecting a commit range that holds the merge commit must diff only
# what the PR side changed; the range diff from the local checkout used to list everything the merge brought in.
import json

from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo = repos.pr_repo(s.dir / "repo")
    base = repos.git(repo, "rev-parse", "HEAD")
    repos.git(repo, "checkout", "-qb", "feature")
    repos.write(repo / "src/greet.rs", "pub fn greet() {}\n")
    repos.git(repo, "add", "-A")
    repos.git(repo, "commit", "-qm", "Add greeting")
    first = repos.git(repo, "rev-parse", "HEAD")
    repos.git(repo, "checkout", "-q", "-b", "main-moves", base)
    repos.write(repo / "from_main.txt", "landed on main\n")
    repos.git(repo, "add", "-A")
    repos.git(repo, "commit", "-qm", "Main moves on")
    # a forge reports the base branch tip, which holds everything the merge brings in
    base_tip = repos.git(repo, "rev-parse", "HEAD")
    repos.git(repo, "checkout", "-q", "feature")
    repos.git(repo, "merge", "-q", "--no-ff", "-m", "Merge main into feature", "main-moves")
    head = repos.git(repo, "rev-parse", "HEAD")

    variant = s.dir / "variant"
    variant.mkdir(parents=True, exist_ok=True)
    commits = [(first, "Add greeting"), (head, "Merge main into feature")]
    author = {"name": "alice", "email": "alice@example.invalid", "date": "2026-01-02T03:04:05Z"}
    (variant / "commits.json").write_text(
        json.dumps([{"sha": sha, "commit": {"message": msg, "author": author}} for sha, msg in commits])
    )
    env = {"E2E_BASE_OID": base_tip, "E2E_HEAD_OID": head, "E2E_VARIANT": str(variant)}
    tui = s.start("pr", "1", cwd=repo, env=env)
    tui.expect("Merge main into feature").expect("Add greeting")
    tui.keys(";k")
    # the newest commit is the merge: selecting it alone is a one-commit range holding a merge commit
    tui.keys("Enter")
    tui.wait_for(r"Commit Message \(" + head[:7] + r"\)")
    # the merge brought from_main.txt in from the base branch; it is not part of the PR
    tui.reject("from_main", 2)
    # the older commit plus the merge: the commit's own file shows, still without the base branch's
    tui.keys(";k").keys("j", "Space").wait_for("▣.*Add greeting")
    tui.wait_for("greet.rs")
    tui.reject("from_main", 2)
    tui.quit()
