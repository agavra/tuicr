#!/usr/bin/env python3
# #1035: refreshing a PR after a push keeps a collapsed folder collapsed when nothing under it changed, and
# re-opens a collapsed folder that has a change.
from e2e import Scenario, scenario


@scenario
def main(s: Scenario) -> None:
    s.dir.mkdir(parents=True, exist_ok=True)
    variant = s.dir / "variant"
    variant.write_text("collapsed_dirs\n")
    tui = s.pr_open(env={"E2E_VARIANT_FILE": str(variant)})
    api = r"▢ A handler\.rs"
    storage = r"▢ A db\.rs"
    tui.wait_for(api).expect(storage)
    # the selection starts on the commit message: collapse api/, then storage/ below it
    tui.keys(";h").settle().keys("j", "j", "Space").wait_gone(api)
    tui.keys("j", "Space").wait_gone(storage)
    # a push that only touches internal/api/
    variant.write_text("collapsed_dirs_push\n")
    tui.cmd("e")
    tui.wait_for("handler v2", 15).wait_for(api)
    tui.check("▶ storage/", "unchanged folder was re-expanded by the reload")
    tui.reject(storage)
    tui.quit()
