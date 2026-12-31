"""Cell colours of a screen captured with colours (`Tui.screen(colors=True)`, i.e. `capture-pane -e`)."""

from __future__ import annotations

import re

SGR = re.compile(r"\x1b\[([0-9;]*)m")


def plain(line: str) -> str:
    """The row without its SGR sequences."""
    return SGR.sub("", line)


def cells(line: str) -> list[tuple[str, str, str]]:
    """Each printed character of a row as (character, foreground, background): the SGR parameters it is drawn with,
    e.g. "38;2;1;2;3" or "44" ("" = default)."""
    out: list[tuple[str, str, str]] = []
    fg = bg = ""
    pos = 0
    for m in SGR.finditer(line + "\x1b[m"):
        out.extend((ch, fg, bg) for ch in line[pos : m.start()])
        pos = m.end()
        params = iter(m.group(1).split(";"))
        for p in params:
            if p in ("38", "48", "58"):  # extended colour: `2;r;g;b` or `5;n` follows (58 = underline, ignored)
                kind = next(params)
                value = ";".join([p, kind, *(next(params) for _ in range(3 if kind == "2" else 1))])
                if p == "38":
                    fg = value
                elif p == "48":
                    bg = value
                continue
            code = int(p or 0)
            if code == 0:
                fg = bg = ""
            elif code == 39:
                fg = ""
            elif code == 49:
                bg = ""
            elif 30 <= code <= 37 or 90 <= code <= 97:
                fg = p
            elif 40 <= code <= 47 or 100 <= code <= 107:
                bg = p
    return out


def fg_colours(screen: str, text: str) -> set[str]:
    """True-colour foregrounds used on the first screen row holding `text` (empty when no row does)."""
    line = next((ln for ln in screen.split("\n") if text in plain(ln)), "")
    return {fg for _, fg, _ in cells(line) if fg.startswith("38;2;")}
