"""Polling waits on state outside the screen: files, conditions. Each polls every 100 ms and fails with evidence."""

from __future__ import annotations

import time
from collections.abc import Callable
from pathlib import Path

from .core import TIMEOUT, Failure, grep


def polls(timeout: float, step: float) -> int:
    return max(1, int(timeout / step + 0.5))


def wait_file(path: str | Path, timeout: float = TIMEOUT) -> Path:
    """A non-empty file appears. Returns the path."""
    p = Path(path)
    for _ in range(polls(timeout, 0.1)):
        if p.exists() and p.stat().st_size > 0:
            return p
        time.sleep(0.1)
    raise Failure(f"{p} did not appear within {timeout:g}s")


def wait_grep(path: str | Path, pattern: str, timeout: float = TIMEOUT) -> Path:
    """The file exists and a line matches the regex."""
    p = Path(path)
    for _ in range(polls(timeout, 0.1)):
        if p.exists() and grep(pattern, p.read_text(errors="replace")):
            return p
        time.sleep(0.1)
    raise Failure(
        f"no line matching /{pattern}/ in {p} within {timeout:g}s",
        p.read_text(errors="replace") if p.exists() else None,
    )


def wait_cmd(timeout: float, check: Callable[[], object]) -> None:
    """Poll until the callable returns truthy."""
    for _ in range(polls(timeout, 0.1)):
        if check():
            return
        time.sleep(0.1)
    raise Failure(f"condition never held within {timeout:g}s: {getattr(check, '__name__', None)}")
