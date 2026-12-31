#!/usr/bin/env python3
# Covers PR 4 (s06-028): fetching a missing patch set leaves tracking refs and tags untouched.
from e2e.forge import gerrit_serve

from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    source, url = gerrit_serve(s, "root")
    ref = "refs/changes/01/1/1"
    repos.git(source, "update-ref", ref, "HEAD")
    repos.git(source, "tag", "remote-patch-tag")
    repo = repos.pr_repo(s.dir / "checkout", origin="ssh://gerrit.example.test:29418/proj")
    repos.git(repo, "config", "--add", "remote.origin.fetch", "+refs/changes/*:refs/remotes/origin/changes/*")
    repos.git(repo, "config", "remote.origin.tagOpt", "--tags")
    ssh = repos.write(s.dir / "local-ssh", '#!/bin/sh\nexec git upload-pack "$E2E_PATCH_REPO"\n')
    ssh.chmod(0o755)
    env = {"GERRIT_URL": url, "GIT_SSH": str(ssh), "GIT_SSH_VARIANT": "simple", "E2E_PATCH_REPO": str(source)}
    # The simple SSH variant cannot accept an explicit port.
    repos.git(repo, "remote", "set-url", "origin", "git@gerrit.example.test:proj")
    tui = s.start("pr", "1", cwd=repo, env=env)
    tui.wait_for(r"a\.txt")
    assert repos.git(repo, "rev-parse", "FETCH_HEAD") == repos.git(source, "rev-parse", "HEAD")
    assert not repos.git(repo, "for-each-ref", "refs/remotes/origin/changes"), "Gerrit fetch updated a tracking ref"
    assert not repos.git(repo, "tag", "--list"), "Gerrit fetch imported a tag"
    tui.quit()
