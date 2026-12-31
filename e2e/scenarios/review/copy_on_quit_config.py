#!/usr/bin/env python3
# Covers #827 and the default ZZ/ZQ pair.
# - `copy_on_quit = "never"` saves and quits without copying (`:wq` and `ZZ`).
# - `copy_on_quit = "always"` copies the review and quits without asking (`:wq`).
# - Without the config: `ZZ` copies the review and quits; `ZQ` quits without copying.
# Every row keeps the comment and the reviewed mark, which are saved as they are made.
from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    for policy, keys in (
        ("never", ":wq"),
        ("never", "ZZ"),
        ("always", ":wq"),
        (None, "ZZ"),
        (None, "ZQ"),
    ):
        policy_tag = policy or "default"
        name = f"{s.name}_{policy_tag}_{keys.strip(':')}"
        d = s.path_of(name)
        repo = repos.git_repo(d / "repo")
        if policy is not None:
            repos.write(d / "config" / "tuicr" / "config.toml", f'copy_on_quit = "{policy}"\n')
        clip = s.fake_clipboard(name)
        tui = s.start("-r", "HEAD~2..HEAD", cwd=repo, name=name, keep=True)
        tui.wait_for("Files · 0/8").keys("Escape")
        tui.cursor_on("4 ▌ second line")
        tui.comment(f"note for {name}")
        tui.keys("r").wait_for("Files · 1/8")  # the unsaved part the quit has to write
        if keys == ":wq":
            tui.cmd("wq")
        else:
            tui.keys(keys)
        tui.wait_exit()  # no "Copy review to clipboard?" prompt holds it open
        assert s.session_reviewed("README.md", name), f"{keys} did not save the session under {policy_tag!r}"
        assert s.session_comments(name) == [f"note for {name}"], s.session_comments(name)
        # expect a copy iff explicit always or default-ZZ (ZZ copies by default); explicit never and default-ZQ do not.
        expect_copy = policy == "always" or (policy is None and keys == "ZZ")
        if expect_copy:
            assert f"note for {name}" in clip.text(), f"{policy_tag}/{keys} did not copy the review"
        else:
            assert not clip.copied, f"{policy_tag}/{keys} still copied the review"
