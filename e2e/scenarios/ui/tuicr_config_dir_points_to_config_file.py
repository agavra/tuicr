#!/usr/bin/env python3
# TUICR_CONFIG_DIR contains config.toml directly and takes precedence over XDG_CONFIG_HOME.
from e2e import Scenario, because, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo = repos.git_repo(s.dir / "repo")
    config_dir = s.dir / "direct-config"
    repos.write(config_dir / "config.toml", "show_file_list = false\n")
    repos.write(s.dir / "xdg-config" / "tuicr" / "config.toml", "show_file_list = true\n")

    tui = s.start(
        "-r",
        "HEAD~2..HEAD",
        cwd=repo,
        env={
            "TUICR_CONFIG_DIR": str(config_dir),
            "XDG_CONFIG_HOME": str(s.dir / "xdg-config"),
        },
    )
    tui.wait_for("second line")
    with because("TUICR_CONFIG_DIR config.toml did not override XDG_CONFIG_HOME"):
        tui.reject("Files · 0/8")
    tui.keys(";e").wait_for("Files · 0/8")
    tui.quit()
