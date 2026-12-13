---
name: tuicr
description: Use tuicr's review CLI to read and add comments in active TUI review sessions, and launch tuicr in cmux, Rex, tmux, Zellij, or Herdr when a user needs an interactive review pane.
---

# tuicr Review Workflow

Use `tuicr review` as the default agent interface. The TUI is where the human
reviews code; the CLI is how the agent discovers active sessions, reads user
comments, and, only when appropriate, adds agent-authored comments.

## Core Rule

First decide which workflow the user is asking for:

1. **User-led review of agent-generated changes**
   - The user wants to inspect the patch and write comments in tuicr.
   - Your job is to open or find the session, then retrieve the user's comments
     with `tuicr review comments` when they say comments are ready. If you are
     explicitly waiting while the user reviews, poll the same command
     periodically and look for new comment IDs.
   - Do not add your own review comments, do not preemptively review your own
     patch, and do not impersonate the user's comments.

2. **Agent review of an AI-generated patch**
   - The user wants you to understand, critique, or summarize a patch.
   - You may inspect the patch and propose findings.
   - If you can confidently identify this workflow and the target session, add
     findings directly with `tuicr review add` and an explicit `--username`
     identifying the agent. Ask first when the workflow or session is ambiguous.

If the user's intent is ambiguous, ask which workflow they want.

## Attach To A Session

1. Determine the repository directory from the user's request, current working
   directory, or recent file operations. Ask if it is ambiguous.

2. List persisted sessions:

   ```bash
   tuicr review list --repo /path/to/repo   # checkout + its repo's PR sessions
   tuicr review list --repo owner/repo      # all sessions for a forge repo
   tuicr review list --all                  # every session across all repos
   ```

   `--repo` is a selector: a checkout path also surfaces PR sessions for that
   checkout's `origin` repo, and a forge coordinate like `owner/repo` matches
   local and PR sessions by owner/repo. Each row carries a `kind` (`local` or
   `pr`) and a usable `slug`. Use `--all` when you don't know the repo.

   `[]` with exit 0 also means "not a repo root" — a subdirectory returns it
   too. Pass the root, then `--all`, before concluding nothing is open.

3. Choose the session:
   - If the CLI clearly reports exactly one relevant active session with
     `"active": true`, attach to it.
   - If multiple sessions are active, or the correct session is not clear, ask
     the user which slug to use. One repo can hold a worktree and a
     commit-range session at once, and adding to the wrong one exits 0.
   - If the user provided a slug or session JSON path, use it directly.
   - For a PR review, pass the PR slug from the listing (e.g.
     `gh:owner/repo/pr/N`) to `--session`; it is self-contained and needs no
     `--repo`.
   - If there is no active session, start or wait for one as described below.
   - Until active-session discovery is formalized as a stable protocol, treat
     `"active": true` as a convenience signal. If slug resolution fails, ask the
     user for the slug or repo path used by the session.

The CLI works even if the agent is not running inside tmux, Zellij, or Herdr,
so do not require a multiplexer just to connect to an existing active session.

## Remove Saved Sessions

Remove an explicitly named session with `tuicr review rm --session <slug-or-path>`.
`rm` rejects an active session. Ask the user to close the owning TUI first.

Preview bulk removal before applying it:

```bash
tuicr review prune --empty --repo /path/to/repo --dry-run
tuicr review prune --older-than 30d --all --dry-run
```

`prune` skips active sessions in both modes. It checks which sessions match
again when it runs, so the deletion can include sessions absent from the
preview. Get approval for the scope and criterion before running without
`--dry-run`. If approval covers only individual reviews, use `rm` for those
sessions.

## Start A Session

When the user needs an interactive tuicr pane and no active session exists:

| Environment | Action |
|-------------|--------|
| `$CMUX_WORKSPACE_ID` is set | Run `tuicr-wrapper-cmux.sh /path/to/repo -- <scope>` |
| `$REX_BLOCK` is set | Run `tuicr-wrapper-rex.sh /path/to/repo -- <scope>` |
| `$TMUX` is set | Run `tuicr-wrapper.sh /path/to/repo -- <scope>` |
| `$ZELLIJ` is set | Run `tuicr-wrapper-zellij.sh /path/to/repo -- <scope>` |
| `$HERDR_ENV` is `1` | Run `tuicr-wrapper-herdr.sh /path/to/repo -- <scope>` |
| None is set | Tell the user you are waiting for them to start `tuicr` in the repo, then attach with `tuicr review list` after they say it is ready |

`<scope>` is `-w` for uncommitted working-tree changes or `-r <revset>` for a
commit range — always pass one explicitly so the user is never left to pick
staged/unstaged/commit-range manually in the TUI.

If more than one multiplexer marker is set, prefer the innermost multiplexer if
that is clear; otherwise ask. cmux hosts a Ghostty terminal, so `$TERM_PROGRAM`
reads `ghostty` inside cmux — check `$CMUX_WORKSPACE_ID`, not the terminal name.

tuicr supports both git and Jujutsu (jj) repositories, and jj workspaces may
have no `.git` directory at all. Do not pre-check the directory with
`git rev-parse` or refuse to launch because git does not recognize it; always
run the wrapper and let it validate the repository. The Herdr wrapper checks
only that the directory exists; tuicr itself reports a non-repository inside
the pane.

Wrapper paths are relative to this skill directory:

```bash
<skill-directory>/tuicr-wrapper-cmux.sh /path/to/repo -- -w
<skill-directory>/tuicr-wrapper-rex.sh /path/to/repo -- -w
<skill-directory>/tuicr-wrapper.sh /path/to/repo -- -w
<skill-directory>/tuicr-wrapper-zellij.sh /path/to/repo -- -w
<skill-directory>/tuicr-wrapper-herdr.sh /path/to/repo -- -w
```

The Herdr wrapper requires `jq` to read pane IDs and completion results from
Herdr's JSON responses. The Rex wrapper requires `jq` to read the new block ref
from `rex split --json`.

Every wrapper accepts pass-through tuicr arguments after `--`, which is how
you scope the review instead of leaving the scope selector for the user to
fill in — for example `-- -w` for uncommitted working-tree changes or
`-- -r <revset>` for a commit range. Always pass one of these explicitly when
launching a review pane.

If your tool supports command timeouts, use a long timeout, such as 10 minutes,
because the tmux, Zellij, and Herdr wrappers wait for the TUI to exit. The cmux
and Rex wrappers are the exception: they return as soon as the pane is running.
When another tuicr is already open where the new pane would go (the caller's
tmux window; the same repository under Zellij on Linux, where the check reads
`/proc`), the tmux and Zellij wrappers
wait for it to close before opening a new pane, for up to `TUICR_WAIT_TIMEOUT` seconds (default 300). If it is still open
after that, they exit 75 without opening anything: rerun the command, and don't
treat it as an empty review. A tuicr in another tmux window, such as another
agent session's, doesn't make the tmux wrapper wait.
The cmux wrapper prints the new surface ref between `=== TUICR SURFACE ===`
markers; capture it to close the pane later with
`cmux close-surface --surface <ref>`. The Rex wrapper prints the new block ref
between `=== TUICR BLOCK ===` markers; capture it to close the block later with
`rex block close <ref>`.

Wrapper environment variables:

| Variable | Wrappers | Values (default) |
|----------|----------|------------------|
| `TUICR_WAIT_TIMEOUT` | tmux, Zellij | seconds to wait for an open tuicr (300) |
| `TUICR_PANE_POSITION` | tmux | `top`, `bottom` (`top`); cmux and Zellij still map it to a direction |
| `TUICR_PANE_SIZE` | tmux | percentage of the calling pane (80) |
| `TUICR_PANE_DIRECTION` | cmux, Rex | `left`, `right`, `up`, `down` (`right`) |
| `TUICR_PANE_DIRECTION` | Zellij | `down`, `right`, `stacked` (`stacked`) |
| `TUICR_PANE_DIRECTION` | Herdr | `right`, `down` (`right`) |
| `CMUX_BIN`, `REX_BIN`, `ZELLIJ_BIN`, `HERDR_BIN`, `JQ_BIN` | matching wrapper | binary to run (`cmux`, `rex`, `zellij`, `herdr`, `jq`) |

Once the TUI creates its active session, use
`tuicr review list --repo /path/to/repo` to capture the slug. If your
environment cannot run another command while a blocking wrapper is waiting,
read the comments after the user exits tuicr.

## Reconstruct The Diff

To review a patch yourself, rebuild the diff the user sees. The slug's source
segment says which:

| Slug segment | Diff |
|--------------|------|
| `worktree/<head>`, `staged-and-unstaged/<head>` | `git diff HEAD` |
| `staged/<head>` | `git diff --cached` |
| `unstaged/<head>` | `git diff` |
| `commits/<base>..<head>` | `git diff <base>~1..<head>` |
| `worktree-and-commits/<base>..<head>`, `staged-and-unstaged-and-commits/<base>..<head>` | `git diff <base>~1` |
| `gh:…/pr/<n>` | `gh pr diff <n>` |
| `gl:…/pr/<n>` | `glab mr diff <n>` |
| other `…/pr/<n>` (`gt:`, `bb:`, `az:`, `ge:`) | that forge's diff for the PR |
| `file/<hash>` | none; the single `--file` target shown in full |
| `pristine` | none; every tracked file shown in full |

Range endpoints are inclusive and printed oldest-first, so `<base>` without
`~1` drops the first commit. Check the file count against the listing row's
`file_count`; a mismatch means every line number you derive will be wrong.

## Read User Comments

This is the main review loop for user-led review.

There is no push stream from tuicr to the agent. Read comments by running the
CLI on demand. After the user says comments are ready, or after the TUI exits,
run:

```bash
tuicr review comments --repo /path/to/repo --session <slug>
```

The command emits JSON. Each comment includes fields like:

- `id`
- `location`
- `path`
- `start_line`
- `end_line`
- `side`
- `comment_type`
- `author`
- `lifecycle_state`
- `content`

Treat these comments as the user's review feedback. `comment_type` is
`none` unless the user configured `comment_types` in tuicr's `config.toml`
(`$XDG_CONFIG_HOME/tuicr/config.toml`, else `~/.config/tuicr/config.toml`), so
expect untyped comments by default:

- `none`: untyped; read the content to decide whether it is a fix, a question
  or praise
- `issue`: blocking problem to fix first
- `suggestion`: consider implementing or explain why not
- `note`: answer or acknowledge
- `praise`: no action required

If you are waiting during an active review, poll this command about every 30
seconds and compare comment IDs with the previous result. Read immediately when
the user says comments are ready. Stop polling once the user says the review is
done or your tooling would block other work.

An empty result does not by itself mean the review didn't happen. `tuicr
review list` reports `reviewed_count`/`file_count` for the session (tuicr also
prints a `tuicr-summary:` line to stderr on exit, but the wrapper panes close
with it). If `reviewed_count` equals `file_count`, zero comments is a
legitimate "nothing to flag" outcome — treat the review as complete, don't ask
the user to confirm. A session the TUI created that has no comments and no
reviewed files is deleted on exit, so no row after exit means nothing was
reviewed or commented. Ask whether the user saved comments in the intended
session, or whether another active session should be selected, when
`reviewed_count` is less than `file_count` (the user quit before reviewing
everything) or the row is gone. If the review may have continued while you
were working, rerun `tuicr review comments` before claiming completion.

## Add Agent Comments

Only add comments when the workflow allows it and, for agent-authored review,
after the user approves writing them into tuicr.

Defaults:

- Prefer line comments when a specific file and line are known.
- Use file comments for file-scoped feedback.
- Use review-level comments only for whole-review summaries.
- `--type` defaults to `none` (untyped). Pass a type only when the user's
  `comment_types` config defines it (read `config.toml`, see above): a type
  that isn't configured is stored with no badge in the TUI, and warns on
  stderr when `comment_types` is set.
- Pass `--username` so agent comments are visually distinguishable.

Examples:

```bash
tuicr review add --repo /path/to/repo --session <slug> \
  --target-file src/main.rs \
  --line 42 \
  --side new \
  --username "Codex" \
  "Handle the empty case here."
```

```bash
tuicr review add --repo /path/to/repo --session <slug> \
  --target-file src/main.rs \
  --username "Codex" \
  "Consider splitting this file-level concern into a helper."
```

Omit `--target-file` for a review-level comment. Add `--end-line` for a range
comment. Use `--side old` for removed lines and `--side new` for added or
unchanged lines in the new file.

For structured input, use `--input` with literal JSON, `@path/to/file.json`, or
`-` for stdin. Supported target types are `review`, `file`, `line`, and
`line_range`. One object per call — an array is a parse error. The file key is
`file`, not `path`. `target.type` is inferred from the fields present:

```bash
tuicr review add --session <slug> --username "Codex" --input \
  '{"file":"src/main.rs","line":42,"side":"new","content":"Handle the empty case."}'
```

Then verify. A line outside the diff stores, prints back, and exits 0, but
never renders — invisible to the user, successful-looking to you. Re-read
`tuicr review comments` and check each `start_line` exists on the side you gave
(`new` for added or unchanged, `old` for removed). Check `author` to distinguish
your comments from the user's, and keep the returned `id`s to identify the exact
comments in later reads. Remove a misplaced comment with
`tuicr review delete --session <slug> --comment-id <id>`, then add it on a
line the diff shows.

## Attach A Guided Review

A guide orders the user's review: the changed files grouped into sections in
reading order, each with a short overview, and a one-line summary per file.
tuicr shows the sections in its file list and the current section's overview
above the diff. Write one when the user asks for a guide or walkthrough, or when
you open a review of a change you made that spans several areas. You know why
each change was made, so write it from that, not only from the diff.

1. Run `tuicr review guide prompt` and follow its instructions and JSON shape.
2. Use every path exactly as `tuicr review comments` or the diff names it. Put
   each changed file in one section's `diffs`, or in `unplacedFiles` for
   trivial files (lockfiles, generated code).
3. Attach it to the session the user has open:

```bash
tuicr review guide set --repo /path/to/repo --session <slug> guide.json
```

Or start a new review with it: `tuicr --guide guide.json` (add the same target
flags you would otherwise pass).

The command prints `missingFiles`: guide paths the session has no file for. Fix
those paths and set the guide again. The open TUI picks the guide up within a
second. Do not attach a guide to a review the user is in the middle of without
asking: it reorders their file list.

## Wrapper Export Output

When the user exports on exit, the tmux, Zellij, and Herdr wrappers print the
export captured through `tuicr --stdout` (the cmux and Rex wrappers don't
wait, so they never do):

```text
=== TUICR INSTRUCTIONS ===
...
=== END TUICR INSTRUCTIONS ===
```

If present, process those instructions. Otherwise use
`tuicr review comments`; it is the primary source of review feedback. If the
wrapper mentions clipboard export, ask the user to paste it only when the CLI
comments are unavailable.

## Multiplexer Tips

cmux:

- Switch panes: click the pane, or `cmux focus-pane --pane <ref>`
- Close tuicr: type `:q`; the pane closes itself. Force it with `cmux close-surface --surface <ref>`
- List panes: `cmux list-panes`
- Read a pane without focusing it: `cmux read-screen --surface <ref>`

Rex:

- Close tuicr: type `:q`; the block closes itself. Force it with `rex block close <ref>`
- List blocks: `rex block list`
- Read a block without focusing it: `rex capture --block <ref>`

tmux:

- Switch panes: `Ctrl-b` then arrow keys
- Close tuicr: type `:q`
- Resize panes: `Ctrl-b` then `Ctrl-arrow`
- Zoom pane: `Ctrl-b` then `z`

zellij:

- Switch panes: `Alt` + arrow keys
- Close tuicr: type `:q`
- Resize panes: `Ctrl-n`, then arrow keys
- Toggle fullscreen: `Alt-f`
- Cycle stacked panes: `Alt` + `[` / `]`

Herdr:

- Select a pane: click it in the Herdr UI
- Close tuicr: type `:q`; the wrapper then closes the review pane

## Error Handling

| Situation | Action |
|-----------|--------|
| Multiple plausible active sessions | Ask which session slug to use |
| No active session, cmux/Rex/tmux/Zellij/Herdr available | Start a new tuicr pane with the matching wrapper |
| No active session, no multiplexer | Tell the user you are waiting for them to start `tuicr` |
| cmux wrapper printed no surface ref | Run `cmux list-panes` to find the pane, or ask the user to start `tuicr` themselves |
| Rex wrapper printed no block ref | Run `rex block list` to find the block, or ask the user to start `tuicr` themselves |
| `tuicr` not installed | Tell the user to install tuicr |
| Not a repository | Ask for the correct repo directory |
| Comments are empty, but `reviewed_count` == `file_count` | Treat as a completed review with nothing to flag — don't ask |
| Comments are empty and `reviewed_count` < `file_count` | Confirm the selected session or ask the user to save/add comments |

## When Not To Use

- The user only wants raw `git diff` output.
- The user explicitly asks for a non-tuicr review workflow.
- The task is remote PR review and no tuicr PR session is involved.
