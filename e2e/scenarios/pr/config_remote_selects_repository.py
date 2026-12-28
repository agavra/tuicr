#!/usr/bin/env python3
# Covers #1111: the `remote` config key is the default of `--remote`. `origin` (octo/demo) is a fork of upstream/demo;
# with `remote = "origin"`, `tuicr pr` and the PR selector use the fork without looking up its parent. `--repo-url` and
# `--remote` still win, and a checkout without the configured remote keeps the fork-parent default.
from e2e import Scenario, Tui, repos, scenario


def pr_repos(tui: Tui, verb: str) -> set[str]:
    calls = [c["argv"] for c in tui.forge_calls() if c["argv"][:2] == ["pr", verb]]
    return {argv[argv.index("--repo") + 1] for argv in calls}


@scenario
def main(s: Scenario) -> None:
    repo = repos.pr_repo(s.dir / "repo")
    repos.git(repo, "remote", "add", "other", "https://github.com/other/demo.git")
    config = s.dir / "config" / "tuicr" / "config.toml"

    def check_open(what: str, expected: str, *args: str) -> Tui:
        tui = s.start("pr", "1", *args, cwd=repo, keep=True, env={"E2E_VARIANT": "fork_parent"})
        tui.wait_for("Add greeting and tweak README")
        opened = pr_repos(tui, "view")
        assert opened == {expected}, f"{what}: `tuicr pr 1` opened the PR on {opened}, not {expected}"
        return tui

    repos.write(config, 'remote = "origin"\n')
    tui = check_open("remote = origin", "octo/demo")
    assert not tui.forge_count('"api", "repos/octo/demo", "--jq"'), "the fork parent was looked up"
    tui.quit()

    tui = s.start(cwd=repo, keep=True, env={"E2E_VARIANT": "fork_parent"})
    tui.wait_for("Pull Requests").settle().keys("Tab").wait_for("Add greeting and tweak README")
    listed = pr_repos(tui, "list")
    assert listed == {"octo/demo"}, f"the PR selector listed {listed}, not octo/demo"
    tui.quit()

    check_open("--remote over config", "other/demo", "--remote", "other").quit()
    check_open("--repo-url over config", "other/demo", "--repo-url", "https://github.com/other/demo").quit()

    repos.write(config, 'remote = "absent"\n')
    check_open("remote missing from the checkout", "upstream/demo").quit()
