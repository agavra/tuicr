#!/usr/bin/env python3
# Review handoff PR: a bound action passes the saved session to a helper and keeps the TUI open.
import json
import shlex

from e2e import Scenario, because, pr_comment, repos, scenario, wait_file


@scenario
def main(s: Scenario) -> None:
    helper = s.dir / "review helper"
    output = s.dir / "arguments"
    repos.write(helper, f'#!/bin/sh\nprintf "%s\\n" "$@" > {shlex.quote(str(output))}\n')
    helper.chmod(0o700)
    repos.write(
        s.dir / "config/tuicr/config.toml",
        f'handoff_program = {json.dumps(str(helper))}\n[keys.normal]\n"<leader>aa" = "handoff"\n',
    )
    tui = s.diff(keep=True)
    tui.cursor_on("4 ▌ second line").comment("private draft")
    assert not output.exists(), "saving a comment launched the helper"
    tui.keys(";aa")
    with because("the bound handoff did not launch the review helper"):
        slug, head, author, path = wait_file(output).read_text().splitlines()
    assert slug and not head, "local review should have a slug and no PR head"
    comments = json.loads(s.cli("review", "comments", "--session", path))
    assert [(c["author"], c["content"]) for c in comments] == [(author, "private draft")]
    tui.keys("?").wait_for("Esc to close").keys("Escape")
    tui.quit()

    output.unlink()
    name = f"{s.name}_pr"
    repos.write(s.path_of(name) / "config/tuicr/config.toml", f"handoff_program = {json.dumps(str(helper))}\n")
    tui = s.pr_open(name=name, keep=True)
    pr_comment(tui, "unsubmitted feedback")
    tui.cmd("handoff")
    slug, head, author, path = wait_file(output).read_text().splitlines()
    assert slug == "gh:octo/demo/pr/1" and head == "2" * 40, (slug, head)
    comments = json.loads(s.cli("review", "comments", "--session", path, name=name))
    assert [(c["author"], c["content"]) for c in comments] == [(author, "unsubmitted feedback")]
    assert not tui.posts(), "handoff submitted the review"
    tui.quit()
