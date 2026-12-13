#!/usr/bin/env python3
# Guided review: a section lists its docs and tests after its code under labelled rows (Docs, Tests), Enter on a label
# jumps to its first file, whose diff title carries a [docs] tag, and `:set nerdfont!` swaps tags for Nerd Font icons.
import json

from e2e.flows import open_review

from e2e import Scenario, scenario

GUIDE = {
    "title": "Startup guide",
    "intent": "Walk the demo change.",
    "sections": [
        {
            "title": "Core code",
            "overview": "The library and its readme.",
            "diffs": [
                {"file": "README.md", "summary": "Intro"},
                {"file": "src/lib.rs", "summary": "Library"},
            ],
        },
    ],
}


@scenario
def main(s: Scenario) -> None:
    s.dir.mkdir(parents=True, exist_ok=True)
    guide = s.dir / "guide.json"
    guide.write_text(json.dumps(GUIDE))
    tui = open_review(s, "-r", "HEAD~2..HEAD", "--guide", str(guide)).wait_for("Files · 0/8").keys("Escape")

    tui.wait_for("  Docs 1")
    tui.wait_for("2 sections")

    tui.type(";]")
    tui.wait_for("Library")
    tui.type(";h").type("j").keys("Enter")
    tui.wait_for("README.md  Intro")
    tui.wait_for(r"README\.md \[docs\] ─")

    tui.keys(":set nerdfont!", "Enter")
    tui.wait_for("README.md \uf0f6 ─")
    tui.wait_for("\uf0f6 Docs 1")
    tui.quit()
