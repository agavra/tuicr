#!/usr/bin/env python3
"""e2e/run.py - run the end-to-end scenarios against a real tuicr binary.

    TUICR_BIN=target/release/tuicr uv run --python 3.14 e2e/run.py \
        [-l|--list] [-j|--jobs N] [--sample N [--seed S]] [filter...]

A filter is a substring of `<area>/<behaviour>` (e.g. `pr/submit`, `tree/`, `theme/picker_preview_revert_keep`);
no filter runs everything. Results: PASS, FAIL (includes timeouts), SKIP (scenario exit 77, e.g. no Mercurial),
and QPASS/QFAIL for quarantined scenarios (a module-level `QUARANTINE = "<reason>"`: run and reported, never gating).
A quarantine only covers a failing body: a quarantined scenario that skips is a SKIP, and one that times out or ends
without ever running through @scenario (import error, early exit) a FAIL.
A scenario proves it ran by printing the `E2E-RAN` line scenario() ends with; exit 0 or 77 without it is a FAIL (a
script that never reached @scenario, or exited early).
Exit 0 only if at least one scenario ran, none FAILed, and (with E2E_REQUIRE_SKIPS_ZERO=1) none was skipped.

Environment: TUICR_BIN (required); E2E_ROOT (scratch, default a fresh temp dir), E2E_OUT (logs, screenshots,
results.json; default $E2E_ROOT/out), E2E_SOCKET (tmux socket, default unique), E2E_SCENARIO_TIMEOUT (s),
E2E_SCENARIO_DIR (default e2e/scenarios), E2E_KEEP_ROOT=1 (keep scratch dirs of passing scenarios), E2E_REQUIRE_HG=1.
Defaults for the timeout, the tmux socket prefix and the settle quiet period live in e2e/pyproject.toml under
[tool.tuicr-e2e]; the environment variables override them.

Each scenario runs in its own session/process group. On timeout, or when the runner is interrupted, the whole
process tree is killed (the scenario's backgrounded fake servers included); after a normal exit leftovers are reaped
too. A timeout sends SIGTERM first (the scenario's teardown keeps its screenshots and logs) and SIGKILL after
TERM_GRACE seconds. Scenario exit status: 0 pass, 77 skip, 124 timeout, 130 interrupted, 128+N killed by signal N.
"""

from __future__ import annotations

import argparse
import ast
import concurrent.futures
import contextlib
import json
import os
import random
import shutil
import signal
import subprocess
import sys
import tempfile
import threading
import time
import tomllib
from pathlib import Path
from typing import Any

HERE = Path(__file__).resolve().parent
SENTINEL = "E2E-RAN"  # printed by e2e.core.scenario() as its last line
TERM_GRACE = 3.0
DEFAULT_MAX_JOBS = 4


def config() -> dict[str, Any]:
    with open(HERE / "pyproject.toml", "rb") as f:
        return tomllib.load(f).get("tool", {}).get("tuicr-e2e", {})


def metadata(script: Path, name: str) -> str | None:
    """A module-level string constant of a scenario (QUARANTINE, EXPECTED), read without running the scenario."""
    try:
        body = ast.parse(script.read_text()).body
    except SyntaxError, ValueError:
        return None  # the scenario itself will fail to start and be reported FAIL; never abort the run
    for node in body:
        if isinstance(node, ast.Assign) and any(isinstance(t, ast.Name) and t.id == name for t in node.targets):
            try:
                value = ast.literal_eval(node.value)
            except ValueError:
                return None
            if isinstance(value, str):
                return value
    return None


def discover(scen_dir: Path, filters: list[str]) -> list[str]:
    names = sorted(str(p.relative_to(scen_dir).with_suffix("")) for p in scen_dir.rglob("*.py"))
    return [n for n in names if not filters or any(f in n for f in filters)]


def undocumented_areas(scen_dir: Path) -> list[str]:
    """Scenario directories with no `| `<area>` |` row in COVERAGE.md."""
    table = (HERE / "COVERAGE.md").read_text()
    areas = sorted(p.name for p in scen_dir.iterdir() if p.is_dir() and any(p.glob("*.py")))
    return [a for a in areas if f"| `{a}` |" not in table]


def kill_tmux(socket: str) -> None:
    subprocess.run(["tmux", "-L", socket, "kill-server"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)


def run_scenario(
    script: Path,
    timeout: float,
    log: Path,
    scenario_socket: str,
    active_procs: set[subprocess.Popen[bytes]],
    procs_lock: threading.Lock,
    stop_event: threading.Event,
) -> int:
    if stop_event.is_set():
        return 130
    with open(log, "wb") as out:
        proc = subprocess.Popen(
            [sys.executable, str(script)],
            stdout=out,
            stderr=subprocess.STDOUT,
            start_new_session=True,
            env=dict(os.environ, E2E_SCENARIO=str(script), E2E_SOCKET=scenario_socket),
        )

        def kill_group(sig: int = signal.SIGKILL) -> None:
            with contextlib.suppress(ProcessLookupError, PermissionError):
                os.killpg(proc.pid, sig)

        with procs_lock:
            active_procs.add(proc)
            if stop_event.is_set():  # interrupted between the check above and here: stop_workers() did not see it
                kill_group()

        try:
            rc = proc.wait(timeout)
            if rc < 0:
                rc = 128 - rc
        except subprocess.TimeoutExpired:
            out.write(f"e2e: scenario exceeded {timeout:g}s and was killed (process tree included)\n".encode())
            out.flush()
            kill_group(signal.SIGTERM)  # let scenario() tear down (screenshots, forge logs) before the hard kill
            with contextlib.suppress(subprocess.TimeoutExpired):
                proc.wait(TERM_GRACE)
            kill_group()
            proc.wait()
            rc = 124
        except KeyboardInterrupt:
            kill_group()
            proc.wait()
            raise
        finally:
            kill_group()
            with procs_lock:
                active_procs.discard(proc)
        return rc


def parse_args(argv: list[str]) -> argparse.Namespace:
    parser = argparse.ArgumentParser(add_help=False)
    parser.add_argument("-l", "--list", action="store_true")
    parser.add_argument("-j", "--jobs", type=int, default=None)
    parser.add_argument("--sample", type=int, default=None)
    parser.add_argument("--seed", type=int, default=None)
    parser.add_argument("filters", nargs="*")
    return parser.parse_args(argv)


def resolve_jobs(cli_jobs: int | None) -> int:
    if cli_jobs is not None:
        return cli_jobs
    env_jobs = os.environ.get("E2E_JOBS", "").strip()
    if env_jobs:
        try:
            return int(env_jobs)
        except ValueError:
            return 0
    return min(DEFAULT_MAX_JOBS, os.cpu_count() or 1)


def main(argv: list[str]) -> int:
    args = parse_args(argv)
    jobs = resolve_jobs(args.jobs)
    if jobs < 1:
        print("e2e: --jobs / E2E_JOBS must be a positive integer", file=sys.stderr)
        return 2
    if args.sample is not None and args.sample < 1:
        print("e2e: --sample must be at least 1", file=sys.stderr)
        return 2
    scen_dir = Path(os.environ.get("E2E_SCENARIO_DIR") or HERE / "scenarios").resolve()
    selected = discover(scen_dir, args.filters)
    if not selected:
        print(f"e2e: no scenario matches '{' '.join(args.filters)}' under {scen_dir}", file=sys.stderr)
        return 2
    total_matched = len(selected)
    sample_seed: int | None = None
    if args.sample is not None and args.sample < total_matched:
        sample_seed = args.seed if args.seed is not None else random.SystemRandom().randrange(2**32)
        selected = sorted(random.Random(sample_seed).sample(selected, args.sample))
    if args.list:
        print("\n".join(selected))
        return 0
    if scen_dir == (HERE / "scenarios").resolve() and (missing := undocumented_areas(scen_dir)):
        print(f"e2e: add a row to e2e/COVERAGE.md for scenario area(s): {', '.join(missing)}", file=sys.stderr)
        return 2

    tuicr_bin = os.environ.get("TUICR_BIN")
    if not tuicr_bin:
        print("e2e: set TUICR_BIN to the tuicr binary", file=sys.stderr)
        return 2
    if not (os.path.isfile(tuicr_bin) and os.access(tuicr_bin, os.X_OK)):
        print(f"e2e: TUICR_BIN={tuicr_bin} is not an executable file", file=sys.stderr)
        return 2
    os.environ["TUICR_BIN"] = os.path.abspath(tuicr_bin)
    os.environ["PYTHONPATH"] = str(HERE / "lib") + (
        os.pathsep + os.environ["PYTHONPATH"] if "PYTHONPATH" in os.environ else ""
    )

    cfg = config()
    timeout = float(os.environ.get("E2E_SCENARIO_TIMEOUT") or cfg.get("scenario_timeout", 120))
    os.environ["E2E_SETTLE_QUIET"] = os.environ.get("E2E_SETTLE_QUIET") or str(cfg.get("settle_quiet", 0.25))
    own_root = not os.environ.get("E2E_ROOT")
    if own_root:
        os.environ["E2E_ROOT"] = tempfile.mkdtemp(prefix="tuicr-e2e.", dir=os.environ.get("TMPDIR", "/tmp"))
    root = Path(os.environ["E2E_ROOT"])
    # empty counts as unset
    socket = os.environ["E2E_SOCKET"] = (
        os.environ.get("E2E_SOCKET") or f"{cfg.get('socket_prefix', 'tuicr-e2e')}-{os.getpid()}"
    )
    out_dir = Path(os.environ.get("E2E_OUT") or root / "out")
    os.environ["E2E_OUT"] = str(out_dir)
    out_dir.mkdir(parents=True, exist_ok=True)

    counts = dict.fromkeys(("PASS", "FAIL", "SKIP", "QPASS", "QFAIL"), 0)
    results: list[dict[str, object]] = []
    state_lock = threading.Lock()
    procs_lock = threading.Lock()
    active_procs: set[subprocess.Popen[bytes]] = set()
    used_sockets: set[str] = {socket}
    stop_event = threading.Event()
    effective_jobs = min(jobs, len(selected))

    def cleanup() -> None:
        with state_lock:
            sockets_to_kill = list(used_sockets)
        for sock in sockets_to_kill:
            kill_tmux(sock)
        if own_root and not os.environ.get("E2E_KEEP_ROOT") and counts["FAIL"] == 0:
            for child in root.iterdir():
                if child.name != "out":
                    shutil.rmtree(child, ignore_errors=True)

    def stop_workers() -> None:
        """Keep queued scenarios from starting and kill the running ones."""
        stop_event.set()
        with procs_lock:
            for proc in list(active_procs):
                with contextlib.suppress(ProcessLookupError, PermissionError):
                    os.killpg(proc.pid, signal.SIGKILL)

    def write_results() -> None:
        ordered = sorted(results, key=lambda r: str(r["name"]))
        (out_dir / "results.json").write_text(json.dumps(ordered, indent=2) + "\n")

    def execute_one(idx: int, name: str) -> None:
        if stop_event.is_set():
            return
        script = scen_dir / f"{name}.py"
        log = out_dir / f"{name}.log"
        log.parent.mkdir(parents=True, exist_ok=True)
        scenario_socket = f"{socket}-{idx}" if effective_jobs > 1 else socket
        if effective_jobs > 1:
            with state_lock:
                used_sockets.add(scenario_socket)
        start = time.monotonic()
        try:
            rc = run_scenario(script, timeout, log, scenario_socket, active_procs, procs_lock, stop_event)
        finally:
            if effective_jobs > 1:
                kill_tmux(scenario_socket)
        if stop_event.is_set():
            return
        secs = int(time.monotonic() - start)
        quarantine = metadata(script, "QUARANTINE")
        text = log.read_text(errors="replace")
        ran = any(ln.startswith(SENTINEL + " ") for ln in text.splitlines())
        if rc in (0, 77) and not ran:
            with open(log, "a") as f:
                f.write(f"e2e: exit {rc} without the {SENTINEL} line: the scenario never ran through @scenario\n")
            rc = 1
        q = f"  quarantined: {quarantine}" if quarantine is not None else ""
        if rc == 77:  # a quarantine never hides a skip: E2E_REQUIRE_SKIPS_ZERO must see it
            res = "SKIP"
            reason = next((ln for ln in text.splitlines() if ln.startswith("SKIP")), "")
            line = f"SKIP {name}  {reason}{q}"
        elif quarantine is not None and ran and rc != 124:
            res = "QPASS" if rc == 0 else "QFAIL"
            line = f"{res} {name} ({secs}s){q}"
        elif rc == 0:
            res = "PASS"
            line = f"PASS {name} ({secs}s)"
        else:  # quarantined too: a hang or a script that never ran is not the failure it was quarantined for
            res = "FAIL"
            line = f"FAIL {name} ({secs}s, rc={rc})  log: {log}{q}"
        with state_lock:
            print(line)
            counts[res] += 1
            results.append({"name": name, "result": res, "seconds": secs, "log": str(log)})
            write_results()

    write_results()
    sys.stdout.reconfigure(line_buffering=True)  # ty: ignore[missing-union-attribute]
    if sample_seed is not None:
        print(f"e2e: sampled {len(selected)} of {total_matched} scenarios (seed={sample_seed})")
    signal.signal(signal.SIGTERM, lambda *_: (_ for _ in ()).throw(KeyboardInterrupt()))
    try:
        if effective_jobs == 1:
            for idx, name in enumerate(selected):
                execute_one(idx, name)
        else:
            with concurrent.futures.ThreadPoolExecutor(max_workers=effective_jobs) as pool:
                try:
                    futures = [pool.submit(execute_one, idx, name) for idx, name in enumerate(selected)]
                    for fut in concurrent.futures.as_completed(futures):
                        fut.result()
                except BaseException:  # leaving the `with` joins the pool, so stop the workers first
                    stop_workers()
                    raise
    except KeyboardInterrupt:
        stop_workers()
        print("\ne2e: interrupted")
        counts["FAIL"] += 1  # keep the scratch dir
        cleanup()
        return 130

    cleanup()
    summary = ", ".join(f"{n} {k}" for k, n in counts.items())
    print(f"== {len(selected)} scenarios: {summary}  (results: {out_dir / 'results.json'})")
    if counts["FAIL"]:
        return 1
    if os.environ.get("E2E_REQUIRE_SKIPS_ZERO") and counts["SKIP"]:
        print(f"e2e: {counts['SKIP']} scenario(s) skipped but E2E_REQUIRE_SKIPS_ZERO=1", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
