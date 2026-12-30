#!/usr/bin/env python3
# Covers 10WH win-long-lines: a minified line is not syntax highlighted (syntect took seconds per frame on it), the
# lines around it still are, and horizontal scroll still reaches its end. Baseline colours the long line's tokens.
import os
import re

from e2e import Scenario, because, repos, scenario, wait_cmd


def fg_colours(screen: str, text: str) -> set[str]:
    """Foreground colours (38;2;r;g;b) used on the screen line holding `text`."""
    line = next((ln for ln in screen.split("\n") if text in re.sub(r"\x1b\[[0-9;]*m", "", ln)), "")
    return set(re.findall(r"38;2;[0-9]+;[0-9]+;[0-9]+", line))


def code_colours(screen: str, code: str) -> set[str]:
    """Foreground SGR of each cell showing `code`, from where its first 12 characters appear to where it stops."""
    for line in screen.split("\n"):
        cells: list[tuple[str, str]] = []
        fg = ""
        for sgr, char in re.findall(r"\x1b\[([0-9;]*)m|([^\x1b])", line):
            if char:
                cells.append((char, fg))
                continue
            params = iter(sgr.split(";"))
            for p in params:
                if p in ("", "0", "39"):
                    fg = ""
                elif p in ("38", "48"):
                    kind = next(params)
                    value = [next(params) for _ in range(3 if kind == "2" else 1)]
                    if p == "38":
                        fg = ";".join([p, kind, *value])
                elif p.isdigit() and (30 <= int(p) <= 37 or 90 <= int(p) <= 97):
                    fg = p
        plain = "".join(char for char, _ in cells)
        start = plain.find(code[:12])
        if start >= 0:
            shown = len(os.path.commonprefix([plain[start:], code]))
            return {colour for _, colour in cells[start : start + shown]}
    return set()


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
    long_line = code_colours(screen, source("new").split("\n")[1])
    with because(f"the long line is still syntax highlighted: {sorted(long_line)}"):
        assert len(long_line) == 1, screen
    tui.type("3000l")
    with because("horizontal scroll did not reach the end of the long line"):
        tui.wait_for("TAILMARK")
    tui.quit()
