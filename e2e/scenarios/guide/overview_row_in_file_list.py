#!/usr/bin/env python3
# Guided review: the file list starts with an Overview row, and Enter on it brings back the guide's intent and
# section list from anywhere in the review.
import json

from e2e.flows import open_review

from e2e import Scenario, scenario

GUIDE = {
    "title": "Startup guide",
    "intent": "Walk the demo change.",
    "sections": [
        {"title": "Core code", "overview": "The library.", "diffs": [{"file": "src/lib.rs", "summary": "Library"}]},
        {"title": "Docs", "overview": "Readme wording.", "diffs": [{"file": "README.md", "summary": "Intro"}]},
    ],
}


@scenario
def main(s: Scenario) -> None:
    s.dir.mkdir(parents=True, exist_ok=True)
    guide = s.dir / "guide.json"
    guide.write_text(json.dumps(GUIDE))
    tui = open_review(s, "-r", "HEAD~2..HEAD", "--guide", str(guide)).wait_for("Files · 0/8").keys("Escape")

    tui.wait_for("Overview  3 sections")
    tui.type(";]")
    tui.type(";]")
    tui.wait_for("section 2/3")
    tui.wait_gone("Walk the demo change.")

    tui.type(";h").type("g").keys("Enter")
    tui.wait_for("Walk the demo change.")
    tui.wait_gone("section 2/3")
    tui.quit()
