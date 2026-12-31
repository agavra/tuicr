"""Run environment, isolation, failure reporting and composed cleanup.

A scenario is a script whose body is a function decorated with @scenario. The decorator owns the process exit status:
0 pass, 1 fail, 77 skip, 124 timeout (set by run.py), 130/143 interrupted.

Importing this module sets up the harness environment (git/hg/locale isolation, scratch dirs), so it needs TUICR_BIN.
"""

from __future__ import annotations

import contextlib
import fnmatch
import json
import os
import re
import shlex
import shutil
import signal
import subprocess
import sys
import tempfile
import traceback
from collections.abc import Callable, Generator
from pathlib import Path
from typing import TYPE_CHECKING, Any

if TYPE_CHECKING:
    from .flows import FakeClipboard, FakeOpener
    from .tui import Tui

LIB = Path(__file__).resolve().parent
E2E_DIR = LIB.parent.parent  # e2e/
TUICR_BIN = os.environ.get("TUICR_BIN") or sys.exit("set TUICR_BIN to the tuicr binary")
COLS = int(os.environ.get("E2E_COLS", "160"))
ROWS = int(os.environ.get("E2E_ROWS", "45"))
TIMEOUT = float(os.environ.get("E2E_TIMEOUT", "10"))
# reject()'s default window: 0.4 s at the default E2E_TIMEOUT of 10 s, scaled with it (a slow machine that needs a
# longer TIMEOUT also needs longer to show text that should not appear). E2E_REJECT_WINDOW overrides it.
REJECT_WINDOW = float(os.environ.get("E2E_REJECT_WINDOW") or 0.04 * TIMEOUT)
SENTINEL = "E2E-RAN"  # scenario() prints `E2E-RAN <name> rc=<rc>` last; run.py fails an rc 0 without it
SETTLE_QUIET = float(os.environ.get("E2E_SETTLE_QUIET", "0.25"))  # default in e2e/pyproject.toml, set by run.py
UNEXPECTED_MARK = '"note": "UNEXPECTED'


class Failure(Exception):
    """An assertion or wait that did not hold. `evidence` (a screen, a log) is printed under the message."""

    def __init__(self, message: str, evidence: str | None = None) -> None:
        super().__init__(message)
        self.evidence = evidence


class NoPane(Failure):
    """The tmux pane is gone: never mistaken for "text disappeared" or "process exited"."""


class DeadPane(Failure):
    """The pane's process exited while a screen wait expected it to run: a crash is never "the text went away"."""


class Skip(Exception):
    pass


def grep(pattern: str, text: str) -> bool:
    """`grep -Eq pattern <<<text`: does any line match? (patterns are Python regexes, matched line by line)"""
    rx = re.compile(pattern)
    return any(rx.search(line) for line in text.split("\n"))


@contextlib.contextmanager
def because(message: str) -> Generator[None]:
    """Run a wait/check; if it fails, report `message` (the scenario's own words) with the same evidence. A missing pane
    keeps its own error: it is never reworded into a product failure."""
    try:
        yield
    except NoPane:
        raise
    except Failure as e:
        raise Failure(f"{message} ({e})", e.evidence) from None


def must_fail(fn: Callable[[], object], message: str, exc: type[BaseException] = Failure) -> None:
    """Assert that fn() raises `exc` (a Failure by default; NoPane/DeadPane for the pane checks). For harness
    self-tests: a call that returns, or fails with something else, fails the scenario with `message`. The default
    does not accept NoPane or DeadPane: a pane problem is not the failure a self-test means to provoke."""
    try:
        fn()
    except exc as e:
        if exc is Failure and isinstance(e, NoPane | DeadPane):
            raise AssertionError(f"{message} (raised {type(e).__name__}: {e}, not a plain Failure)") from e
        return
    except Exception as e:
        raise AssertionError(f"{message} (raised {type(e).__name__}: {e}, not {exc.__name__})") from e
    raise AssertionError(message)


def _resolve_git() -> str:
    """The git the run uses: $E2E_GIT, else on macOS the toolchain git `xcrun -f git` names (it skips the /usr/bin
    shim, which costs a process launch per call), else `git` on PATH."""
    if os.environ.get("E2E_GIT"):
        found = shutil.which(os.environ["E2E_GIT"])
        if not found:
            sys.exit(f"e2e: E2E_GIT={os.environ['E2E_GIT']} is not an executable")
        return os.path.abspath(found)
    if sys.platform == "darwin":
        with contextlib.suppress(OSError):
            p = subprocess.run(["xcrun", "-f", "git"], stdin=subprocess.DEVNULL, capture_output=True, text=True)
            found = p.stdout.strip()
            if p.returncode == 0 and os.path.isfile(found) and os.access(found, os.X_OK):
                return found
    found = shutil.which("git")
    if not found:
        sys.exit("e2e: required tool 'git' not found")
    return found


def _git_env(real: str, link: Path) -> dict[str, str]:
    """GIT_EXEC_PATH (and GIT_TEMPLATE_DIR) for a git that finds its helpers relative to its own location: run through
    the link it would look beside the link. Empty when the link already finds the same exec path."""

    def exec_path(g: str | Path) -> str:
        return subprocess.run(
            [g, "--exec-path"], stdin=subprocess.DEVNULL, capture_output=True, text=True
        ).stdout.strip()

    found = exec_path(real)
    if not found or exec_path(link) == found:
        return {}
    env = {"GIT_EXEC_PATH": found}
    templates = Path(found).parent.parent / "share" / "git-core" / "templates"
    if templates.is_dir():
        env["GIT_TEMPLATE_DIR"] = str(templates)
    return env


def _git_bindir(root: Path) -> tuple[Path, dict[str, str]]:
    """<root>/.harness/bin with a `git` link to _resolve_git(), and the variables that git needs (see _git_env);
    resolved once per run (later scenarios read <root>/.harness/git.json)."""
    bindir = root / ".harness" / "bin"
    link, info = bindir / "git", root / ".harness" / "git.json"
    if not os.environ.get("E2E_GIT") and link.is_symlink() and os.path.exists(link) and info.exists():
        return bindir, json.loads(info.read_text())
    bindir.mkdir(parents=True, exist_ok=True)
    real = _resolve_git()
    tmp = bindir / f".git.{os.getpid()}"
    with contextlib.suppress(FileNotFoundError):
        tmp.unlink()
    os.symlink(real, tmp)
    os.replace(tmp, link)
    env = _git_env(real, link)
    tmp = info.with_name(f".git.json.{os.getpid()}")
    tmp.write_text(json.dumps(env))
    os.replace(tmp, info)
    return bindir, env


def _fake_bin(root: Path) -> str:
    """The fake forge CLIs the child runs: copies of e2e/bin/* under <root>/.harness/fakebin whose shebang names this
    interpreter and that run fakeforge/main.py in-process, so a call costs one process launch (bin/*, through
    `env python3` and an exec of main.py, costs several). Falls back to e2e/bin when the interpreter's path cannot be
    a shebang."""
    exe = sys.executable
    if not exe or any(c.isspace() for c in exe) or len(exe) > 120:
        return f"{E2E_DIR}/bin"
    main = E2E_DIR / "fakeforge" / "main.py"
    d = root / ".harness" / "fakebin"
    d.mkdir(parents=True, exist_ok=True)
    for src in sorted((E2E_DIR / "bin").iterdir()):
        text = (
            f"#!{exe}\n# Fake `{src.name}`, generated by the e2e harness from e2e/bin/{src.name}.\n"
            f"import runpy, sys\nsys.argv = [{str(main)!r}, {src.name!r}, *sys.argv[1:]]\n"
            f"runpy.run_path({str(main)!r}, run_name='__main__')\n"
        )
        f = d / src.name
        if not f.exists() or f.read_text() != text:
            tmp = d / f".{src.name}.{os.getpid()}"
            tmp.write_text(text)
            tmp.chmod(0o755)
            os.replace(tmp, f)
    return str(d)


def _setup_env() -> tuple[str, str, dict[str, str]]:
    """Harness-side isolation, exported to this process (fixture git/hg/jj commands inherit it)."""
    root = os.environ.get("E2E_ROOT") or tempfile.mkdtemp(prefix="tuicr-e2e.", dir=os.environ.get("TMPDIR", "/tmp"))
    os.environ.update(
        E2E_DIR=str(E2E_DIR),
        E2E_ROOT=root,
        E2E_SOCKET=os.environ.get("E2E_SOCKET", f"tuicr-e2e-{os.getpid()}"),
        E2E_OUT=os.environ.get("E2E_OUT", f"{root}/out"),
    )
    Path(os.environ["E2E_OUT"]).mkdir(parents=True, exist_ok=True)
    os.environ.update(
        GIT_CONFIG_GLOBAL="/dev/null",
        GIT_CONFIG_NOSYSTEM="1",
        GIT_TERMINAL_PROMPT="0",
        GIT_AUTHOR_NAME="E2E",
        GIT_AUTHOR_EMAIL="e2e@example.invalid",
        GIT_COMMITTER_NAME="E2E",
        GIT_COMMITTER_EMAIL="e2e@example.invalid",
        HGRCPATH="/dev/null",
        HGPLAIN="1",
        HGUSER="e2e",
    )
    # UTF-8 locale for tuicr and tmux: en_US.UTF-8 where installed, else C.UTF-8 (CI images).
    loc = os.environ.get("E2E_LOCALE")
    cached = Path(root) / ".harness" / "locale"  # `locale -a` once per run
    if not loc and cached.exists():
        loc = cached.read_text().strip()
    if not loc:
        have = (
            subprocess.run(["locale", "-a"], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)
            .stdout.lower()
            .split()
        )
        loc = "en_US.UTF-8" if {"en_us.utf-8", "en_us.utf8"} & set(have) else "C.UTF-8"
        cached.parent.mkdir(parents=True, exist_ok=True)
        tmp = cached.with_name(f".locale.{os.getpid()}")
        tmp.write_text(loc)
        os.replace(tmp, cached)
    os.environ.update(LANG=loc, LC_ALL=loc)
    # PATH of the child: fake forge CLIs first, then the run's git, system dirs, then the dirs of the harness's tools.
    # Those dirs come from PATH without the private git dir: the dir of the git on PATH often holds other tools too
    # (Homebrew's bin has hg), which the child must keep finding.
    private = str(Path(root) / ".harness" / "bin")
    outer = os.pathsep.join(d for d in os.environ.get("PATH", "").split(os.pathsep) if d != private)
    tool_path = ["/usr/bin", "/bin"]
    for tool in ("git", "python3"):
        p = shutil.which(tool, path=outer)
        if not p:
            sys.exit(f"e2e: required tool '{tool}' not found")
        tool_path.append(os.path.dirname(p))
    # One git for the whole run: a private bin dir holding only a `git` link to it goes first on the harness's PATH
    # (fixture commands) and on the child's.
    bindir, git_env = _git_bindir(Path(root))
    os.environ.update(git_env)
    os.environ["PATH"] = f"{bindir}{os.pathsep}{os.environ.get('PATH', '')}"
    tool_path.insert(0, str(bindir))
    if os.environ.get("E2E_EXTRA_PATH"):
        tool_path.append(os.environ["E2E_EXTRA_PATH"])
    return loc, ":".join(tool_path), git_env


LOCALE, TOOL_PATH, GIT_ENV = _setup_env()
ROOT = Path(os.environ["E2E_ROOT"])
FAKE_BIN = _fake_bin(ROOT)  # the fake gh/glab/tea/bkt, first on the child's PATH
GIT = str(ROOT / ".harness" / "bin" / "git")  # the run's git (see _resolve_git), for fixture commands
OUT = Path(os.environ["E2E_OUT"])
SOCKET = os.environ["E2E_SOCKET"]


def child_env(d: Path, path: str, extra: dict[str, str] | None = None) -> dict[str, str]:
    """The isolated environment tuicr runs with (`env -i ...`): its own HOME/XDG dirs, the fake forges first on PATH."""
    env = dict(
        HOME=f"{d}/home",
        XDG_CONFIG_HOME=f"{d}/config",
        XDG_DATA_HOME=f"{d}/data",
        XDG_STATE_HOME=f"{d}/state",
        TMPDIR=f"{d}/tmp",
        PATH=path,
        LANG=LOCALE,
        LC_ALL=LOCALE,
        E2E_FORGE_LOG=f"{d}/forge.log",
        E2E_DATA=f"{E2E_DIR}/data",
        **GIT_ENV,
    )
    env.update(extra or {})
    return env


class CliResult:
    """A finished non-interactive tuicr run: exit status and stdout+stderr (trailing newlines stripped)."""

    def __init__(self, rc: int, out: str) -> None:
        self.rc, self.out = rc, out

    def __repr__(self) -> str:
        return f"CliResult(rc={self.rc}, out={self.out!r})"


class Scenario:
    """One scenario run: its name, scratch dir, the TUIs it started, its environment and cleanups."""

    def __init__(self, script: str) -> None:
        self.script = Path(os.environ.get("E2E_SCENARIO", script))
        self.name = f"{self.script.parent.name}_{self.script.stem}"  # <area>_<behaviour>
        self.dir = ROOT / self.name  # scratch dir (repos, files)
        self.tuis: list[Tui] = []  # every Tui started, stopped at exit
        self.env: dict[str, str] = {}  # extra variables for every child tuicr
        self.pre_path: list[str] = []  # directories put first on the child's PATH
        self.cols, self.rows = COLS, ROWS  # size of the next pane
        self.forge_logs: list[Path] = []
        self.forge_unexpected: list[str] = []  # UNEXPECTED calls from logs a restart truncated
        self.allowed_unexpected: list[tuple[str, int, str]] = []  # (regex, expected count, why)
        self.deaths: list[str] = []  # TUIs whose process exited with no wait_exit accepting it (checked at teardown)
        self.gerrit_proc = None
        self._cleanups: list[tuple[Callable[..., object], tuple[object, ...]]] = []

    def path_of(self, name: str) -> Path:
        """Scratch dir of a named TUI (the scenario's own name by default)."""
        return ROOT / name

    # ---- lifecycle -----------------------------------------------------------------------------------------------
    def on_exit(self, fn: Callable[..., object], *args: object) -> None:
        """Register cleanup; runs in reverse order after the TUIs are stopped. Never install signal/atexit handlers."""
        self._cleanups.append((fn, args))

    def skip(self, reason: str) -> None:
        raise Skip(reason)

    def allow_unexpected_forge_calls(self, pattern: str, count: int, why: str) -> None:
        """A scenario that provokes calls the fakes have no fixture for, on purpose, declares them: exactly `count`
        UNEXPECTED notes whose log line matches the regex `pattern`, for the reason `why`. Any other UNEXPECTED note,
        or a different number of matching ones, still fails the scenario at exit."""
        if count < 1 or not why:
            raise Failure("allow_unexpected_forge_calls needs a count >= 1 and a reason")
        self.allowed_unexpected.append((pattern, count, why))

    def _unreported_unexpected(self) -> list[str]:
        """UNEXPECTED notes no allow_unexpected_forge_calls covers, and each allowance whose count was not met."""
        bad = self._unexpected_calls()
        problems: list[str] = []
        for pattern, count, why in self.allowed_unexpected:
            rx = re.compile(pattern)
            hits = [ln for ln in bad if rx.search(ln)]
            bad = [ln for ln in bad if not rx.search(ln)]
            if len(hits) != count:
                problems.append(
                    f"allowed {count} unexpected call(s) matching /{pattern}/ ({why}), saw {len(hits)}"
                    + "".join("\n  " + ln for ln in hits)
                )
        return problems + bad

    def _unexpected_calls(self) -> list[str]:
        bad = list(self.forge_unexpected)
        for log in dict.fromkeys(self.forge_logs):
            if log.exists():
                bad += [ln for ln in log.read_text().splitlines() if UNEXPECTED_MARK in ln]
        return bad

    # ---- starting tuicr (interactive, in a tmux pane) --------------------------------------------------------------
    def start(
        self,
        *args: object,
        name: str | None = None,
        cwd: str | Path | None = None,
        env: dict[str, str] | None = None,
        keep: bool = False,
        cols: int | None = None,
        rows: int | None = None,
    ) -> Tui:
        """Start `tuicr --no-update-check <args>` in a tmux pane and return its Tui.

        cwd: working directory (default <scratch>/work); env: extra child variables; keep=True keeps home/data/... so
        a restart sees the saved sessions; name: a second TUI in one scenario (own scratch dir and pane)."""
        return self.start_cmd(
            [TUICR_BIN, "--no-update-check", *map(str, args)],
            name=name,
            cwd=cwd,
            env=env,
            keep=keep,
            cols=cols,
            rows=rows,
        )

    def start_cmd(
        self,
        argv: list[str],
        *,
        name: str | None = None,
        cwd: str | Path | None = None,
        env: dict[str, str] | None = None,
        keep: bool = False,
        cols: int | None = None,
        rows: int | None = None,
    ) -> Tui:
        """Start an arbitrary command in the pane (same isolated environment as `start`)."""
        from .tui import Tui

        return Tui.start(
            self,
            [str(a) for a in argv],
            name or self.name,
            cwd=cwd,
            env=env,
            keep=keep,
            cols=cols or self.cols,
            rows=rows or self.rows,
        )

    def start_redirected(
        self, *args: object, stdout: Path | None = None, stderr: Path | str | None = None, **kw: Any
    ) -> Tui:
        """`start` with stdout and/or stderr redirected to files (with --stdout the TUI draws on /dev/tty)."""
        line = "exec " + shlex.join([TUICR_BIN, "--no-update-check", *map(str, args)])
        if stdout is not None:
            line += f" >{shlex.quote(str(stdout))}"
        if stderr is not None:
            line += f" 2>{shlex.quote(str(stderr))}"
        return self.start_cmd(["sh", "-c", line], **kw)

    def start_stdin(self, diff: str, *, cwd: str | Path) -> Tui:
        """`tuicr --stdin` with `diff` piped in (keys still come from the pane's terminal)."""
        pipe = 'printf \'%s\' "$TUICR_STDIN_DIFF" | "$1" --no-update-check --stdin'
        return self.start_cmd(["sh", "-c", pipe, "_", TUICR_BIN], cwd=cwd, env={"TUICR_STDIN_DIFF": diff})

    # ---- non-interactive tuicr -----------------------------------------------------------------------------------
    def _cli_env(self, name: str | None, env: dict[str, str] | None, path: str | None) -> dict[str, str]:
        d = self.path_of(name or self.name)
        for sub in ("home", "config", "data", "state", "tmp"):
            (d / sub).mkdir(parents=True, exist_ok=True)
        self.forge_logs.append(d / "forge.log")  # the central UNEXPECTED check covers CLI runs too
        return child_env(d, path or ":".join([*self.pre_path, FAKE_BIN, TOOL_PATH]), {**self.env, **(env or {})})

    def cli(
        self,
        *args: object,
        input: str | None = None,
        env: dict[str, str] | None = None,
        path: str | None = None,
        name: str | None = None,
        cwd: str | os.PathLike[str] | None = None,
        check: bool = True,
    ) -> str:
        """Run tuicr with the scenario's isolated env and return stdout (stderr goes to the log).

        A non-zero exit fails the scenario unless check=False. path replaces the child's PATH (see minimal_path)."""
        argv = [TUICR_BIN, *map(str, args)]
        p = subprocess.run(
            argv,
            input=input,
            cwd=None if cwd is None else str(cwd),
            stdin=None if input is not None else subprocess.DEVNULL,
            env=self._cli_env(name, env, path),
            capture_output=True,
            text=True,
        )
        sys.stderr.write(p.stderr)
        if check and p.returncode != 0:
            raise Failure(
                f"`tuicr {' '.join(argv[1:])}` exited {p.returncode}", f"stdout:\n{p.stdout}\nstderr:\n{p.stderr}"
            )
        return p.stdout

    def cli_result(
        self,
        *args: object,
        env: dict[str, str] | None = None,
        path: str | None = None,
        name: str | None = None,
        cwd: str | os.PathLike[str] | None = None,
    ) -> CliResult:
        """Run tuicr with stdin closed; stdout+stderr and the exit status. Never fails."""
        p = subprocess.run(
            [TUICR_BIN, *map(str, args)],
            stdin=subprocess.DEVNULL,
            cwd=None if cwd is None else str(cwd),
            env=self._cli_env(name, env, path),
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            text=True,
        )
        return CliResult(p.returncode, p.stdout.rstrip("\n"))

    # ---- saved sessions ------------------------------------------------------------------------------------------
    def session_files(self, name: str | None = None) -> list[Path]:
        """Saved session json files: $XDG_DATA_HOME on Linux, $HOME/Library/Application Support on macOS."""
        d = self.path_of(name or self.name)
        return sorted(
            p
            for top in (d / "data", d / "home")
            if top.exists()
            for p in top.rglob("*.json")
            if fnmatch.fnmatch(str(p), "*/sessions/*.json")
        )

    def session_json(self, name: str | None = None) -> str:
        """The text of every saved session file, concatenated ("" when there is none)."""
        return "".join(p.read_text() for p in self.session_files(name))

    def session(self, name: str | None = None) -> dict[str, Any]:
        """The one saved session, parsed. Zero or several sessions fail."""
        files = self.session_files(name)
        if len(files) != 1:
            raise Failure(f"expected exactly one saved session, found {len(files)}", "\n".join(map(str, files)))
        return json.loads(files[0].read_text())

    def session_has(self, pattern: str, name: str | None = None, allow_missing: bool = False) -> bool:
        """A saved session mentions the pattern (a regex, matched line by line). No saved session at all fails (a
        negative check would otherwise pass without checking anything) unless allow_missing=True. Prefer the parsed
        accessors (session(), session_comments(), session_reviewed())."""
        if not allow_missing and not self.session_files(name):
            raise Failure(f"session_has(/{pattern}/): no saved session exists (allow_missing=True if that is fine)")
        return grep(pattern, self.session_json(name))

    def session_comments(self, name: str | None = None) -> list[str]:
        """The text of every comment in the one saved session: review-level, file-level and line comments."""
        sess = self.session(name)
        out = [c["content"] for c in sess.get("review_comments") or []]
        for f in (sess.get("files") or {}).values():
            out += [c["content"] for c in f.get("file_comments") or []]
            for cs in (f.get("line_comments") or {}).values():
                out += [c["content"] for c in cs]
        return out

    def session_reviewed(self, path: str, name: str | None = None) -> bool:
        """The file-level `reviewed` flag of `path` in the one saved session (a path it lacks fails)."""
        files = self.session(name).get("files") or {}
        if path not in files:
            raise Failure(f"saved session has no file {path}", "\n".join(files))
        return bool(files[path].get("reviewed"))

    # ---- fixtures and flows (thin forwarding, so a scenario reads `s.diff()`) ------------------------------------
    def open(self, *args: str, **kw: Any) -> Tui:
        from . import flows

        return flows.open_review(self, *args, **kw)

    def diff(self, **kw: Any) -> Tui:
        from . import flows

        return flows.diff(self, **kw)

    def pr_open(self, variant: str = "threads_and_commits", **kw: Any) -> Tui:
        from . import forge

        return forge.pr_open(self, variant, **kw)

    def forge_open(self, url: str, variant: str | None = None, **kw: Any) -> Tui:
        from . import forge

        return forge.forge_open(self, url, variant, **kw)

    def gerrit_open(self, kind: str, **kw: Any) -> Tui:
        from . import forge

        return forge.gerrit_open(self, kind, **kw)

    def gerrit_serve(self, kind: str, **kw: Any) -> tuple[Path, str]:
        from . import forge

        return forge.gerrit_serve(self, kind, **kw)

    def gerrit_stop(self) -> None:
        from . import forge

        forge.gerrit_stop(self)

    def use_hg(self) -> None:
        from . import repos

        repos.use_hg(self)

    def use_jj(self) -> None:
        from . import repos

        repos.use_jj(self)

    def fake_clipboard(self, name: str | None = None) -> FakeClipboard:
        from . import flows

        return flows.FakeClipboard(self, name or self.name)

    def fake_opener(self, name: str | None = None) -> FakeOpener:
        from . import flows

        return flows.FakeOpener(self, name or self.name)

    def minimal_path(self, directory: str | Path, *tools: str) -> str:
        from . import flows

        return flows.minimal_path(directory, *tools)


def _report(exc: BaseException) -> None:
    """Print what failed, where in the scenario, and the evidence."""
    frames = [f for f in traceback.extract_tb(exc.__traceback__) if not f.filename.startswith(str(LIB))]
    where = "".join(f"  at {_rel(f.filename)}:{f.lineno}: {f.line}\n" for f in frames)
    if isinstance(exc, Failure):
        sys.stderr.write(f"e2e: {exc}\n{where}")
        if exc.evidence:
            sys.stderr.write(exc.evidence.rstrip("\n") + "\n")
    elif isinstance(exc, AssertionError):
        sys.stderr.write(f"e2e: assertion failed: {exc}\n{where}")
    else:
        traceback.print_exception(type(exc), exc, exc.__traceback__)


def _rel(path: str) -> str:
    try:
        return os.path.relpath(path, E2E_DIR)
    except ValueError:
        return path


def scenario(fn: Callable[[Scenario], None]) -> None:
    """Run fn(Scenario) as the script's main and exit with the harness status conventions."""
    import __main__

    s = Scenario(getattr(__main__, "__file__", sys.argv[0]))
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(143))
    rc = 0
    try:
        fn(s)
    except Skip as e:
        print(f"SKIP: {e}")
        rc = 77
    except KeyboardInterrupt:
        rc = 130
    except SystemExit as e:
        rc = e.code if isinstance(e.code, int) else 1
        if isinstance(e.code, str):
            sys.stderr.write(e.code + "\n")
        if rc == 0:  # a body that exits 0 early has not shown it checked anything
            sys.stderr.write("e2e: the scenario body called sys.exit(0); return from it instead\n")
            rc = 1
    except BaseException as e:  # every other outcome is a scenario failure, reported with its location
        _report(e)
        rc = 1
    finally:
        for tui in s.tuis:
            tui.stop()
        if rc == 0 and s.deaths:  # a TUI that died unobserved: its crash must not read as a pass
            sys.stderr.write(
                "e2e: a TUI exited without a wait_exit accepting its status:\n"
                f"  at {_rel(str(s.script))}:{fn.__code__.co_firstlineno}: "  # ty: ignore[missing-attribute]
                f"{getattr(fn, '__name__', fn)}()\n" + "\n".join(s.deaths) + "\n"
            )
            rc = 1
        for cleanup, args in reversed(s._cleanups):
            try:
                cleanup(*args)
            except Exception as e:  # cleanup must not mask the result
                sys.stderr.write(f"e2e: cleanup {getattr(cleanup, '__name__', cleanup)} failed: {e}\n")
        # No scenario may pass while a fake forge saw a call its fixtures do not cover.
        bad = s._unreported_unexpected()
        if rc == 0 and bad:
            sys.stderr.write(
                "e2e: fake forge saw an unexpected call:\n"
                f"  at {_rel(str(s.script))}:{fn.__code__.co_firstlineno}: "  # ty: ignore[missing-attribute]
                f"{getattr(fn, '__name__', fn)}() finished with it unreported\n" + "\n".join(bad) + "\n"
            )
            rc = 1
    print(f"{SENTINEL} {s.name} rc={rc}", flush=True)
    sys.exit(rc)
