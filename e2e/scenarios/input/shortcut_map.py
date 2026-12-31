#!/usr/bin/env python3
# Covers #585: use Cyrillic shortcuts for a custom leader sequence and Vim editing, keeping typed text literal.
from e2e import Scenario, because, repos, scenario

CONFIG = """\
leader = '"'
shortcut_map = ["бчсшваодЭу", ',xcidfjl"e']
comment_vim = true

[keys.normal]
"<leader>x" = "toggle-file-list"
"""


@scenario
def main(s: Scenario) -> None:
    repo = repos.git_repo(s.dir / "repo")
    repos.write(s.dir / "config" / "tuicr" / "config.toml", CONFIG)
    tui = s.start("-r", "HEAD~2..HEAD", cwd=repo, keep=True)
    tui.wait_for("Files · 0/8").keys("Escape")
    with because("Cyrillic Эч did not run the configured <leader>x binding"):
        tui.type("Эч").wait_gone("Files · 0/8")
    with because("Cyrillic Эу did not run the default <leader>e binding"):
        tui.type("Эу").wait_for("Files · 0/8")

    tui.cursor_on("4 ▌ second line")
    tui.type("с").wait_for("INSERT").type('aоb"jc"бчсш').wait_for('aоb"jc"бчсш')
    tui.keys("Escape").wait_gone("INSERT")
    tui.type("0вао")  # df followed by literal Cyrillic о, which would map to the later j
    with because("df deleted through the wrong character"):
        tui.wait_for('b"jc"бчсш')
    with because('the shifted Э did not finish ci"'):
        tui.type("0ддсшЭ").wait_for("INSERT").type("ч")
    tui.keys("C-s").wait_for("^ NORMAL ")
    tui.save()
    assert s.session_comments() == ['b"ч"бчсш'], f"unexpected comment: {s.session_comments()}"
    tui.quit()
