#!/usr/bin/env python3
# Covers audit finding 3 (tuicr-audit-v031) and PR #1106: `tuicr -A` (--all-files) launched from a subdirectory still
# honors the repository-root `.tuicrignore` and parent `.gitignore` rules (docs/CONFIG.md), on startup, after `:e`,
# and when `:sessions` resumes a saved `--file <dir>` directory review; the launch directory still scopes the file
# list, with cwd-relative display paths.
from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo = repos.git_repo(s.dir / "repo")
    # Tracked under src/, staged (so tracked) before .gitignore exists: the ignore rules still apply to tracked files.
    repos.write(repo / "src" / "scratch.log", "tracked log\n")
    repos.git(repo, "add", "src/scratch.log")
    repos.write(repo / ".tuicrignore", "src/lib.rs\n")
    repos.write(repo / ".gitignore", "*.log\n")

    # Control: repository-root launch excludes both files (7 fixture files + scratch.log - 2 = 6).
    tui = s.start("-A", cwd=repo)
    tui.wait_for("Files · 0/6").reject(r"lib\.rs|scratch\.log").expect(r"main\.rs")
    tui.quit()

    # Subdirectory launch: both repository-root rules apply to the cwd-relative display paths; only main.rs remains.
    tui = s.start("-A", cwd=repo / "src")
    tui.wait_for(r"Files · 0/\d+").settle()
    screen = tui.screen()
    assert "lib.rs" not in screen and "scratch.log" not in screen, (
        "repository-root ignore rules were ignored by a subdirectory --all-files launch:\n" + screen
    )
    tui.expect(r"Files · 0/1").expect(r"main\.rs")

    # `:e` re-reads the repository-root rules too, still matching the cwd-relative display paths.
    repos.write(repo / ".tuicrignore", "src/main.rs\n")
    tui.cmd("e").wait_for("Reloaded 1 files").expect(r"lib\.rs").reject(r"main\.rs|scratch\.log")
    tui.quit()

    # Save a `--file src` directory review keyed to repo/src, with a comment on main.rs.
    repos.write(repo / ".tuicrignore", "src/lib.rs\n")
    tui = s.start("--file", "src", cwd=repo)
    tui.wait_for(r"fn main|pub fn a")
    if "fn main" not in tui.screen():
        tui.keys("}").wait_for(r"fn main")
    tui.cursor_on(r"fn main").comment("resume me")
    tui.quit()

    # Resuming it from `:sessions` inside `tuicr -A` keeps the pristine backend and must still filter with the
    # repository-root rules, not the launch directory's (the files must not reappear until `:e`).
    tui = s.start("-A", cwd=repo / "src", keep=True)
    tui.wait_for("Files · 0/1").expect(r"main\.rs").reject(r"lib\.rs|scratch\.log")
    tui.cmd("sessions").wait_for(" SELECT ").wait_for("1 comments")
    tui.keys("Enter").wait_gone(" SELECT ")
    tui.wait_for("worktree/file").settle()  # the resumed directory review, not the pristine session
    screen = tui.screen()
    assert "Files · 0/1" in screen and "lib.rs" not in screen and "scratch.log" not in screen, (
        "resuming a saved directory review inside a subdirectory --all-files launch ignored repository-root rules:\n"
        + screen
    )
    tui.expect("resume me")
    tui.quit()
