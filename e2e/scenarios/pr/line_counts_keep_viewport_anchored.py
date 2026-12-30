#!/usr/bin/env python3
# win-line-counts: EOF expanders inserted above the viewport preserve its top row.
from e2e.tui import Tui

from e2e import Scenario, repos, scenario


def cursor_screen_row(tui: Tui) -> int:
    return next(i for i, row in enumerate(Tui.diff_pane(tui.screen()).splitlines()) if "▶" in row)


@scenario
def main(s: Scenario) -> None:
    hold = s.dir / "hold"
    hold.mkdir(parents=True)
    (hold / "blob-gate").touch()
    texts = s.dir / "blobs"
    first = texts / "src/a_BACKSLASH_b.rs"
    second = texts / "src/C#/a_QUESTION_b%.cs"
    repos.write(first, "".join(f"l{n}\n" for n in range(1, 9)))
    repos.write(second, "".join(f"l{n}\n" for n in range(1, 10)))
    tui = s.pr_open("special_char_paths", env={"E2E_HOLD_DIR": str(hold), "E2E_GH_BLOB_TEXTS": str(texts)})
    tui.wait_forge_log("HELD blob line counts", notes=True)
    try:
        tui.keys("G", "zt").settle()
        before = cursor_screen_row(tui)
    finally:
        (hold / "release").touch()

    tui.wait_forge_log("RELEASED blob line counts", notes=True)
    tui.wait_for(r"expand \(3 lines\)")
    assert cursor_screen_row(tui) == before, "the viewport moved when an EOF expander arrived above it"
    tui.quit()
