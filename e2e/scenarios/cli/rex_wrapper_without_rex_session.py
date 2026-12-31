#!/usr/bin/env python3
# #1045: Rex sets REX_BLOCK in its panes but no longer REX_SESSION. The skill's Rex wrapper must still split the
# caller's block, passing the block ID as the session (`-s`). Runs against a fake rex and tuicr; needs jq.
from __future__ import annotations

import shlex
import shutil
import subprocess

from e2e import E2E_DIR, Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    jq = shutil.which("jq")
    if jq is None:
        s.skip("jq not found (the rex wrapper needs it)")
    repo = repos.git_repo(s.dir / "repo")
    bindir = s.dir / "bin"
    bindir.mkdir()
    calls = s.dir / "rex.args"
    repos.write(
        bindir / "rex",
        f'#!/bin/sh\nprintf \'%s\\n\' "$@" >{shlex.quote(str(calls))}\necho \'{{"block":"block:new"}}\'\n',
    )
    repos.write(bindir / "tuicr", "#!/bin/sh\n")
    for fake in ("rex", "tuicr"):
        (bindir / fake).chmod(0o755)

    # REX_SESSION deliberately unset
    p = subprocess.run(
        ["bash", str(E2E_DIR.parent / "skills/tuicr/tuicr-wrapper-rex.sh"), str(repo)],
        env={"PATH": f"{bindir}:/usr/bin:/bin", "HOME": str(s.dir), "JQ_BIN": str(jq), "REX_BLOCK": "block:caller"},
        stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
        timeout=30,
    )
    assert p.returncode == 0, f"wrapper rejected a Rex pane with only REX_BLOCK set: {p.stdout}"
    args = calls.read_text().splitlines()
    for flag in ("-s", "-b"):
        assert args[args.index(flag) + 1] == "block:caller", f"rex split {flag} is not the caller's block: {args}"
    assert "block:new" in p.stdout, f"new block ref not reported: {p.stdout}"
