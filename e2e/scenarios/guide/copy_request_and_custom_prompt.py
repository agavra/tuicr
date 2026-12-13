#!/usr/bin/env python3
# Guided review: `;G` copies a request for an agent to write a guide (the review's files, `[guide] prompt` in place
# of the default instructions, the fixed JSON rules, and the `tuicr review guide set` command), and the guide the
# agent attaches with that command shows up in the open TUI.
import json

from e2e.flows import open_review

from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repos.write(
        s.path_of(s.name) / "config" / "tuicr" / "config.toml", '[guide]\nprompt = "Group by user-facing feature."\n'
    )
    clip = s.fake_clipboard()
    tui = open_review(s, keep=True).wait_for("Files · 0/8").keys("Escape")

    tui.type(";G")
    tui.wait_for("Guide request copied")
    request = clip.text()
    assert "- src/lib.rs\n" in request and "- README.md\n" in request, request
    assert "Group by user-facing feature.\n\nEvery file must appear exactly once" in request, request
    assert "2-8 sections" not in request, request
    assert "tuicr review guide set --session" in request, request

    slug = request.split("## Session: ", 1)[1].split("\n", 1)[0]
    guide = {
        "title": "Agent guide",
        "intent": "Pasted.",
        "sections": [{"title": "Lib", "overview": "", "diffs": [{"file": "src/lib.rs", "summary": "Library"}]}],
    }
    (s.dir / "guide.json").write_text(json.dumps(guide))
    s.cli("review", "guide", "set", "--repo", s.dir / "repo", "--session", slug, s.dir / "guide.json")
    tui.wait_for("Agent guide", 15)
    tui.wait_for("1. Lib")
    tui.quit()
