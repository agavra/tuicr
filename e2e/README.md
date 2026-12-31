# tuicr end-to-end tests

These scenarios drive the **real tuicr binary** inside a private tmux server and assert on what is on the
screen, on files tuicr writes, and on the calls it makes to **fake** forge CLIs (`gh`, `glab`, `tea`, `bkt`)
and a fake Gerrit REST server. No real forge, network or credentials are involved. They cover what unit tests
cannot see: long-lived UI state, mouse/paste/resize handling, terminal rendering, CLI wiring, persisted sessions
and the submit → refetch lifecycle.

```sh
cargo build --release
export TUICR_BIN=target/release/tuicr
uv run --python 3.14 e2e/run.py                 # everything (parallel, default up to 4 jobs)
uv run --python 3.14 e2e/run.py -j 1            # serial run (or E2E_JOBS=1)
uv run --python 3.14 e2e/run.py --sample 30     # random sample of 30 scenarios (prints --seed)
uv run --python 3.14 e2e/run.py pr/submit tree/ # filters: substrings of <area>/<behaviour>
uv run --python 3.14 e2e/run.py --list          # names only
uv run --python 3.14 e2e/selftest/run.py        # tests of the harness itself (no tuicr needed)
```

Exit status is 0 only if at least one scenario ran and none failed. Results per scenario are `PASS`, `FAIL`
(assertion, crash or timeout), `SKIP` (scenario exit 77, e.g. no Mercurial) and `QPASS`/`QFAIL` for
quarantined scenarios (see below). A scenario proves it ran: `@scenario` ends by printing `E2E-RAN <name> rc=<rc>`,
and an exit 0 or 77 without that line (a script that never reached `@scenario`) is a `FAIL`, as is a body that calls
`sys.exit(0)`. Logs, final screenshots (`*.screen.txt`), fake-forge call logs
(`*.forge.log`) and `results.json` (a list of `{name, result, seconds, log}`) land in `$E2E_OUT` (default `$E2E_ROOT/out`).

## Requirements

| Tool | Version | Notes |
|---|---|---|
| tmux | 3.4+ (developed on 3.8) | provides the pty; no display or attached terminal needed |
| Python | 3.14+, standard library only | runner, scenario library (`lib/e2e/`), fakes, selftest; provision it with [uv](https://docs.astral.sh/uv/): `uv run --python 3.14 e2e/run.py` |
| git | any recent | fixtures; sparse/CLI backend scenarios use the git CLI; `E2E_GIT` picks one (see below) |
| Mercurial | real `hg` (not Sapling) | `local/hg_*`; SKIP without it, FAIL with `E2E_REQUIRE_HG=1` |
| Jujutsu | real `jj` (tested with 0.47) | `local/jj_*`; SKIP without it, FAIL with `E2E_REQUIRE_JJ=1`; `E2E_JJ_DIR` names the directory holding it |

Python lint, format and type checks (`uvx ruff`, `uvx ty`; needs [uv](https://docs.astral.sh/uv/)) are set up in
[CONTRIBUTING.md](../CONTRIBUTING.md#python-checks); scenarios must pass them (typed `main(s: Scenario) -> None`).

Locale: tuicr and tmux run in UTF-8 (`en_US.UTF-8` if installed, otherwise `C.UTF-8`; override with
`E2E_LOCALE`). The terminal is 160x45 (`E2E_COLS`/`E2E_ROWS`). Linux and macOS are supported.

Environment knobs: `TUICR_BIN` (required), `E2E_JOBS` (parallel workers, default `min(4, cpu_count)`; overridden by `-j`/`--jobs`), `E2E_ROOT` (scratch, default a fresh temp dir), `E2E_OUT`,
`E2E_SOCKET` (tmux socket, default unique per run), `E2E_SCENARIO_DIR` (scenario root, default `e2e/scenarios`), `E2E_SCENARIO_TIMEOUT` (seconds per scenario, default 120), `E2E_SETTLE_QUIET` (default quiet period of `settle`; the defaults of both are under `[tool.tuicr-e2e]` in `pyproject.toml`, the environment wins),
`E2E_TIMEOUT` (default wait, 10 s; the harness's other timeouts derive from it), `E2E_REJECT_WINDOW` (default window
of `reject`, 0.04 × `E2E_TIMEOUT` = 0.4 s), `E2E_HG_DIR` (directory holding a real `hg`), `E2E_REQUIRE_HG=1`,
`E2E_REQUIRE_JJ=1`, `E2E_JJ_DIR`, `E2E_REQUIRE_SKIPS_ZERO=1` (CI: a skip is a failure), `E2E_KEEP_ROOT=1`, `E2E_INSTALL_SH` / `E2E_INSTALL_REV`
(the installer script for `cli/install_script_without_tty`; default `upstream/site`, SKIP when unavailable),
`E2E_GIT` (the git binary for fixtures and for tuicr; default: on macOS the toolchain git `xcrun -f git` names, which
skips the `/usr/bin/git` shim, else `git` on PATH. It is resolved once per run and linked as `git` from a private
directory that goes first on both the harness's and the child's PATH).
`PYTHONPATH` is set by `run.py` (`e2e/lib`); to run a Python scenario by hand set it yourself (see Debugging).

## Layout

```
e2e/
  run.py              runner: select, run each scenario in its own process group, timeout (kills the tree), classify, report
  pyproject.toml      ruff/ty config and the runner defaults ([tool.tuicr-e2e])
  lib/e2e/            the Python scenario library (stdlib only, Python 3.14+), one module per responsibility
    core.py             environment, git/hg/locale isolation, Scenario (start, cli, sessions), @scenario, Failure/NoPane
    tui.py              terminal driver: Tui keys/type/click/paste/resize, screen, wait_for/wait_gone/reject/settle/wait_exit,
                        cursor_on, comment/cmd/save/quit, fake-forge call log readers
    waits.py            wait_file, wait_grep, wait_cmd (state outside the screen)
    repos.py            fixture repositories (git_repo, git_merge_base, pr_repo, wide_repo, long_file_repo, hg_repo, jj_repo, use_hg/use_jj)
    sgr.py              cell colours of a captured screen
    flows.py            open_review/diff, read_only_store, FakeClipboard (recording pbcopy/xclip/wl-copy), FakeOpener (recording
                        open/xdg-open), minimal_path
    forge.py            pr_open/forge_open, pr_comment, gerrit_open (REST server), pr_editor_snapshot
    ttyrelay.py         a pty between the pane and tuicr that logs how each synchronized frame arrives (argv, frames)
  fakeforge/          ONE fake-forge core (core.py) + thin adapters gh.py glab.py tea.py bkt.py, gerrit.py (REST server);
                      main.py is the shared entry point the bin/ wrappers exec
  bin/                gh glab tea bkt: wrappers that exec fakeforge/main.py <tool>; the harness puts copies that run it
                      in-process (one process launch per call) first on the child's PATH
  data/               fixture data per forge (github/, gitlab/, gitea/, bitbucket/, gerrit/), variant overlays
  scenarios/<area>/<behaviour>.py
  selftest/           run.py: tests of the runner and the library (false-green paths, timeout kill, skip, zero selection);
                      scenarios/, scenarios-hung/ and scenarios-settle/ are the scenarios it runs
```

Areas: `local` (git/hg/commit selection), `tree`, `diff`, `comments`, `review` (marks, persistence), `theme`,
`input` (prompts, mouse, paste, selection), `help`, `ui`, `export`, `syntax`, `cli`, `pr` (GitHub PR flows), and one
per other forge: `gitlab`, `gitea`, `bitbucket`, `gerrit`, `azure`.

## Writing a scenario

A scenario is a short script named after the **behaviour it checks** (`pr/review_threads_reply_resolves.py`, not after a
PR or a unit). Put the PR/issue it covers in the header comment (`# Covers #901: ...`). Scenarios are Python only.

```python
#!/usr/bin/env python3
# Covers #123: filtering by `^src/` narrows the tree and the diff.
from e2e import scenario


@scenario
def main(s):  # s: the Scenario (name, scratch dir, environment, cleanups)
    tui = s.diff()  # fixture repo, range of 2 commits, focus on the diff
    tui.keys(";h").settle()  # focus the file tree
    tui.keys("i", "^src/", "Enter")
    tui.wait_for("Files · 0/2").wait_gone(r"README\.md")
    tui.quit()
```

`@scenario` runs `main(s)` and owns the exit status (0 pass, 1 fail, 77 skip). A failure prints the message, the
scenario's own `file:line: source` and the evidence (the screen, a log); no traceback from the library. Plain `assert`
works and reports the same way: give it a message (`assert x == y, f"... {x}"`).

### The API

Patterns are Python regexes matched **line by line** against the screen (like `grep -E`). Waits and key methods return
the `Tui`, so steps chain: `tui.cmd("theme").wait_for("Switch Theme").keys("Enter")`.

`Scenario` (`s`): `s.name` (`<area>_<behaviour>`), `s.dir` (scratch dir, `s.path_of(name)` for another TUI's),
`s.start(*tuicr_args, cwd=, env=, keep=, name=, cols=, rows=)` (tuicr with `--no-update-check` in a tmux pane; `cwd`
defaults to `<scratch>/work`; `env` is a **dict** of extra child variables; `keep=True` keeps home/data so a restart sees
saved sessions; `name=` starts a second TUI), `s.start_cmd(argv, ...)` (any command, same environment),
`s.start_redirected(*args, stdout=, stderr=, ...)` (`start` with output redirected to files), `s.start_stdin(diff, cwd=)`
(`--stdin` with the diff piped in),
`s.cli(*args, input=, env=, path=, cwd=, check=True)` (non-interactive tuicr, returns stdout, fails on a non-zero exit),
`s.cli_result(*args, cwd=)` (`.rc`, `.out` = stdout+stderr, never fails), `s.session()` (the one saved session, parsed JSON),
`s.session_comments()` (every comment text in it), `s.session_reviewed(path)` (a file's `reviewed` flag),
`s.session_json()`, `s.session_has(regex, allow_missing=False)` (fails when no session exists at all), `s.skip(reason)`, `s.on_exit(fn, *args)` (cleanups run in reverse order after
the TUIs stop; never install signal or atexit handlers), `s.allow_unexpected_forge_calls(pattern, count, why)`, `s.env` / `s.pre_path`
(variables and PATH directories applied to every later start; `use_hg`, `use_jj` and `fake_clipboard` add to them),
`s.cols` / `s.rows` (size of the next pane).

Fixtures: `s.diff()` / `s.open(*args)` (git fixture, tuicr started), `s.pr_open(variant)` / `s.forge_open(url, variant)`
(PR #1 through the fake `gh`/`glab`/`tea`/`bkt`, picked by the origin URL; `env=` for the fake), `e2e.pr_comment(tui, text)`,
`s.gerrit_open("root"|"threads", host=, project=, target=)` / `s.gerrit_stop()`, `e2e.forge.pr_editor_snapshot(s)`,
`e2e.forge.reload_merged_under_confirm(...)`, `e2e.forge.gerrit_wait_open(s, tui)`,
`e2e.flows.read_only_store(s)` (a block in which every session save fails), `e2e.sgr.cells(row)` / `.plain(row)` /
`.fg_colours(screen, text)` (cell colours of `screen(colors=True)`),
`s.fake_clipboard()` (create it before starting; `.text()` waits for what was copied, `.copied` says whether anything was),
`s.fake_opener()` (a recording `open`/`xdg-open`; create it before starting; `.urls(n)` waits for n opened URLs),
`e2e.flows.GitCalls(s)` (a recording `git` first on the child's PATH; `.calls(name)`, `.cli_backend(name)` proves `backend = "cli"` took effect; create it before starting),
`s.minimal_path(dir, "git")` (a PATH holding only those tools; pass as `path=` to `s.cli`), `s.use_hg()` / `s.use_jj()`
(SKIP without the real tool, FAIL with `E2E_REQUIRE_HG=1`/`E2E_REQUIRE_JJ=1`), and in `e2e.repos`: `git_repo`,
`empty_repo` (empty git repo on main), `three_commit_repo` (a.txt grown over c1..c3), `git_merge_base` (`.repo .base .main .topic`), `pr_repo`, `wide_repo`, `long_file_repo`, `hg_repo`, `jj_repo`, `git(repo, *args)`,
`run(cwd, *argv)`, `write(path, text_or_bytes)`. `e2e.ttyrelay.argv(log, *cmd)` wraps a command for `s.start_cmd` in a
pty of its own and logs each synchronized frame it draws; `e2e.ttyrelay.frames(log)` reads back `{"bytes", "reads"}` per
frame. `da1_only=True` answers the startup keyboard probe as tmux does, and `e2e.ttyrelay.controls(log)` reads back the
terminal-control requests the command made (e.g. `modify-other-keys:1`).

`Tui`: input `keys(*tmux_keys)`, `type(text)` (literal, `send-keys -l`), `click(col, row)`, `paste(text)`,
`resize(cols, rows)`, `kill()`; screen `screen(colors=, join=)`, `cursor_row()` (the diff cursor `▶`; the file tree's
columns are ignored), `colors_hash(*rows)` (rows are `1` or `(3, 30)`; no argument hashes everything), `alive()`,
`pane_exists()`, `exit_status()`; waits and checks `wait_for` (alias `expect`), `wait_gone`, `reject(pattern, window=)`,
`check(pattern, message)` (no polling), `settle(quiet=0.25)`, `wait_screen_change(before)`, `wait_exit(timeout,
status=0|"any")`; flows `quit()`, `cmd("w")`, `save()`, `comment(text, key="c")` (types literally, returns once the
editor closed back to `^ NORMAL ` with no status-line error and `text` is in the autosaved session JSON on disk), `cursor_on(regex)`; fake-forge log (see below)
`forge_mark()`, `forge_calls(where=, since=, notes=)`, `forge_count(regex)`, `forge_expect` / `forge_reject`,
`wait_forge_log(regex, timeout, count=1)`, `posts()` (review POSTs of the fake `gh`), `forge_posts(tool)`,
`mutations(tool)`. Timeouts default to `E2E_TIMEOUT` (10 s). Module functions: `wait_file(path)`, `wait_grep(path, regex)`,
`wait_cmd(timeout, callable)`, `grep(regex, text)`, `because(message)` (context manager: a failing wait inside reports your message plus the evidence), `must_fail(fn, message, exc)` (harness self-tests).

Rules that keep scenarios reliable:

* **Wait for the effect, never `sleep`.** After keys that start something asynchronous wait for the text it
  produces (`wait_for`/`wait_gone`), a file (`wait_file`, `wait_grep`), a condition (`wait_cmd`), a fake-forge call
  (`wait_forge_log`) or process exit (`wait_exit(timeout, status)`). For "the UI finished redrawing" with nothing
  specific to look for use `settle()` (screen unchanged for 0.25 s). `save()` runs `:w` and waits for `Saved to`.
* **Wait first, then assert absence.** `reject` only proves something is absent *now*; put a positive barrier
  (`wait_for`) before it, otherwise it passes before the app has reacted.
* **A missing pane is a failure.** Every screen query raises `NoPane` when the tmux pane is gone; never turn that into
  "text disappeared", "forbidden text absent" or "process exited". `alive()` raises too, it does not return False.
* **A dead pane is a failure.** The pane stays after its process exits (`remain-on-exit`), but every wait and check
  (`wait_for`, `wait_gone`, `reject`, `check`, `settle`, `wait_screen_change`, `cursor_on`) raises `DeadPane` once the
  process has exited, unless you pass `allow_dead=True` or a `wait_exit` already accepted the exit. A TUI that exits
  (with any status) without a `wait_exit` accepting it fails the scenario at teardown; `kill()` is deliberate and exempt.
* **Forge-log assertions see calls, not notes, and can start at a step.** Each fake-forge record is a call
  (`tool`, `argv`, `stdin`; parsed: `body` = stdin decoded, `method` in any spelling) or a note about one
  (`UNEXPECTED…`, `HELD…`, `RELEASED…`, `injected failure`). Readers return calls only (`notes=True`: notes only) and
  only records at or after `since=tui.forge_mark()`. Regexes match one JSON line per record with stdin **decoded**
  (`"stdin": {"body": "x"}`) and non-ASCII kept; prefer predicates: `tui.forge_calls(where=lambda c: c["method"] ==
  "POST", since=mark)`. A forge-log wait is not a screen barrier: the call is logged before tuicr renders the answer.
* **Fakes fail loudly.** A call a fake has no fixture for, an adapter that raises (e.g. a missing fixture file) and,
  for the fake Gerrit, an unknown route or a non-GET method are logged with an `UNEXPECTED` note and fail the scenario
  at exit (tuicr treats some forge errors as best effort, so the exit code alone would hide it). A scenario that provokes
  one on purpose declares it with `s.allow_unexpected_forge_calls(pattern, count, why)`: exactly `count` UNEXPECTED
  log lines matching the regex `pattern`; any other UNEXPECTED call, or a different count, still fails.
* **Exit status is checked.** `wait_exit` requires status 0 unless you pass the expected one (or `"any"`); `s.cli`
  fails on a non-zero exit, `s.cli_result` returns `.rc` and `.out`.
* **Assert on structure, not text.** Parse JSON (`s.session()`, `json.loads(s.cli(...))`, `tui.posts()`) and assert on the
  fields instead of grepping a dump.
* **No machine assumptions.** Use `s.dir`-relative paths and the library's fixtures; tools the child needs are on its PATH.
  To make a tool's *absence* deterministic use `s.minimal_path`. Environment goes in dicts (`env={"EDITOR": path}`), not
  strings. No CPU or IO load generators in a scenario.
* Skip with `s.skip("reason")`. If a scenario is known to fail for a product/docs reason, declare a module-level
  `QUARANTINE = "<reason>"` in it (run, reported as QPASS/QFAIL, never gating) instead of ignoring the failure. A
  quarantine covers a failing body only: a quarantined scenario that skips is reported `SKIP` (so
  `E2E_REQUIRE_SKIPS_ZERO` sees it) and one that times out `FAIL`.
* Text assertions use short, distinctive fragments, not full-screen snapshots; coordinates and colours are used only
  where the behaviour *is* the coordinate or colour (mouse hit areas, themes).

### Fake forges

`fakeforge/core.py` owns the call log (`$E2E_FORGE_LOG`, one JSON per call, each written with a single `O_APPEND`
write), fixture lookup with variant overlays
(`E2E_VARIANT`, or `E2E_VARIANT_FILE` to change what the forge serves mid-run), per-run state files, and the
exit conventions (97 = unexpected call). An adapter (`gh.py`, ...) only maps that forge's REST/GraphQL routes to
fixture files under `data/<forge>/`. To teach a fake a new route add the fixture file and one `if` in the adapter.
Which fake answers is decided by the repository's origin URL (`s.forge_open(url)`).

## Debugging a failure

1. Read `$E2E_OUT/<area>/<behaviour>.log`: it names the failed step (`at <scenario>:<line>`) and prints the evidence, e.g. the screen it saw.
2. `$E2E_OUT/<area>_<behaviour>.screen.txt` is the final screen; `*.forge.log` the fake-forge calls.
3. Re-run only that scenario with the scratch dir kept: `E2E_ROOT=/tmp/e2e E2E_KEEP_ROOT=1 uv run --python 3.14 e2e/run.py area/behaviour`.
4. Watch it live: run the scenario by hand (`PYTHONPATH=e2e/lib TUICR_BIN=... python3 e2e/scenarios/<area>/<behaviour>.py`), then
   `tmux -L <socket> attach -t e2e-<area>_<behaviour>` (the socket name is `$E2E_SOCKET`, printed by `ps`).
5. A timeout sends SIGTERM to the scenario's process tree (so its teardown still saves screenshots and forge logs), then
   SIGKILL 3 s later; look for `exceeded ...s` in the log.

## CI

`.github/workflows/e2e.yml` runs the suite on ubuntu-latest and macos-latest with real Mercurial and Jujutsu (`E2E_REQUIRE_HG=1`, `E2E_REQUIRE_JJ=1`) and `E2E_REQUIRE_SKIPS_ZERO=1`, so any SKIP fails the job. It runs the harness self-test (`e2e/selftest/run.py`) before the suite, provisions Python with `astral-sh/setup-uv` (`uv run --python 3.14`), and uploads `$E2E_OUT` as an artifact on failure. See [COVERAGE.md](COVERAGE.md) for what is covered.
