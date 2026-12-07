#!/usr/bin/env python3
# Regression related to #1006: --stdout :wq exports unresolved PR threads even without local drafts.
from e2e import TUICR_BIN, Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo = repos.pr_repo(s.dir / "repo")
    for variant, name in (("default", "empty"), ("threads_and_commits", "threads")):
        out = s.dir / f"{name}.txt"
        tui = s.start_cmd(
            ["sh", "-c", f"exec '{TUICR_BIN}' --no-update-check --stdout pr 1 >'{out}'"],
            cwd=repo,
            name=name,
            env={"E2E_VARIANT": variant},
        )
        tui.wait_for("PR Description", 20)
        if variant == "threads_and_commits":
            tui.wait_for("remote open thread")
        tui.cmd("wq").wait_exit()
        text = out.read_text()
        if variant == "default":
            assert text == "", f":wq printed an empty PR review: {text!r}"
        else:
            assert "remote open thread: please reword" in text, f":wq omitted the unresolved PR thread: {text!r}"
            assert "remote resolved thread: fine now" not in text, ":wq exported a resolved PR thread"
