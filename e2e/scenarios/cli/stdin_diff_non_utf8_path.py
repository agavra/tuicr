#!/usr/bin/env python3
# Covers slop audit s08-012 and s14-005: `--stdin` kept Git's artificial `a/` and `b/` on a path that is not UTF-8, so
# the file was shown inside a `b/` directory that does not exist.
from e2e import TUICR_BIN, Scenario, repos, scenario

DIFF = r"""diff --git "a/caf\351.txt" "b/caf\351.txt"
index 1111111..2222222 100644
--- "a/caf\351.txt"
+++ "b/caf\351.txt"
@@ -1 +1 @@
-old
+new
"""


@scenario
def main(s: Scenario) -> None:
    repo = repos.empty_repo(s.dir / "repo")
    patch = repos.write(s.dir / "piped.diff", DIFF)
    tui = s.start_cmd(["sh", "-c", f"'{TUICR_BIN}' --no-update-check --stdin < '{patch}'"], cwd=repo)
    tui.wait_for(r"caf.\.txt \[M\]")
    tui.check(r"(^|[^/])caf\ufffd\.txt \[M\]", "the path keeps the artificial b/ prefix")
    tui.reject(r"\bb/")
    tui.quit()
