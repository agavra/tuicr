#!/usr/bin/env python3
# `[forge] gitlab_diff_page_size`: some self-hosted GitLab instances answer GET .../merge_requests/:iid/diffs with
# HTTP 500 whenever `per_page` is above a limit (seen at 30 on GitLab 17.7 CE), whatever the size of the MR. With the
# default page size the MR fails to open, and the error names the key. With the key set, tuicr pages /diffs at that size
# and joins the pages, so a diff longer than one page is opened in full. (#1056)
import json

from e2e import Scenario, grep, repos, scenario

URL = "https://gitlab.com/octo/demo.git"
DIFFS = [
    {
        "old_path": "README.md",
        "new_path": "README.md",
        "new_file": False,
        "renamed_file": False,
        "deleted_file": False,
        "diff": "@@ -1,2 +1,2 @@\n # demo\n-old line\n+paged line\n",
    },
    {
        "old_path": "src/greet.rs",
        "new_path": "src/greet.rs",
        "new_file": True,
        "renamed_file": False,
        "deleted_file": False,
        "diff": '@@ -0,0 +1,3 @@\n+pub fn greet() {\n+    println!("from page two");\n+}\n',
    },
]


@scenario
def main(s: Scenario) -> None:
    diffs = s.dir / "diffs.json"
    repos.write(diffs, json.dumps(DIFFS))
    env = {"E2E_GL_DIFFS": str(diffs), "E2E_GL_DIFFS_MAX_PER_PAGE": "1"}
    repo = repos.pr_repo(s.dir / "repo", origin=URL)

    # default page size: the server rejects it and the MR does not open; the error says which key to set
    r = s.cli_result("--no-update-check", "pr", "1", cwd=repo, env=env)
    assert r.rc == 1, f"expected exit 1, got {r.rc}\n{r.out}"
    assert grep("HTTP 500", r.out), f"the server error is not shown:\n{r.out}"
    assert grep(r"gitlab_diff_page_size", r.out), f"the error does not name the setting:\n{r.out}"

    # page size 1: one file per page, so both files arrive only if paging goes past a full page
    repos.write(s.dir / "config" / "tuicr" / "config.toml", "[forge]\ngitlab_diff_page_size = 1\n")
    tui = s.start("pr", "1", cwd=repo, env=env, keep=True)
    tui.wait_for("README.md").expect("greet.rs")
    tui.reject("Unknown config key")
    calls = tui.forge_calls(where=lambda c: "/merge_requests/1/diffs?" in " ".join(c["argv"]))
    asked = [a for c in calls for a in c["argv"] if "/diffs?" in a and "per_page=1&" in a]
    assert [a.rsplit("page=", 1)[1] for a in asked] == ["1", "2", "3"], f"unexpected /diffs paging: {asked}"
    tui.quit()
