# Command Line Reference

Every flag and subcommand `tuicr` accepts, plus the environment variables it
reads and the output it produces for scripts and agents. `tuicr --help` is the
same list in condensed form.

Related references: [CONFIG.md](CONFIG.md) for the config file and themes,
[KEYBINDINGS.md](KEYBINDINGS.md) for keys and `:` commands inside the TUI, and
[REVIEW_CLI.md](REVIEW_CLI.md) for the `tuicr review` subcommands in full.

## Commands

| Form | What it does |
|---|---|
| `tuicr` | Open the TUI on the review target selector |
| `tuicr tui` | Same TUI, explicit subcommand |
| `tuicr pr [target]` (`tuicr mr`) | Review a pull request, merge request, or Gerrit change |
| `tuicr tui pr [target]` (`tuicr tui mr`) | Same, under the explicit TUI subcommand |
| `tuicr review list` | List persisted review sessions |
| `tuicr review add` | Add a local draft comment to a session |
| `tuicr review comments` (`tuicr review get`) | Print a session's comments |
| `tuicr review delete` | Delete one local draft comment (`--comment-id <ID>`) |
| `tuicr review clearc` | Clear every comment in a session, keeping review marks |
| `tuicr review clear` | Clear every comment and review mark in a session |
| `tuicr review rm` (`tuicr review remove`) | Remove one inactive saved session; `--empty` protects sessions with comments or reviewed state |
| `tuicr review prune` | Remove inactive sessions matching `--empty` or `--older-than DURATION`; scope with `--repo` or `--all`, preview with `--dry-run` |
| `tuicr skill export <DIR> [--force]` | [Export the bundled agent skill](#exporting-the-agent-skill) |
| `tuicr update [VERSION]` | Update the installed binary |

`mr` is an alias of `pr`, and `get` an alias of `comments`; they behave
identically. `<target>` accepts a bare `<number>`, `<owner/repo#N>`, or a PR
URL. [REVIEW_CLI.md](REVIEW_CLI.md) lists the flags of every `tuicr review`
subcommand.

Without a target, `tuicr pr` reviews the open PR for the branch checked out in
the current directory, like `gh pr view`. It finds the PR on the same repository
a bare number would use (`--repo-url` / `--remote` first, then the checkout's
`origin`, or its upstream for a fork). GitHub, GitLab, Gitea/Forgejo, Bitbucket and Azure
DevOps match the PR whose head branch is the checked-out branch, scanning at most
1,000 open PRs. Gerrit matches the `Change-Id` trailer of the `HEAD` commit. The
command fails, naming `tuicr pr <number>` as the way out, when no PR matches, when
several do (the same branch name opened from different forks), on a detached
`HEAD`, or outside a checkout.

`tuicr update` takes an optional SemVer version to install a specific release,
including an older known-good one. It only accepts a version number — there is
no `latest` keyword; omit the argument to get the newest release. Pinning a
version works only for Cargo and direct-binary installs; for a Homebrew, Mise or
Nix install it fails with exit code 1.

It updates through the manager that owns the executable. Homebrew upgrades the
formula named in the keg's `INSTALL_RECEIPT.json` (`tuicr` for homebrew-core,
`<tap>/tuicr` for a tap). When the receipt is unreadable or names no tap, it
still runs `brew upgrade tuicr` and prints a one-line stderr warning that the tap
could not be determined. These installs are refused with exit code `1` and a
hint naming the right command:

| Install | Detected by | Update with |
| --- | --- | --- |
| pacman / AUR | listed in the pacman local database | `sudo pacman -Syu` (or an AUR helper) |
| Home Manager | linked from a Home Manager generation under `$XDG_STATE_HOME` (default `~/.local/state`) or `/nix/var/nix/{profiles,gcroots}/per-user/$USER` | `home-manager switch` (or `nixos-rebuild` / `darwin-rebuild switch` for the system module) |
| Declarative Nix profile | linked from `/etc/profiles/per-user/$USER` (`users.users.<name>.packages`, Home Manager `useUserPackages`) or `/run/current-system/sw/bin` (`environment.systemPackages`) | `home-manager switch`, `nixos-rebuild switch`, or `darwin-rebuild switch` |

There is no `tuicr help` subcommand. Use `-h` / `--help`, which also works per
command (`tuicr review add --help`).

### Exporting the agent skill

Run this command from your repository root to install the skill for that project.

```bash
tuicr skill export .agents/skills/tuicr
```

tuicr creates the directory and any missing parents, then writes `SKILL.md`
and its scripts directly into that directory. You can choose any destination,
including a dotfiles checkout. The files come from the installed binary, so
export works offline and outside a repository.

If a bundle file already exists, export stops before writing any files. After
upgrading tuicr, run `tuicr skill export .agents/skills/tuicr --force` to refresh
the bundle. This replaces local edits to regular bundle files and leaves
unrelated files alone. Even with `--force`, tuicr refuses symlinks, directories
and other non-regular files at bundle paths.

Export exits with `0` on success, `1` on a collision or I/O error, and `2` for
invalid arguments such as a missing directory argument or a conflicting TUI flag.

## Flags

These apply to the TUI and can be given on the bare command, on `tui`, or on
`pr` / `mr`. When the same option appears at more than one level, string values
take the last one given and boolean flags stay on once set, so
`tuicr --stdout tui pr 125 --theme nord-dark` is valid. A revision review
collects every `--file` path in order. Scope conflicts are checked on the merged
options, including flags split across levels. `pr` rejects the
local-review flags `-r`, `-w`, `-p`, `--file` and `-A`.

| Flag | Short | Value | Description |
|---|---|---|---|
| `--revisions` | `-r` | `REVSET` | Commit range / revset to review. Syntax depends on the VCS backend (`main..HEAD` for git, a jj revset for jj) |
| `--theme` | | `THEME` | Color theme. Bundled names resolve first, then `<config>/themes/<name>.toml` |
| `--appearance` | | `light`, `dark`, `system` | Appearance mode, used when no explicit theme is set |
| `--path` | `-p` | `PATH` | Filter the diff to a file or directory |
| `--working-tree` | `-w` | | Include uncommitted changes and skip the target selector |
| `--file` | | `PATH` | Annotate a file or directory with no VCS required. With a Git revision range, add an untracked file. Repeat to include more files |
| `--line` | | `N` | Start with the cursor on line `N` (new side). Requires `--file` or `--path`; not with `pr` |
| `--all-files` | `-A` | | Review every tracked file in the current repo |
| `--stdin` | | | Read a unified diff from stdin (use as `pager.diff`) |
| `--stdout` | | | Print the export to stdout instead of copying to the clipboard |
| `--no-update-check` | | | Skip the startup update check (same as `no_update_check` in the config) |
| `--repo-url` | | `URL` | Override the forge repo for PR operations |
| `--remote` | | `NAME` | Use a named VCS remote's fetch/pull URL for PR operations; conflicts with `--repo-url` |
| `--version` | `-V` | | Print the version and exit |
| `--help` | `-h` | | Print help and exit |

`--repo-url` accepts GitHub, GitLab, Gitea/Forgejo, Bitbucket, Azure DevOps, and Gerrit repos in HTTPS,
SCP-style SSH, or `ssh://` form — for example
`https://github.com/owner/repo`, `git@gitlab.com:owner/repo`, or
`https://dev.azure.com/org/project/_git/repo`. It is what to reach for when the
checkout's `origin` remote does not point at the forge repo you want to review
against.

If the repository is already configured as a remote, use its name instead:

```bash
tuicr pr 382 --remote staging-upstream
```

`--remote` discovers a Git repository from the current directory, including
subdirectories and colocated Jujutsu workspaces. Remote lookup does not run `jj`.
Non-colocated Jujutsu and Mercurial workspaces can use `--repo-url` instead.

- Git uses `git remote get-url <name>` and honors `url.<base>.insteadOf` rewrites.

The fetch/pull URL is used, not a push URL. A missing remote or unrecognized
forge URL is an error, not a fallback to another remote. The URL must identify
a repository on one of the supported forges.

Both `--remote` and `--repo-url` select the repository directly, without a fork-parent
lookup. They cannot be combined. When `--remote` is supplied, its lookup must
succeed before a full PR URL or `owner/repo#N` target takes precedence. Omit
`--remote` when using an explicit target outside a Git checkout.

### Scope selection

`--stdin` selects a standalone review scope and cannot be combined with other
scope flags. `--all-files` selects a review scope on its own. `--file` can be
used on its own or with `--revisions`. `--path` combines with
`--working-tree` and/or `--revisions`.

`--stdin` reviews a unified diff piped in on stdin, which makes tuicr usable as
a git pager. The diff is a static snapshot: there is no file watching, and
`:reload` asks you to re-run the command.

```sh
git diff origin/main | tuicr --stdin
git config pager.diff 'tuicr --stdin'
```

`--path` on its own implies `--working-tree`. Pair it with `-r` to filter a
commit range instead:

```bash
tuicr -p src/cli.rs                 # uncommitted changes to one file
tuicr -r main..HEAD -p src/cli.rs   # that file's changes across a range
```

### Reviewing untracked files with a Git range

Use one `--file` per untracked file to review it alongside the committed diff.

```bash
tuicr -r main..HEAD --file notes.md --file checklist.md
```

Paths are relative to the invocation directory or absolute. Each path must
point to an untracked regular file inside the Git checkout. Git-ignored files
are eligible when named explicitly. The files appear in the sidebar, and
their comments export with code comments from the same review. The files and
their comments stay visible whichever commits are selected. The draft paths
are saved with the review, so reopening the range or resuming the review from
the Sessions tab restores them; an explicit `--file` list replaces the saved
drafts with those live paths. A replaced draft's saved comments stay in the
review session and export (the Sessions row still counts them), and opening or
resuming the review warns that they remain. A saved draft that was deleted,
became tracked, or overlaps the revision diff is skipped with a warning on
every reopen or resume; its saved path and comments stay with the review, so
restoring the file brings the draft and its comments back. After editing a
file on disk, use `:e` to reread it. Existing comments keep their original line
numbers.

You can also use this to review a draft PR description saved in a local file.

### Starting at a line

`--line N` puts the cursor on source line `N` of the first file in the review,
on the new side, and centers it. With a revision range and explicit files, it targets
the first `--file` path. It requires `--file` or `--path` and cannot be combined
with `tuicr pr`.

```bash
tuicr --file README.md --line 42      # annotate a file, starting at line 42
tuicr -p src/cli.rs --line 120        # uncommitted changes, starting at line 120
```

The jump works like `:N`. A line inside collapsed context expands to reach it,
and a line outside the diff lands on the nearest line with a status message.
Editors and viewers can use it to hand off the line the user is looking at.

`--revisions` accepts leading hyphens, so revsets like `-r -3` reach the VCS
rather than being read as another flag.

TUI flags cannot be mixed with `review` or `update`, which do not open a TUI:

```bash
tuicr --stdout review list
# error: TUI options cannot be used with `tuicr review`; run `tuicr review --help` for command options
```

## Environment variables

No flag reads an environment variable as a fallback — anything below either
configures something with no flag equivalent, or is read by a tool tuicr shells
out to.

| Variable | Effect |
|---|---|
| `EDITOR` | Editor used by `e` and `:edit`. The config `editor` setting wins; `vi` is the last resort |
| `XDG_CONFIG_HOME`, `HOME`, `APPDATA` | Locate the config directory. See [CONFIG.md](CONFIG.md) |
| `TUICR_PROFILE` | Write a startup/render profile log. See below |
| `TUICR_PROFILE_FILE` | Path for that log, overriding the default location |
| `AZURE_DEVOPS_SERVER_URL` | Hostname of a self-hosted Azure DevOps Server / TFS so its remotes are recognized as Azure DevOps. Requires a PAT. See [AZURE.md](AZURE.md) |
| `AZURE_DEVOPS_EXT_PAT`, `AZURE_DEVOPS_PAT` | Azure DevOps PAT. Checked in that order; without one tuicr falls back to `az rest`. See [AZURE.md](AZURE.md) |
| `GERRIT_URL` | Gerrit server root; also identifies Gerrit remotes on otherwise neutral hostnames. See [GERRIT.md](GERRIT.md) |
| `GERRIT_USERNAME`, `GERRIT_PASSWORD` | Gerrit REST API credentials. `GERRIT_PASSWORD` must be an HTTP password, not the account password |
| `GITLAB_SUBFOLDER` | Subfolder a self-hosted GitLab is installed under (`gitlab` for `https://example.com/gitlab/`). Read by `glab` and by tuicr, and overrides `glab`'s per-host `subfolder` setting. See [GITLAB.md](GITLAB.md) |
| `TUICR_GLAB_DEBUG` | Log `glab` invocations for debugging. See [GITLAB.md](GITLAB.md) |
| `TMUX`, `ZELLIJ` | Prefer local clipboard tools before the OSC 52 relay in local multiplexers |
| `SSH_TTY`, `SSH_CONNECTION` | Prefer OSC 52 on non-macOS SSH sessions; macOS keeps `pbcopy` first |
| `REX_BLOCK` | Prefer OSC 52 clipboard writes to reach the Rex client's clipboard (non-macOS only; macOS keeps `pbcopy` first) |
| `TERM_PROGRAM` | When set to `rex`, prefer OSC 52 clipboard writes (non-macOS only; macOS keeps `pbcopy` first) |
| `OSC7577_TOKEN` | Set by a terminal that supports [OSC 7577](https://www.superlogical.com/rex/docs/build/program-resume): tuicr reports the command that reopens the review on start and clears it on quit. Not reported for `--stdin` or `--stdout`. tuicr removes it from the environment of every process it starts |
| `XDG_SESSION_TYPE` | Picks `wl-copy` on Wayland or `xclip` on X11 |
| `CARGO_HOME` | Cargo root `tuicr update` uses to tell whether the binary is a Cargo install (default `~/.cargo`) |
| `XDG_STATE_HOME` | State directory `tuicr update` checks for Home Manager generations (default `~/.local/state`) |

Set `TUICR_PROFILE` to `1`, `true`, `on`, or `yes` to log to
`tuicr-profile.<timestamp>.log` in the system temp directory. Any other
non-empty value is treated as the log path itself; `0`, `false`, `off`, `no`,
and an empty value disable profiling. `TUICR_PROFILE_FILE` overrides the path
either way, but only when `TUICR_PROFILE` is enabled.

## Output for scripts and agents

Two markers go to **stderr**, so they survive on the user's scrollback and stay
out of piped output:

```
tuicr-session: agavra/tuicr@main/worktree
tuicr-summary: reviewed 3/3 files, 2 comments added
```

`tuicr-session:` is printed once at startup, before the alternate screen is
entered, and names the session slug. Pass it straight to
`tuicr review comments --session <slug>` to read comments while the TUI is
still open, or after it exits. A PR session on a forge's default host is
`gh:owner/repo/pr/N`; on any other host (and always for Gerrit) the slug ends
in `@<host>`, e.g. `gh:owner/repo/pr/N@ghe.example.com`. `tuicr-summary:` is printed on exit, always —
including with zero comments, so a watcher can tell "reviewed everything, found
nothing" apart from "quit without looking".

`tuicr review add` also writes a `Warning: comment type '<id>' is not
configured; known types: …` line to stderr when `--type` names an id missing
from a configured `comment_types` list. The comment is still stored.

`--stdout` prints the export markdown to stdout when the TUI exits, with the
TUI itself rendered to `/dev/tty`. Combined with the two stderr markers, that
keeps stdout clean for a pipe.

Every `tuicr review` subcommand prints pretty JSON to stdout and nothing
else. There is no `--json` flag because JSON is the only format. See
[REVIEW_CLI.md](REVIEW_CLI.md) for the schemas.

`tuicr update` itself prints a single line describing what it did — updated,
already up to date, or completed through an external package manager. When it
delegates to a package manager (Homebrew, Cargo, Mise, Nix), that tool's own
output passes through before tuicr's line.

## Exit codes

| Code | Meaning |
|---|---|
| `0` | Success, including `--help` and `--version` |
| `1` | Startup failure (not a repository, forge auth, missing PR, bad `--file` path) or a failed `review`, `skill export` or `update` command |
| `2` | Usage error (unknown flag, conflicting flags, invalid `--appearance` value) or a theme that could not be resolved |

## Not provided

tuicr ships no man page and no shell completions. `tuicr --help` and this page
are the reference.

## Updating

```bash
tuicr update          # newest release
tuicr update 0.18.0   # a specific, e.g. known-good, release
```

`tuicr update` looks at where the running executable lives and updates it the
same way it was installed:

| Install | What `tuicr update` does |
|---|---|
| Install script or downloaded release binary | Replaces the binary in place with the matching GitHub release asset, after SHA-256 verification. Keeps the GNU or musl variant you run |
| Cargo (`~/.cargo/bin`) | `cargo install tuicr --force` |
| Mise | `mise upgrade github:agavra/tuicr --bump --yes` |
| Homebrew (a `Cellar/tuicr` path) | `brew upgrade` of the formula named in the keg's `INSTALL_RECEIPT.json` (`tuicr` for homebrew-core, `<tap>/tuicr` for a tap) |
| Nix profile (a `/nix/store` path) | `nix profile upgrade '.*tuicr.*'` |

Exact-version installs work for Cargo and direct binaries; for Homebrew, Mise or
Nix, use the package manager's own pinning. A `nix run` invocation is temporary
rather than installed: rerun it to get the current flake, or use
`nix profile install github:agavra/tuicr` for an installation `tuicr update` can
upgrade. pacman, Home Manager and declarative Nix installs are refused with a hint
naming the right command; see the table under [Commands](#commands).

## Version control backends

tuicr detects the repository type at startup, trying jj, then git, then
Mercurial.

Git uses libgit2 by default. It switches to the Git CLI backend on its own for
SHA-256 repositories (root commits included), reftable or split-index
repositories, and sparse checkouts (the last with a startup warning). Set
`backend = "cli"` in the config to always use the Git CLI
([CONFIG.md](CONFIG.md#git-diff-generation)).

The default libgit2 backend detects renames at libgit2's 50% similarity
threshold and honours Git's `diff.renames` (including `copies`) and
`diff.renameLimit` settings. Working-tree reviews include untracked files in
rename detection, so a move can show as `R` before it is staged.
