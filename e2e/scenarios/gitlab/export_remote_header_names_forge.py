#!/usr/bin/env python3
# Covers #1096. Export of a GitLab merge request: the heading above unresolved remote threads names the PR's forge
# (`## Existing GitLab Comments`), not a hard-coded `## Existing GitHub Comments`.
# Baseline: every forge's export said `## Existing GitHub Comments`.
from e2e import Scenario, pr_comment, scenario

DISCUSSIONS = """\
[{"id":"open","individual_note":false,"notes":[{"id":21,"body":"GL-OPEN-THREAD please reword",
   "author":{"username":"carol"},"resolved":false,"system":false,
   "position":{"position_type":"text","head_sha":"2222222222222222222222222222222222222222","new_path":"src/greet.rs","new_line":2}}]}]
"""


@scenario
def main(s: Scenario) -> None:
    s.dir.mkdir(parents=True, exist_ok=True)
    disc = s.dir / "disc.json"
    disc.write_text(DISCUSSIONS)
    clipboard = s.fake_clipboard()
    tui = s.forge_open("https://gitlab.com/octo/demo.git", env={"E2E_GL_DISCUSSIONS": str(disc)})
    pr_comment(tui, "export this gl draft")
    tui.cmd("clip")
    clipboard.text()  # waits for the copy
    clip = clipboard.path.read_bytes().decode()  # bytes: read_text would normalise CRLF
    lines = clip.splitlines()
    assert "## Local tuicr Comments" in lines, f"export lacks the local comments heading:\n{clip}"
    assert "## Existing GitLab Comments" in lines, f"export lacks the GitLab remote-thread heading:\n{clip}"
    assert "## Existing GitHub Comments" not in lines, f"GitLab export names GitHub in the remote heading:\n{clip}"
    remote = lines.index("## Existing GitLab Comments")
    assert lines.index("## Local tuicr Comments") < remote, f"the remote section is not after the local one:\n{clip}"
    assert any("GL-OPEN-THREAD please reword" in ln for ln in lines[remote:]), (
        f"the unresolved GitLab thread is not listed under its heading:\n{clip}"
    )
    tui.quit()
