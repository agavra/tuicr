#!/usr/bin/env python3
# Covers #764: export the bundled skill outside a checkout and refresh it without touching unrelated files.
from pathlib import Path

from e2e import E2E_DIR, Scenario, repos, scenario


def bundle(directory: Path) -> dict[str, tuple[bytes, int]]:
    return {p.name: (p.read_bytes(), p.stat().st_mode & 0o111) for p in directory.iterdir()}


@scenario
def main(s: Scenario) -> None:
    plain = repos.fresh(s.dir / "plain")
    dest = repos.empty_repo(s.dir / "repo") / ".agents/skills/tuicr"
    expected = bundle(E2E_DIR.parent / "skills/tuicr")

    result = s.cli_result("skill", "export", dest, cwd=plain)
    assert result.rc == 0, f"skill export failed (exit {result.rc}): {result.out}"
    assert bundle(dest) == expected, "exported files differ from the bundled skill"

    (dest / "SKILL.md").write_text("local edit")
    sentinel = dest / "keep.txt"
    sentinel.write_text("unrelated")
    edited = bundle(dest)
    result = s.cli_result("skill", "export", dest, cwd=plain)
    assert result.rc == 1 and str(dest) in result.out and "--force" in result.out, result.out
    assert bundle(dest) == edited, "export changed files despite a collision"

    result = s.cli_result("skill", "export", dest, "--force", cwd=plain)
    assert result.rc == 0, result.out
    assert bundle(dest) == expected | {sentinel.name: edited[sentinel.name]}, "refresh changed the wrong files"
