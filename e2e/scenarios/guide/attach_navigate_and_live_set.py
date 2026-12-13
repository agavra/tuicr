#!/usr/bin/env python3
# Guided review: `--guide` orders the file list into sections with an overview panel, `;]` steps to a section,
# `;r` marks a whole section reviewed, and `tuicr review guide set` swaps the guide in a running TUI.
import json

from e2e.flows import open_review

from e2e import Scenario, scenario

GUIDE = {
    "title": "Startup guide",
    "intent": "Walk the demo change.",
    "sections": [
        {
            "title": "Core code",
            "overview": "The library and its entry point.",
            "diffs": [
                {"file": "src/lib.rs", "summary": "Library function"},
                {"file": "src/main.rs", "summary": "Entry point"},
            ],
        },
        {"title": "Docs", "overview": "Readme wording.", "diffs": [{"file": "README.md", "summary": "Intro"}]},
    ],
}


@scenario
def main(s: Scenario) -> None:
    s.dir.mkdir(parents=True, exist_ok=True)
    guide = s.dir / "guide.json"
    guide.write_text(json.dumps(GUIDE))
    tui = open_review(s, "-r", "HEAD~2..HEAD", "--guide", str(guide)).wait_for("Files · 0/8").keys("Escape")

    tui.wait_for("1. Core code")
    tui.wait_for("2. Docs")
    tui.wait_for("Not in the guide")
    tui.wait_for("Walk the demo change.")

    tui.type(";]")
    tui.wait_for("section 1/3")
    tui.wait_for("The library and its entry point.")
    tui.wait_for("Library function")

    tui.type(";r")
    tui.wait_for("Section reviewed: Core code")
    tui.wait_for("Files · 2/8")
    tui.wait_for("Readme wording.")  # moved on to the next unfinished section

    repo = s.dir / "repo"
    active = [x["slug"] for x in json.loads(s.cli("review", "list", "--repo", repo)) if x.get("active")]
    assert active, "no active session"
    agent_guide = dict(GUIDE, title="Agent guide", sections=GUIDE["sections"][:1])
    (s.dir / "agent.json").write_text(json.dumps(agent_guide))
    out = json.loads(s.cli("review", "guide", "set", "--repo", repo, "--session", active[0], s.dir / "agent.json"))
    assert out["sections"] == 1 and out["missingFiles"] == [], out
    tui.wait_for("Agent guide", 15)
    tui.wait_gone("2. Docs")
    tui.quit()
