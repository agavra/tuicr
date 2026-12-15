#!/usr/bin/env python3
# `ZZ` copies the review and quits; `ZQ` quits without copying. Both keep the comment and the reviewed mark, which are
# saved as they are made.
from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    for k in ("ZZ", "ZQ"):
        name = f"{s.name}_{k}"
        d = s.path_of(name)
        repo = repos.git_repo(d / "repo")
        clip = s.fake_clipboard(name)
        tui = s.start("-r", "HEAD~2..HEAD", cwd=repo, name=name)
        tui.wait_for("Files · 0/8").keys("Escape")
        tui.cursor_on("4 ▌ second line")
        tui.comment(f"note for {k}")
        tui.keys("r").wait_for("Files · 1/8")
        tui.keys(k)
        tui.wait_exit()
        assert s.session_reviewed("README.md", name), f"{k} lost the reviewed mark"
        assert s.session_comments(name) == [f"note for {k}"], f"{k} lost the comment"
        if k == "ZZ":
            assert "note for ZZ" in clip.text(), "ZZ did not copy the review"
        else:
            assert not (d / "clipboard.txt").exists(), "ZQ copied the review"
