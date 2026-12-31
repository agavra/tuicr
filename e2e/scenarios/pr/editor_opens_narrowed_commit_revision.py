#!/usr/bin/env python3
# Covers audit finding s02-001: `e` on a PR narrowed to one commit opens the file at that commit, the revision the diff
# and the cursor's line number come from. It used to open the PR head's file.
import shutil

from e2e.core import E2E_DIR

from e2e import Scenario, scenario, wait_file


@scenario
def main(s: Scenario) -> None:
    s.dir.mkdir(parents=True, exist_ok=True)
    editor, argv = s.dir / "editor.sh", s.dir / "editor.argv"
    shutil.copy(E2E_DIR / "data" / "fake_editor.py", editor)
    editor.chmod(0o755)
    tui = s.pr_open(env={"EDITOR": str(editor)})
    tui.expect("second commit").keys(";k").keys("j", "Enter")  # narrow to bbbbbbb
    tui.wait_for(r"Commit Message \(bbbbbbb\)").wait_for("line from commit B")
    tui.keys(";l").cursor_on("line from commit B")
    mark = tui.forge_mark()
    tui.keys("e")
    opened = next(ln for ln in wait_file(argv).read_text().splitlines() if ln.startswith("FILE "))
    assert f"-pr1-{'b' * 40}/" in opened, f"the editor did not open the narrowed commit's revision: {opened}"
    tui.forge_expect(r"contents/README\.md\?ref=b{40}", since=mark)
    # Back on every commit, the PR head is the reviewed revision again.
    argv.unlink()
    tui.keys(";k").keys(")", ")").wait_gone(r"Commit Message \(").wait_for("new line")
    tui.keys(";l").cursor_on("new line").keys("e")
    opened = next(ln for ln in wait_file(argv).read_text().splitlines() if ln.startswith("FILE "))
    assert f"-pr1-{'2' * 40}/" in opened, f"the editor did not open the PR head's revision: {opened}"
    tui.quit()
