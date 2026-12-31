"""Shared flows: open a review, a read-only session store, a fake clipboard and URL opener, a minimal PATH."""

from __future__ import annotations

import contextlib
import os
import re
import shutil
import stat
from collections.abc import Generator
from pathlib import Path
from typing import TYPE_CHECKING, Any

from . import repos
from .core import TIMEOUT
from .tui import Tui
from .waits import wait_cmd, wait_file

if TYPE_CHECKING:
    from .core import Scenario


def open_review(s: Scenario, *args: str, **start_kw: Any) -> Tui:
    """Fixture git repo (<scratch>/repo), tuicr started in it. Default args: -r HEAD~2..HEAD (8 files, the inline
    commit selector focused). Extra keyword arguments go to Scenario.start (env, cols, ...)."""
    repo = repos.git_repo(s.dir / "repo")
    start_kw.setdefault("cwd", repo)
    return s.start(*(args or ("-r", "HEAD~2..HEAD")), **start_kw)


def diff(s: Scenario, **start_kw: Any) -> Tui:
    """Open the 2-commit range and move focus from the commit selector to the diff."""
    return open_review(s, **start_kw).wait_for("Files · 0/8").keys("Escape")


@contextlib.contextmanager
def read_only_store(s: Scenario, name: str | None = None) -> Generator[None]:
    """The TUI's saved-session directories are read-only inside the block, so every save fails: a change made there
    stays unsaved until something saves again after the block. A session must have been saved already. SKIPs as root,
    which ignores directory permissions."""
    if os.getuid() == 0:
        s.skip("root ignores directory permissions")
    files = s.session_files(name)
    assert files, "no saved session yet: there is no store to make read-only"
    dirs = {d for f in files for d in (f.parent, f.parent.parent)}
    modes = {d: d.stat().st_mode for d in dirs}
    try:
        for d, mode in modes.items():
            d.chmod(mode & ~0o222)
        yield
    finally:
        for d, mode in modes.items():
            d.chmod(mode)


class FakeClipboard:
    """pbcopy, xclip and wl-copy that record stdin, first on the child's PATH, so a scenario neither touches the
    developer's clipboard nor depends on one existing. Create it BEFORE starting tuicr; read what was copied with
    `text()` (waits for it) and check `copied` for "nothing was copied"."""

    def __init__(self, s: Scenario, name: str | None = None) -> None:
        d = s.path_of(name or s.name)
        self.path = d / "clipboard.txt"
        bindir = d / "clipbin"
        bindir.mkdir(parents=True, exist_ok=True)
        if self.path.exists():
            self.path.unlink()
        for b in ("pbcopy", "xclip", "wl-copy"):
            f = bindir / b
            f.write_text(f'#!/bin/sh\ncat > "{self.path}.tmp" && mv "{self.path}.tmp" "{self.path}"\n')
            f.chmod(f.stat().st_mode | stat.S_IXUSR | stat.S_IXGRP | stat.S_IXOTH)
        s.pre_path.insert(0, str(bindir))
        s.env["XDG_SESSION_TYPE"] = "x11"

    def clear(self) -> None:
        """Remove any prior recorded copy so the next `text()` waits for a fresh write."""
        self.path.unlink(missing_ok=True)

    @property
    def copied(self) -> bool:
        """Something was copied already (the file exists)."""
        return self.path.exists()

    def text(self, timeout: float = TIMEOUT) -> str:
        """Wait for, then return, what the fake clipboard received."""
        return wait_file(self.path, timeout).read_text()


class FakeOpener:
    """`open` and `xdg-open` that record their arguments, first on the child's PATH, so opening a URL launches no
    browser. Create it BEFORE starting tuicr; `urls(n)` waits until n URLs were opened and returns them all."""

    def __init__(self, s: Scenario, name: str | None = None) -> None:
        d = s.path_of(name or s.name)
        self.path = d / "opened.txt"
        bindir = d / "openbin"
        bindir.mkdir(parents=True, exist_ok=True)
        if self.path.exists():
            self.path.unlink()
        for b in ("open", "xdg-open"):
            f = bindir / b
            f.write_text(f'#!/bin/sh\nprintf "%s\\n" "$@" >> "{self.path}"\n')
            f.chmod(f.stat().st_mode | stat.S_IXUSR | stat.S_IXGRP | stat.S_IXOTH)
        s.pre_path.insert(0, str(bindir))

    def urls(self, count: int = 1, timeout: float = TIMEOUT) -> list[str]:
        """Wait until `count` URLs were opened, then return every URL opened so far."""
        wait_cmd(timeout, lambda: len(self._lines()) >= count)
        return self._lines()

    def _lines(self) -> list[str]:
        return self.path.read_text().splitlines() if self.path.exists() else []


class GitCalls:
    """A `git` first on the child's PATH that records each call's arguments (one line per call, space-joined) in the
    TUI's state dir, then runs the real git. It proves which Git backend served a review: only the CLI backend runs
    `git rev-parse --show-toplevel` (libgit2 opens the repository in-process). Create it BEFORE starting tuicr; it
    covers every later start (each TUI logs to its own dir, read with `calls(name)`)."""

    CLI_BACKEND = r"(^|.* )rev-parse --show-toplevel"  # after any leading `-c key=value` options

    def __init__(self, s: Scenario) -> None:
        self.s = s
        real = shutil.which("git")
        if not real:
            raise repos.Failure("e2e: git not found")
        bindir = s.dir / "gitbin"
        bindir.mkdir(parents=True, exist_ok=True)
        f = bindir / "git"
        f.write_text(f'#!/bin/sh\nprintf "%s\\n" "$*" >> "$XDG_STATE_HOME/git-calls.log"\nexec "{real}" "$@"\n')
        f.chmod(f.stat().st_mode | stat.S_IXUSR | stat.S_IXGRP | stat.S_IXOTH)
        s.pre_path.insert(0, str(bindir))

    def calls(self, name: str | None = None) -> list[str]:
        """The git calls the named TUI (default: the scenario's own) made so far."""
        log = self.s.path_of(name or self.s.name) / "state" / "git-calls.log"
        return log.read_text().splitlines() if log.exists() else []

    def cli_backend(self, name: str | None = None) -> bool:
        """The named TUI opened its repository with the CLI backend."""
        return any(re.fullmatch(self.CLI_BACKEND, c) for c in self.calls(name))


def minimal_path(directory: str | Path, *tools: str) -> str:
    """A PATH directory holding only the named tools (symlinks), for scenarios where the absence of a tool
    (az, gh, ...) must be deterministic rather than depend on the machine.
    Returns the directory; pass it as `path=` to Scenario.cli."""
    directory = Path(directory)
    directory.mkdir(parents=True, exist_ok=True)
    for t in tools:
        p = shutil.which(t)
        if not p:
            raise repos.Failure(f"e2e: {t} not found")
        link = directory / t
        if link.is_symlink() or link.exists():
            link.unlink()
        os.symlink(p, link)
    return str(directory)
