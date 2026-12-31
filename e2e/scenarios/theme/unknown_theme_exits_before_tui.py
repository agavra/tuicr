#!/usr/bin/env python3
# `--theme <unknown>` fails at startup (exit 2, lists the bundled themes) without opening the TUI; a valid `--theme`
# beats an unknown `theme` in config.toml (the TUI shows the same colours as `--theme nord-dark` with no config).
# Also covers slop audit s08-003: a bundled `--theme` needs no theme directory. Outside a repository and without HOME
# or XDG_CONFIG_HOME, a bundled name stops at the repository error (exit 1) without complaining about the theme
# directory, while an unknown name still reports that problem (exit 2).
from e2e import Scenario, Tui, grep, repos, scenario

ROWS = (1, 40)  # header, file tree and diff; not the status line (it may carry a startup warning)
NO_HOME = {"HOME": "", "XDG_CONFIG_HOME": ""}


def nord_colours(s: Scenario, name: str, config: str | None) -> int:
    if config is not None:
        repos.write(s.path_of(name) / "config" / "tuicr" / "config.toml", config)
    tui: Tui = s.start("--theme", "nord-dark", "-r", "HEAD~2..HEAD", cwd=s.dir / "repo", name=name, keep=True)
    h = tui.wait_for("Files · 0/8").keys("Escape").settle().colors_hash(ROWS)
    tui.quit()
    return h


@scenario
def main(s: Scenario) -> None:
    (s.dir / "config" / "tuicr").mkdir(parents=True)
    repo = repos.git_repo(s.dir / "repo")
    res = s.cli_result("--no-update-check", "--theme", "nosuch-theme", cwd=repo)
    assert res.rc == 2, f"exit status {res.rc}, expected 2\n{res.out}"
    assert grep("Unknown theme 'nosuch-theme'", res.out) and grep("nord-dark", res.out), (
        f"no theme error with the bundled list:\n{res.out}"
    )
    with_bad_config = nord_colours(s, s.name, 'theme = "also-missing"\n')
    reference = nord_colours(s, s.name + "_ref", None)
    # control: without --theme the same screen looks different, so equal hashes above mean nord-dark won
    plain = s.start("-r", "HEAD~2..HEAD", cwd=repo, name=s.name + "_plain")
    default = plain.wait_for("Files · 0/8").keys("Escape").settle().colors_hash(ROWS)
    plain.quit()
    assert default != reference, "precondition: nord-dark colours the screen like the default theme"
    assert with_bad_config == reference, "--theme nord-dark did not win over the unknown theme in config.toml"

    # s08-003: outside a repository with no HOME/XDG_CONFIG_HOME, a bundled theme must not need the theme directory;
    # tuicr stops at the repository error instead. An unknown name still reports the missing theme directory.
    plain_dir = repos.fresh(s.dir / "plain")
    r = s.cli_result(
        "--no-update-check", "--theme", "nord-dark", cwd=plain_dir, env=NO_HOME, name=s.name + "_nohome_bundled"
    )
    assert not grep("theme directory", r.out), f"a bundled theme needed the theme directory (exit {r.rc}):\n{r.out}"
    assert r.rc == 1 and grep("Not a repository", r.out), f"expected the repository error, got {r.rc}:\n{r.out}"
    r = s.cli_result(
        "--no-update-check", "--theme", "nosuch-theme", cwd=plain_dir, env=NO_HOME, name=s.name + "_nohome_unknown"
    )
    assert r.rc == 2 and grep("Could not determine theme directory", r.out), f"unknown theme: {r.rc}\n{r.out}"
