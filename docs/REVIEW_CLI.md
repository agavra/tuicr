# Review Session CLI

`tuicr review` exposes persisted review sessions without opening the TUI. It is
intended for scripts and coding agents that need to inspect or update tuicr's
saved review state.

Interactive TUI sessions create a persisted session file as soon as a review
target becomes active, so agents can resolve the announced slug immediately.
If that auto-created file still has no comments and no reviewed files when the
TUI exits, tuicr removes it.

While a TUI is open, tuicr records the active session in
`active_sessions.json` beside the storage manifest with the process id, slug,
session path, and last-seen timestamp. `tuicr review list` also includes an
`active` boolean so agents can select the live session without guessing from
timestamps.

Session arguments accept any of:

- a local slug from `tuicr review list`
- a PR slug, e.g. `gh:slatedb/slatedb/pr/1745` (PR slugs resolve without `--repo`)
- an absolute or relative path to a session JSON file (anything ending in
  `.json` or that exists on disk is treated as a direct path)

## Commands

```bash
tuicr review list --repo .                            # checkout + its repo's PR sessions
tuicr review list --repo slatedb/slatedb              # all sessions for a forge repo
tuicr review list --all                               # every session across all repos
tuicr review comments --session agavra/tuicr@main/worktree
tuicr review comments --session gh:slatedb/slatedb/pr/1745
tuicr review rm --session agavra/tuicr@main/worktree
tuicr review prune --empty --repo agavra/tuicr --dry-run
tuicr review prune --older-than 30d --all
```

All `tuicr review` commands emit JSON by default. Timestamps are RFC3339 strings
so callers can parse them without locale-specific handling.

## The `--repo` selector

`--repo` is a repo selector, not just a path. It accepts:

- a checkout path (default `.`) — matches that checkout's local sessions and,
  via its `origin` remote, any PR sessions for the same repo
- a forge coordinate: `owner/repo`, `host/owner/repo`, `forge:host/owner/repo`,
  or a repo / PR URL — matches local and PR sessions by `owner/repo`

This is how PR sessions become discoverable. PR review sessions are keyed by
forge coordinates rather than a local checkout, so naming the repo — either by
standing in its checkout or passing `--repo slatedb/slatedb` — surfaces them.
`list` emits a usable slug for each; pass a PR slug to `--session` to read or
annotate it (no `--repo` needed, since PR slugs are self-contained).

A PR slug names the forge's default host (`gh:` is github.com) implicitly. A PR
session on any other host (a GitHub Enterprise server, a self-hosted GitLab,
and always Gerrit) is listed and resolved with an `@<host>` suffix, e.g.
`gh:owner/repo/pr/42@ghe.example.com`; a hostless slug never reaches it.

```bash
# from anywhere:
tuicr review list --repo slatedb/slatedb
#   -> [ ..., { "slug": "gh:slatedb/slatedb/pr/1745", "kind": "pr", ... } ]
tuicr review comments --session gh:slatedb/slatedb/pr/1745
```

Azure DevOps repos live under `organization/project/repository`, so their
`owner` is `org/project` and a bare `owner/repo` selector cannot name them. Use
a URL form, which is recognized by host:

```bash
tuicr review list --repo dev.azure.com/myorg/myproject/_git/myrepo
tuicr review list --repo git@ssh.dev.azure.com:v3/myorg/myproject/myrepo
#   -> [ ..., { "slug": "az:myorg/myproject/myrepo/pr/123", "kind": "pr", ... } ]
```

GitLab groups nest the same way, so a repo under `group/subgroup` has
`group/subgroup` as its owner:

```bash
tuicr review list --repo https://gitlab.com/org/team/svc
tuicr review list --repo git@gitlab.com:org/team/svc.git
#   -> [ ..., { "slug": "gl:org/team/svc/pr/123", "kind": "pr", ... } ]
```

The `forge:<host>/<owner>/<repo>` form is the path tuicr stores for PR sessions
and keeps every owner segment, so `forge:dev.azure.com/myorg/myproject/myrepo`
and `forge:gerrit.example.org/a/tools` (owner `a`) select exactly that repo.
A path whose repo segment is empty (`forge:host/owner/.git`) is not a valid
selector.

`--repo` for `add`, `comments`, `delete`, `clearc`, `clear`, or `rm` is only consulted when resolving a
*local* slug; PR slugs and JSON paths ignore it. For `prune`, `--repo` defines
the cleanup scope and defaults to the current checkout. Pass `--all` instead to
consider sessions from every repo.

## Remove Sessions

`rm` deletes a saved session file. For the `clear` variants, see
[Delete and clear comments](#delete-and-clear-comments).

Remove one session by the same slug or JSON path accepted by `comments`:

```bash
tuicr review rm --session agavra/tuicr@main/worktree
tuicr review rm --session gh:slatedb/slatedb/pr/1745
tuicr review rm --session ./saved-session.json
```

`rm` returns a non-zero exit when the named session does not exist. Add
`--empty` to delete only when the session has no comments and no reviewed
files or hunks; a non-empty session is left in place and the command emits
`[]`.

An existing session file must contain valid session JSON, matching Sessions-tab
deletion. If it cannot be loaded, `rm` fails and leaves the file in place.

A session path that is a symlink identifies its backing review. Session deletion
removes the backing file and its matching index entries, leaving the symlink in
place.

An active TUI session is rejected. Close its TUI before removing the saved
session; a still-running TUI can recreate the file the next time it saves.

## Prune Sessions

Choose exactly one cleanup criterion:

```bash
tuicr review prune --empty                    # current checkout
tuicr review prune --empty --repo owner/repo  # one unambiguous repository
tuicr review prune --older-than 30d --all     # every repo
```

Unlike list discovery, pruning requires an unambiguous repository scope.
Shorthand such as `owner/repo` is allowed when the matching saved sessions
belong to one repository identity. Multiple reviews of that repository are
allowed. If the selector matches different repository identities, pruning
fails before deleting anything:

```text
Repository selector 'owner/repo' is ambiguous. It matches: gh forge:github.com/owner/repo, gh forge:ghe.example.com/owner/repo. Use a more specific selector to disambiguate.
```

Ambiguity is checked before age, emptiness, or activity filtering, including
with `--dry-run`. No matches emits `[]`. Use `--all` to explicitly select
every repository.

A checkout path selects its own local sessions and PR sessions for its
identifiable `origin` repository. Without an identifiable origin, it selects
only that checkout's local sessions. Repository identities include forge kind,
normalized host, owner, and name; originless local checkouts are distinguished
by canonical path. Legacy PR identities are verified from their session files.
Unverifiable legacy entries are excluded from selector-based scope; other
legacy file I/O errors stop pruning. If remote resolution would discard an
explicit HTTP service port, pruning rejects the selector. Use the canonical
`forge:host:port/owner/repo` form to name the stored identity directly.

`--empty` uses the persisted session contents, including reviewed hunks.
Manifest entries whose session file is already missing are also removed.
`--older-than` accepts human durations such as `12h`, `30d`, or `6weeks` and
uses the session's last-update timestamp.

Preview and apply both validate all existing candidates. Apply deletes files
only after validation succeeds for the entire batch.

Pruning skips active sessions. Use `--dry-run` to emit the same candidates
without changing session files or the manifest. Neither mode changes
active-session markers.

## Add Comments

Use flags for quick manual comments:

```bash
tuicr review add --session agavra/tuicr@main/worktree \
  --target-file src/main.rs \
  --line 42 \
  --side new \
  --type issue \
  "Handle the empty case here."
```

Target flags:

- omit `--target-file` for a review-level comment
- pass `--target-file <path>` for a file-level comment
- add `--line <n>` for a line comment
- add `--end-line <n>` for a range comment
- use `--side old|new` for inline comments
- use `--username <name>` to identify the comment author; otherwise tuicr uses
  the configured `username` or `"user"`

## Delete and clear comments

Delete one comment by id:

```bash
tuicr review delete --session agavra/tuicr@main/worktree --comment-id <id>
```

The id is the `id` field reported by `tuicr review comments`. Deleting a
comment that does not exist is an error. Only local drafts can be deleted: a
comment already pushed to the forge is refused with `Comment already pushed to
<forge> — read only in tuicr`.

Clear every local draft comment in a session:

```bash
tuicr review clearc --session agavra/tuicr@main/worktree
```

Comments already pushed or submitted to a forge are read-only and remain in the session. `clearc` keeps review marks. `clear` also resets them:

```bash
tuicr review clear --session agavra/tuicr@main/worktree
```

All three commands remove the session itself once nothing is left — no
comments and no review marks — the same cleanup the TUI performs on exit.
A session open in a running tuicr is kept, so an agent can empty it and keep
adding to it while the TUI watches. If the TUI created that session it removes
it on exit when still empty; otherwise the empty session stays behind, hidden
on the Sessions tab (`a` shows it, `dd` deletes it).

## Guided review

A guide groups a session's files into ordered sections with an overview each
(see [Guided review](KEYBINDINGS.md#guided-review)). Agents attach one to an
open review:

```bash
tuicr review guide prompt                      # the instructions ([guide] prompt) and JSON shape
tuicr review guide set --session <slug> guide.json
echo "$GUIDE_JSON" | tuicr review guide set --session <slug> -
tuicr review guide show --session <slug>       # the guide, or null
tuicr review guide clear --session <slug>
```

`set` accepts a guide (`{ title, intent, sections: [{ title, overview, diffs:
[{ file, summary }] }], unplacedFiles }`), also when it is wrapped under a
`guide` key. Text around a single JSON object is ignored, so an
agent's reply can be piped in as is. It replaces any guide the session had and
prints `{ "title", "sections", "missingFiles" }`, where `missingFiles` lists
guide paths the session has no file for. An open tuicr picks the guide up on its
next review poll (`review_watch_interval_ms`, 1 s by default), re-sorts the file
list and shows the guide panel. A guide counts as review state: a session that
holds only a guide is not removed as empty, and `guide clear` removes it once
nothing else is left.

## JSON Input

For machine input, pass a JSON payload with `--input`. The value can be literal
JSON, `@path/to/payload.json`, or `-` to read stdin.

```bash
tuicr review add --session agavra/tuicr@main/worktree --input - <<'JSON'
{
  "type": "issue",
  "content": "Handle the empty case here.",
  "file": "src/main.rs",
  "line": 42,
  "side": "new"
}
JSON
```

Flat JSON fields:

- `content`: required comment text
- `type` or `comment_type`: comment classification, defaults to `none` (untyped, no `[TYPE]` tag)
- `file`: file path; omit for a review-level comment
- `line`: line number for a line comment
- `start_line` and `end_line`: range bounds
- `side`: `old` or `new`, defaults to `new`
- `username` or `author`: comment author; uses the same fallback as
  `--username`

Nested targets are also accepted:

```json
{
  "comment_type": "suggestion",
  "content": "This range can be simplified.",
  "target": {
    "type": "line_range",
    "file": "src/main.rs",
    "start_line": 10,
    "end_line": 14,
    "side": "old"
  }
}
```

Target types:

- `review`
- `file`
- `line`
- `line_range` or `range`

Inside `target`, `kind` is accepted as an alias for `type`, and `-` is read as `_`, so
`"kind": "line-range"` works. When `type` is omitted it is inferred from the
fields present: no target fields means `review`, `file` alone means `file`, a
`line` or `start_line` with `file` means `line`, and an added `end_line` means
`line_range`. Line fields without `file`, or `end_line` without a start line,
are rejected instead of being attached at a broader scope.

## Output

`list` returns a JSON array:

```json
[
  {
    "slug": "agavra/tuicr@main/worktree",
    "kind": "local",
    "path": "/Users/alice/Library/Application Support/tuicr/reviews/sessions/9f6c1b3e09a54e2a.json",
    "updated_at": "2026-05-22T17:20:00.123456+00:00",
    "comment_count": 1,
    "reviewed_count": 0,
    "file_count": 3,
    "anchor": "main",
    "active": true
  }
]
```

With `--all`, PR sessions appear alongside local ones with `"kind": "pr"` and a
PR slug:

```json
[
  {
    "slug": "gh:slatedb/slatedb/pr/1745",
    "kind": "pr",
    "path": "/Users/alice/Library/Application Support/tuicr/reviews/sessions/172e168db0d525e5.json",
    "updated_at": "2026-05-22T17:20:00.123456+00:00",
    "comment_count": 0,
    "reviewed_count": 0,
    "file_count": 12,
    "anchor": "pr/1745",
    "active": false
  }
]
```

`comments` returns a JSON array:

```json
[
  {
    "id": "79c9b3e1-0a7a-4efe-9d43-f7085d7c1a82",
    "location": "src/main.rs:42",
    "path": "src/main.rs",
    "start_line": 42,
    "end_line": 42,
    "side": "new",
    "comment_type": "issue",
    "author": "alice",
    "lifecycle_state": "local_draft",
    "created_at": "2026-05-22T17:20:00.123456+00:00",
    "content": "Handle the empty case here."
  }
]
```

`add` returns the new comment as a single object with the same fields as one
`comments` entry (not an array).

`delete` returns the id it removed:

```json
{
  "deleted": "79c9b3e1-0a7a-4efe-9d43-f7085d7c1a82"
}
```

`clearc` and `clear` return how many comments they removed and how many files
lost review marks (`unreviewed` is always `0` for `clearc`):

```json
{
  "cleared": 3,
  "unreviewed": 1
}
```

Timestamps are RFC 3339 in UTC with a `+00:00` offset and, when nonzero,
sub-second digits.

The `author` field is the username stored with the comment. It is present in
the JSON emitted by both `review add` and `review comments`.

If `rm` or `prune` fails after deleting some session files, the error on
stderr ends with `Already deleted before the failure:` and one session path per
line.

`rm` and `prune` return a JSON array containing each removed session. A prune
dry run returns the sessions that would be removed:

```json
[
  {
    "slug": "agavra/tuicr@main/worktree",
    "path": "/Users/alice/Library/Application Support/tuicr/reviews/sessions/9f6c1b3e09a54e2a.json",
    "updated_at": "2026-05-22T17:20:00Z",
    "active": false
  }
]
```
