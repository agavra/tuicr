#!/usr/bin/env python3
# Covers slop audit s08-002: the `:theme` picker offered a directory and a malformed file named `*.toml`, which
# cannot be loaded, and a second row for a local theme named like a bundled one, which always loads the bundled theme.
import re

from e2e import E2E_DIR, Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    themes = s.dir / "config" / "tuicr" / "themes"
    teal = re.sub(r"(?m)^syntax_theme.*", "", (E2E_DIR.parent / "examples" / "tuicr-teal.toml").read_text())
    repos.write(themes / "nord-zz-local.toml", teal)
    repos.write(themes / "nord-dark.toml", teal)
    (themes / "nord-zz-folder.toml").mkdir()
    repos.write(themes / "nord-zz-broken.toml", "bg_highlight = \n")
    repo = repos.git_repo(s.dir / "repo")
    tui = s.start("-r", "HEAD~2..HEAD", cwd=repo, keep=True)  # keep the themes written above
    tui.wait_for("Files · 0/8").keys("Escape")
    tui.cmd("theme").wait_for("Switch Theme")
    tui.keys("/").type("nord").keys("Enter").wait_for("nord-zz-local")
    offered = re.findall(r"│(nord[\w-]*) ", tui.screen())
    unloadable = {"nord-zz-folder", "nord-zz-broken"} & set(offered)
    assert offered.count("nord-dark") == 1 and not unloadable, f"the picker offers {offered}"
    tui.keys("Escape").wait_gone("Switch Theme")
    tui.quit()
