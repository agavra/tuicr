#!/usr/bin/env python3
# Runner self-test (expect PASS): E2E_HG_DIR naming a directory without hg, with no hg on PATH either, is the
# documented SKIP (FAIL under E2E_REQUIRE_HG=1), not a FileNotFoundError traceback.
import os

from e2e import Failure, Scenario, Skip, must_fail, repos, scenario

EXPECTED = "PASS"  # asserted by e2e/selftest/run.py


@scenario
def main(s: Scenario) -> None:
    empty = repos.fresh(s.dir / "empty")
    os.environ.update(E2E_HG_DIR=str(empty), PATH=str(empty))
    os.environ.pop("E2E_REQUIRE_HG", None)
    must_fail(lambda: s.use_hg(), "use_hg did not skip", Skip)
    os.environ["E2E_REQUIRE_HG"] = "1"
    must_fail(lambda: s.use_hg(), "use_hg did not fail with E2E_REQUIRE_HG=1", Failure)
