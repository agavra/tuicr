#!/usr/bin/env python3
# Runner self-test (expect PASS): the fake glab answers a discussion POST with the created discussion (tuicr reads its
# string id), and a GET with the discussion list.
import json
import subprocess

from e2e.core import FAKE_BIN, TOOL_PATH, child_env

from e2e import Scenario, scenario

EXPECTED = "PASS"  # asserted by e2e/selftest/run.py


@scenario
def main(s: Scenario) -> None:
    s.dir.mkdir(parents=True, exist_ok=True)
    env = child_env(s.dir, f"{FAKE_BIN}:{TOOL_PATH}")
    endpoint = "projects/octo%2Fdemo/merge_requests/1/discussions"

    def glab(*args: str, body: str | None = None) -> object:
        argv = [f"{FAKE_BIN}/glab", "api", endpoint, *args]
        p = subprocess.run(argv, env=env, input=body, capture_output=True, text=True, check=True)
        return json.loads(p.stdout)

    assert glab() == [], "GET discussions is not the list"
    posted = glab("--method", "POST", "--input", "-", body='{"body": "x"}')
    assert isinstance(posted, dict) and isinstance(posted.get("id"), str), f"POST answered {posted!r}"
