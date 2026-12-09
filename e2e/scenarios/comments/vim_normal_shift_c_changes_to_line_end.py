#!/usr/bin/env python3
# With `comment_vim = true`, Normal-mode `C` deletes from the cursor to the end of the line and enters Insert mode.
from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo = repos.git_repo(s.dir / "repo")
    repos.write(s.dir / "config" / "tuicr" / "config.toml", "comment_vim = true\n")
    tui = s.start("-r", "HEAD~2..HEAD", cwd=repo, keep=True)
    tui.wait_for("Files · 0/8").keys("Escape")
    tui.cursor_on("4 ▌ second line")
    tui.keys("c").wait_for("INSERT")  # vim editor active
    tui.keys("keepme dropme").wait_for("keepme dropme")
    tui.keys("Escape").wait_for("NORMAL")
    tui.keys("0", "w", "C").wait_gone("dropme")
    tui.wait_for("INSERT")
    tui.keys("added").wait_for("keepme added")
    tui.keys("Escape").keys("Enter").keys("Enter")  # Normal mode: Enter arms, a second Enter saves
    tui.keys("m").wait_for("keepme")  # jump to the saved comment
    tui.save()
    assert s.session_comments() == ["keepme added"], f"`C` should replace `dropme` with `added`: {s.session_comments()}"
    tui.quit()
