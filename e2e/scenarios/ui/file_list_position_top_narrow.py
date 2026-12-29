#!/usr/bin/env python3
# Covers #1118 / PR #1125: `file_list_position = "top"` keeps the file list visible on startup in a
# narrow 60-column split (exempt from the 100-column side-panel auto-hide) above a full-width diff,
# while still honoring explicit `show_file_list = false`.
from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo = repos.git_repo(s.dir / "repo")
    repos.write(
        s.dir / "config" / "tuicr" / "config.toml",
        'file_list_position = "top"\n',
    )
    tui = s.start("-r", "HEAD~2..HEAD", cwd=repo, cols=60, rows=28, keep=True)
    tui.wait_for("second line")
    scr = tui.screen()
    lines = scr.split("\n")
    file_rows = [idx for idx, ln in enumerate(lines) if "Files · 0/8" in ln]
    assert file_rows, f"file list was hidden on 60-column startup with file_list_position = top\n{scr}"
    diff_rows = [idx for idx, ln in enumerate(lines) if "second line" in ln]
    assert diff_rows, f"diff content not rendered\n{scr}"
    assert file_rows[0] < diff_rows[0], f"file list row {file_rows[0]} is not above diff row {diff_rows[0]}\n{scr}"
    # Verify explicit show_file_list = false is still honored with file_list_position = "top".
    tui.quit()

    hidden = s.name + "_hidden"
    repos.write(
        s.path_of(hidden) / "config" / "tuicr" / "config.toml",
        'file_list_position = "top"\nshow_file_list = false\n',
    )
    tui2 = s.start("-r", "HEAD~2..HEAD", name=hidden, cwd=repo, cols=60, rows=28, keep=True)
    tui2.wait_for("second line").reject("Files · 0/8")
    tui2.quit()
