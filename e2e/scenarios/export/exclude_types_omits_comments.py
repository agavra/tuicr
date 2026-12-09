#!/usr/bin/env python3
# Covers #1046: `[export] exclude_types` leaves the listed comment types (and untyped comments, via "none") out of
# `:clip`: a review holding only excluded comments has nothing to export, and once a kept comment exists the export
# lists only it and the legend names only its type.
from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo = repos.git_repo(s.dir / "repo")
    repos.write(
        s.dir / "config/tuicr/config.toml",
        """comment_types = [
  { id = "agent", definition = "for the agent" },
  { id = "pr", definition = "for the PR owner" },
]

[export]
exclude_types = ["pr", "none"]
""",
    )
    clipboard = s.fake_clipboard()
    tui = s.start("-r", "HEAD~2..HEAD", cwd=repo, keep=True)
    tui.wait_for("Files · 0/8").keys("Escape")

    tui.cursor_on("4 ▌ second line")
    tui.keys("c").wait_for(r"Add \[AGENT\]")
    tui.keys("Tab").wait_for(r"Add \[PR\]")
    tui.type("owner only").keys("Enter")
    tui.wait_saved_comment("owner only")
    tui.keys("g").cursor_on("3   first line")
    tui.keys("C").wait_for(r"\[AGENT\]")
    tui.keys("Tab", "Tab").wait_for("Comment type: none")
    tui.type("untyped aside").keys("Enter")
    tui.wait_saved_comment("untyped aside")

    tui.cmd("clip").wait_for("No comments to export|Review copied to clipboard")
    assert not clipboard.copied, f"excluded comments were exported:\n{clipboard.path.read_text()}"

    tui.cursor_on(r"1 ▌ pub fn a\(\) -> u32 \{ 2 \}")
    tui.keys("c").wait_for(r"Add \[AGENT\]")
    tui.type("fix this").keys("Enter")
    tui.wait_saved_comment("fix this")
    tui.cmd("clip").wait_for("Review copied to clipboard")
    text = clipboard.text()
    items = [line for line in text.split("\n") if line[:1].isdigit()]
    assert items == ["1. **[AGENT]** `src/lib.rs:1` - fix this"], f"export does not list only the kept comment:\n{text}"
    legend = [line for line in text.split("\n") if line.startswith("Comment types:")]
    assert legend == ["Comment types: AGENT (for the agent)"], f"legend names an excluded type: {legend}\n{text}"
    tui.quit()
