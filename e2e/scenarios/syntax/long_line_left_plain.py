#!/usr/bin/env python3
# Covers 10WH win-long-lines: a minified line is not syntax highlighted (syntect took seconds per frame on it), the
# lines around it still are, and horizontal scroll still reaches its end. Baseline colours the long line's tokens.
import re

from e2e import Scenario, because, repos, scenario, wait_cmd


def fg_colours(screen: str, text: str) -> set[str]:
    """Foreground colours (38;2;r;g;b) used on the screen line holding `text`."""
    line = next((ln for ln in screen.split("\n") if text in re.sub(r"\x1b\[[0-9;]*m", "", ln)), "")
    return set(re.findall(r"38;2;[0-9]+;[0-9]+;[0-9]+", line))


def source(tag: str) -> str:
    minified = "".join(f'const v{i}="{tag}{i}";' for i in range(600))
    return f'const short{tag}="s";\n{minified}/*TAILMARK*/\nconst after{tag}="a";\n'


@scenario
def main(s: Scenario) -> None:
    r = repos.empty_repo(s.dir / "repo")
    repos.write(r / "app.min.js", source("old"))
    repos.git(r, "add", "-A")
    repos.git(r, "commit", "-qm", "one")
    repos.write(r / "app.min.js", source("new"))
    repos.git(r, "commit", "-qam", "two")
    tui = s.start("-r", "HEAD~1..HEAD", cwd=r)
    tui.wait_for("Files · 0/2").keys("Escape")
    tui.cmd("diff")
    tui.wait_for('const afternew="a"')

    def highlighted() -> bool:
        return len(fg_colours(tui.screen(colors=True), 'const afternew="a"')) > 2

    with because("the line after the long one lost its syntax highlighting"):
        wait_cmd(10, highlighted)
    screen = tui.screen(colors=True)
    long_line = fg_colours(screen, 'const v0="new0"')
    with because(f"the long line is still syntax highlighted: {sorted(long_line)}"):
        assert long_line and len(long_line) < len(fg_colours(screen, 'const afternew="a"')), screen
    tui.type("3000l")
    with because("horizontal scroll did not reach the end of the long line"):
        tui.wait_for("TAILMARK")
    tui.quit()
