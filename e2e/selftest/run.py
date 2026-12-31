#!/usr/bin/env python3
"""e2e/selftest/run.py - tests of the harness itself: every way the runner could report a false green must be
caught here. Needs only tmux, python3 and git (TUICR_BIN is never started; it defaults to `env`).

    uv run --python 3.14 e2e/selftest/run.py
"""

from __future__ import annotations

import ast
import json
import os
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import time
import tomllib
from pathlib import Path
from typing import IO

here = Path(__file__).resolve().parent
run_py = here / ".." / "run.py"
root = Path(tempfile.mkdtemp(prefix="tuicr-e2e-selftest.", dir=os.environ.get("TMPDIR", "/tmp")))
socket = f"st-{os.getpid()}"
failed = False


def check(label: str, expected: object, got: object) -> None:
    global failed
    if expected == got:
        print(f"ok   {label} ({got})")
    else:
        print(f"FAIL {label}: expected {expected}, got {got}")
        failed = True


def runner_env(extra_env: dict[str, str]) -> dict[str, str]:
    env = dict(
        os.environ,
        TUICR_BIN=os.environ.get("TUICR_BIN") or shutil.which("env") or "env",
        E2E_SOCKET=socket,
        E2E_ROOT=str(root),
        E2E_OUT=str(root / "out"),
    )
    env.update(extra_env)
    return env


def run(extra_env: dict[str, str], *args: str, out: Path | None = None) -> int:
    """Run e2e/run.py with the selftest environment plus extra_env; returns its exit status."""
    env = runner_env(extra_env)
    sink: IO[bytes] | None = open(out, "ab") if out else None
    try:
        return subprocess.run(
            [sys.executable, str(run_py), *args],
            env=env,
            stdin=subprocess.DEVNULL,
            stdout=sink or subprocess.DEVNULL,
            stderr=subprocess.STDOUT if out else subprocess.DEVNULL,
        ).returncode
    finally:
        if sink:
            sink.close()


def expected(script: Path) -> str:
    """The scenario's module-level EXPECTED constant, read without running it."""
    for node in ast.parse(script.read_text()).body:
        if isinstance(node, ast.Assign) and any(isinstance(t, ast.Name) and t.id == "EXPECTED" for t in node.targets):
            return str(ast.literal_eval(node.value))
    return "undeclared"


def scen(name: str) -> dict[str, str]:
    return {"E2E_SCENARIO_DIR": str(here / name)}


def interrupt_parallel_run() -> None:
    """SIGTERM to a --jobs 2 run of four sleeping scenarios: the two running ones are killed, the queued two never
    start."""
    scen_dir, marks = root / "int-scen", root / "int-marks"
    (scen_dir / "d").mkdir(parents=True)
    marks.mkdir()
    for i in range(4):
        (scen_dir / f"d/sleep{i}.py").write_text(
            "import pathlib\nimport time\n\nfrom e2e import Scenario, scenario\n\n\n@scenario\n"
            "def main(s: Scenario) -> None:\n"
            f"    pathlib.Path({str(marks)!r}, s.name).touch()\n    time.sleep(8)\n"
        )
    env = runner_env(
        {"E2E_SCENARIO_DIR": str(scen_dir), "E2E_ROOT": str(root / "int"), "E2E_OUT": str(root / "int/out")}
    )
    proc = subprocess.Popen(
        [sys.executable, str(run_py), "--jobs", "2"],
        env=env,
        stdin=subprocess.DEVNULL,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )
    deadline = time.monotonic() + 30
    while len(list(marks.iterdir())) < 2 and time.monotonic() < deadline:
        time.sleep(0.05)
    sent = time.monotonic()
    proc.send_signal(signal.SIGTERM)
    check("interrupted parallel run exits 130", 130, proc.wait(60))
    check("interrupt does not wait for running scenarios", True, time.monotonic() - sent < 5)
    check("interrupt starts no queued scenario", 2, len(list(marks.iterdir())))


def main() -> None:
    run_txt = root / "run.txt"
    # The PASS scenarios get a generous budget; the hung one runs on its own with a short one, so a tight timeout never
    # races a healthy scenario.
    rc = run({**scen("scenarios"), "E2E_SCENARIO_TIMEOUT": os.environ.get("SELFTEST_TIMEOUT", "60")}, out=run_txt)
    hrc = run(
        {
            **scen("scenarios-hung"),
            "E2E_ROOT": str(root / "h"),
            "E2E_OUT": str(root / "h/out"),
            "E2E_SCENARIO_TIMEOUT": "4",
        },
        out=run_txt,
    )
    print(run_txt.read_text(), end="")
    print("-- runner exit status with failing scenarios present")
    check("run.py exits non-zero when scenarios FAIL", 1, rc)
    check("run.py exits non-zero when a scenario hangs", 1, hrc)

    results: dict[str, str] = {}
    for results_json in (root / "out/results.json", root / "h/out/results.json"):
        for entry in json.loads(results_json.read_text()):
            results.setdefault(entry["name"], entry["result"])
    # every selftest scenario declares its expected result (module-level EXPECTED) and must have got it
    declared = 0
    for scen_dir in ("scenarios", "scenarios-hung"):
        for script in sorted((here / scen_dir).rglob("*.py")):
            name = str(script.relative_to(here / scen_dir).with_suffix(""))
            want = expected(script)
            declared += 1
            check(name, want, results.get(name, "missing"))
    check("every selftest scenario declares EXPECTED", len(results), declared)

    print("-- failures name the scenario file:line and carry their evidence")
    for scen_name, rx in (
        (
            "failing_plain_assert_fails",
            r"assertion failed: arithmetic broke\s+at \S*failing_plain_assert_fails\.py:\d+",
        ),
        (
            "unexpected_forge_call_fails_scenario",
            r"unexpected call:\s+at \S*unexpected_forge_call_fails_scenario\.py:\d+",
        ),
        ("unexpected_cli_call_fails_scenario", r"unexpected call:\s+at \S*unexpected_cli_call_fails_scenario\.py:\d+"),
        (
            "unexpected_named_cli_call_fails_scenario",
            r"unexpected call:\s+at \S*unexpected_named_cli_call_fails_scenario\.py:\d+",
        ),
        (
            "failing_assertion_fails",
            r"timed out after 1s waiting for /goodbye/ in \S+ Screen:\s+at \S*failing_assertion_fails\.py:\d+",
        ),
        (
            "unobserved_death_fails_scenario",
            r"without a wait_exit accepting its status:[\s\S]*with status 3 unobserved",
        ),
        (
            "unobserved_death_after_restart_fails_scenario",
            r"without a wait_exit accepting its status:[\s\S]*with status 4 unobserved",
        ),
        (
            "unobserved_death_of_restarted_tui_fails_scenario",
            r"without a wait_exit accepting its status:[\s\S]*with status 5 unobserved",
        ),
        ("fake_crash_fails_scenario", r"unexpected call:[\s\S]*UNEXPECTED: fake crashed: Traceback.*FileNotFoundError"),
        (
            "gerrit_unknown_route_fails_scenario",
            r"unexpected call:[\s\S]*UNEXPECTED: no route for GET /changes/1/drafts",
        ),
        (
            "gerrit_unsupported_method_fails_scenario",
            r"unexpected call:[\s\S]*UNEXPECTED: unsupported method POST /changes/1/revisions/x/review",
        ),
    ):
        log = root / "out/detect" / f"{scen_name}.log"
        text = log.read_text() if log.exists() else ""
        check(f"{scen_name} log has file:line", True, bool(re.search(rx, text)))

    print("-- hung scenario's background child must be dead")
    global failed
    try:
        pid = int((root / "hung_child.pid").read_text().strip())
    except OSError, ValueError:
        pid = 0
    alive = False
    if pid:
        try:
            os.kill(pid, 0)
            alive = True
        except ProcessLookupError:
            pass
    if not pid:
        print("FAIL the hung scenario never recorded its child PID: the tree kill was not exercised")
        failed = True
    elif alive:
        print(f"FAIL child {pid} still running")
        os.kill(pid, signal.SIGKILL)
        failed = True
    else:
        print("ok   child process tree was killed")
    if re.search(r"^FAIL detect/hung_scenario_is_killed_with_children .*rc=124", run_txt.read_text(), re.M):
        print("ok   timeout reported as rc=124")
    else:
        print("FAIL timeout not reported as rc=124")
        failed = True

    print("-- a filter that selects nothing must fail")
    check("zero selected scenarios exits 2", 2, run(scen("scenarios"), "no/such/scenario"))

    print("-- all-green run exits 0; E2E_REQUIRE_SKIPS_ZERO turns a skip into a failure")
    sub = lambda d: {"E2E_ROOT": str(root / d), "E2E_OUT": str(root / d / "out")}  # noqa: E731
    check("passing selection exits 0", 0, run({**scen("scenarios"), **sub("g")}, "missing_pane", "exit_status"))
    check("a skip alone exits 0", 0, run({**scen("scenarios"), **sub("s")}, "skip_is_reported"))
    check(
        "a skip with E2E_REQUIRE_SKIPS_ZERO=1 exits 1",
        1,
        run({**scen("scenarios"), **sub("s2"), "E2E_REQUIRE_SKIPS_ZERO": "1"}, "skip_is_reported"),
    )

    print("-- a scenario with a syntax error is reported FAIL and the run continues")
    bad_dir = root / "bad-scen"
    (bad_dir / "d").mkdir(parents=True)
    (bad_dir / "d/a_broken.py").write_text("def (:\n")
    (bad_dir / "d/b_good.py").write_text(
        "from e2e import Scenario, scenario\n\n\n@scenario\ndef main(s: Scenario) -> None:\n    pass\n"
    )
    bad_env = {"E2E_SCENARIO_DIR": str(bad_dir), **sub("bad")}
    check("syntax-error run exits 1", 1, run(bad_env))
    got = {e["name"]: e["result"] for e in json.loads((root / "bad/out/results.json").read_text())}
    check("syntax-error scenario FAILs, later one still PASSes", {"d/a_broken": "FAIL", "d/b_good": "PASS"}, got)

    print("-- a scenario must prove it ran (E2E-RAN sentinel); a quarantine never hides a skip or a timeout")
    gen_dir = root / "gen-scen"
    (gen_dir / "d").mkdir(parents=True)
    body = "from e2e import Scenario, scenario\n\n{q}\n@scenario\ndef main(s: Scenario) -> None:\n    {stmt}\n"
    for name, q, stmt in (
        ("no_decorator", "", "pass"),
        ("exit_zero_early", "", "raise SystemExit(0)"),
        ("quarantined_skip", 'QUARANTINE = "x"\n', 's.skip("quarantined and skipped")'),
        ("quarantined_hang", 'QUARANTINE = "x"\n', "__import__('time').sleep(60)"),
        ("quarantined_import_error", 'QUARANTINE = "x"\nimport no_such_module\n', "pass"),
        ("quarantined_no_decorator", "", ""),
        ("early_exit_77", "", ""),
        ("ok", "", "pass"),
    ):
        text = body.format(q=q, stmt=stmt)
        if name == "no_decorator":  # exits 0 without ever running a scenario body
            text = "import sys\n\nsys.exit(0)\n"
        if name == "quarantined_no_decorator":
            text = 'import sys\n\nQUARANTINE = "x"\nsys.exit(0)\n'
        if name == "early_exit_77":  # the skip status without scenario() having run
            text = "import sys\n\nsys.exit(77)\n"
        (gen_dir / f"d/{name}.py").write_text(text)
    gen = {"E2E_SCENARIO_DIR": str(gen_dir), "E2E_SCENARIO_TIMEOUT": "4"}
    check("run with unproven passes exits 1", 1, run({**gen, **sub("gen")}))
    got = {e["name"]: e["result"] for e in json.loads((root / "gen/out/results.json").read_text())}
    check(
        "no sentinel FAILs (exit 0 or 77), quarantined skip is SKIP; a quarantine hides no hang, import error or "
        "missing sentinel",
        {
            "d/early_exit_77": "FAIL",
            "d/exit_zero_early": "FAIL",
            "d/no_decorator": "FAIL",
            "d/ok": "PASS",
            "d/quarantined_hang": "FAIL",
            "d/quarantined_import_error": "FAIL",
            "d/quarantined_no_decorator": "FAIL",
            "d/quarantined_skip": "SKIP",
        },
        got,
    )
    check(
        "a quarantined skip with E2E_REQUIRE_SKIPS_ZERO=1 exits 1",
        1,
        run({**gen, **sub("gen2"), "E2E_REQUIRE_SKIPS_ZERO": "1"}, "quarantined_skip"),
    )
    check("an early exit 77 alone is no passing skip", 1, run({**gen, **sub("gen3")}, "early_exit_77"))
    log = (root / "gen/out/d/no_decorator.log").read_text()
    check("the missing sentinel is named in the log", True, "without the E2E-RAN line" in log)

    print("-- the reject window scales with E2E_TIMEOUT")
    check(
        "reject window follows E2E_TIMEOUT=25",
        0,
        run(
            {**scen("scenarios"), **sub("rw"), "E2E_TIMEOUT": "25", "E2E_REJECT_WINDOW": "", "REJECT_EXPECT": "1.0"},
            "reject_fails_when_text_present",
        ),
    )

    print("-- empty E2E_SOCKET/E2E_OUT fall back to their defaults")
    check(
        "empty socket/out exit 0",
        0,
        run({**scen("scenarios"), **sub("e"), "E2E_SOCKET": "", "E2E_OUT": ""}, "exit_status"),
    )
    check("results land in <root>/out", True, (root / "e/out/results.json").is_file())

    print("-- settle quiet period: TOML default and E2E_SETTLE_QUIET override reach Tui.settle")
    toml_default = tomllib.loads((here / ".." / "pyproject.toml").read_text())["tool"]["tuicr-e2e"]["settle_quiet"]
    settle = {**scen("scenarios-settle"), "E2E_SETTLE_QUIET": ""}  # empty = use the TOML default
    check("settle default comes from TOML", 0, run({**settle, **sub("t1"), "SETTLE_EXPECT": str(toml_default)}))
    check(
        "E2E_SETTLE_QUIET overrides it",
        0,
        run({**settle, **sub("t2"), "E2E_SETTLE_QUIET": "0.6", "SETTLE_EXPECT": "0.6"}),
    )
    check("a wrong expectation fails (probe is live)", 1, run({**settle, **sub("t3"), "SETTLE_EXPECT": "0.123"}))

    print("-- parallel runner: --jobs validation and concurrent execution")
    check("--jobs 0 exits 2", 2, run({**scen("scenarios"), **sub("j0")}, "--jobs", "0", "exit_status"))
    check("E2E_JOBS=abc exits 2", 2, run({**scen("scenarios"), **sub("jbad"), "E2E_JOBS": "abc"}, "exit_status"))
    check(
        "--jobs 4 runs multiple scenarios cleanly",
        0,
        run({**scen("scenarios"), **sub("j4")}, "--jobs", "4", "exit_status", "dead_pane", "missing_pane"),
    )
    j4_names = [r["name"] for r in json.loads((root / "j4/out/results.json").read_text())]
    check("results.json is sorted deterministically", sorted(j4_names), j4_names)
    # each of the two waits for the other's marker, so they pass only when they run at the same time
    meet_dir, meet = root / "meet-scen", root / "meet-marks"
    (meet_dir / "d").mkdir(parents=True)
    meet.mkdir()
    for me, other in (("a", "b"), ("b", "a")):
        (meet_dir / f"d/{me}.py").write_text(
            "from e2e import Scenario, scenario, wait_cmd\nfrom pathlib import Path\n\n\n@scenario\n"
            "def main(s: Scenario) -> None:\n"
            f"    Path({str(meet / me)!r}).touch()\n    wait_cmd(20, Path({str(meet / other)!r}).exists)\n"
        )
    check("--jobs 2 runs scenarios concurrently", 0, run({"E2E_SCENARIO_DIR": str(meet_dir), **sub("meet")}, "-j", "2"))

    print("-- an interrupted parallel run stops its workers")
    interrupt_parallel_run()

    print("-- tracked e2e/ file names must be valid on Windows")
    listing = subprocess.run(
        ["git", "-C", str(here / ".."), "ls-files", "-z", "--", "."], stdout=subprocess.PIPE, text=True, check=True
    ).stdout
    bad_re = re.compile(r'[<>:"\\|?*\x00-\x1f]|[. ]$')
    bad = [p for p in listing.split("\0") if p and any(bad_re.search(part) for part in p.split("/"))]
    if not bad:
        print("ok   no tracked e2e/ name has Windows-invalid characters")
    else:
        print("FAIL Windows-invalid file names:")
        print("\n".join(bad))
        failed = True


try:
    main()
finally:
    subprocess.run(["tmux", "-L", socket, "kill-server"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    shutil.rmtree(root, ignore_errors=True)
print("selftest: FAILED" if failed else "selftest: all checks passed")
sys.exit(1 if failed else 0)
