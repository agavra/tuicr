# Keybindings

Full reference. Press `?` inside tuicr for an in-app version of this list.

`<leader>` defaults to `;`. Override it with `leader = ","` in `~/.config/tuicr/config.toml`.
Rebind any key under `[keys]` in the same file; see [Keys](CONFIG.md#keys).

## Navigation

| Key | Action |
|-----|--------|
| `j` / `↓` | Scroll down |
| `k` / `↑` | Scroll up |
| `h` / `←` | Scroll left |
| `l` / `→` | Scroll right |
| `Ctrl-e` / `Ctrl-y` | Scroll the view down / up one line; the cursor moves only to stay on screen |
| `Ctrl-d` / `Ctrl-u` | Half page down / up |
| `Ctrl-f` / `Ctrl-b` / `PageDown` / `PageUp` | Full page down / up |
| `g` / `G` | Go to first / last file |
| `{N}G` | Go to source line N in current file |
| `{N}{motion}` | Vim-style count prefix — repeats `j` / `k` / `h` / `l` / `{` / `}` / `[` / `]` `N` times |
| `{` / `}` | Jump to previous / next file |
| `<leader>p` | Open the file picker (see below) |
| `[` / `]` | Jump to previous / next hunk |
| `m` / `M` | Jump to next / previous comment |
| `/` | Search within diff (case-insensitive regex); matches on diff content are highlighted and the status bar shows the `[current/total]` position (headers, comments, and PR info are searchable but not highlighted) |
| `n` / `N` | Next / previous search match (wraps around) |
| `Esc` | Clear search-match highlighting; the pattern is kept so `n` / `N` still work |
| `Enter` | Expand or collapse hidden context between hunks |
| `Shift-Enter` | Expand the whole gap at the cursor at once (or collapse it) |
| `zt` | Scroll cursor to top of screen |
| `zz` | Center cursor on screen |
| `zb` | Scroll cursor to bottom of screen |
| `H` / `L` | Move cursor to top / bottom of the diff viewport without scrolling it |
| `Ctrl-l` | Clear and redraw the whole screen |

`H` and `L` move the cursor within the visible diff viewport. With
`scroll_offset`, the top and bottom jumps stay that many rows inside the
viewport edge, like other cursor motions. The matching middle jump is the
bindable `go-to-viewport-middle` action; it is unbound by default because `M`
is already previous comment. To use `M` for it in the diff, add
`"M" = "go-to-viewport-middle"` under `[keys.diff]` in `config.toml` (see
[Keys](CONFIG.md#keys)).

`Ctrl-l` works in every mode, including while typing a comment, a `:` command or
a search. Use it when the terminal leaves stale text on screen, for example after
a font size change in a window that wasn't visible. tuicr also redraws in full
whenever the terminal reports a resize.

`Ctrl-c` also works in every mode: the first press shows "Press Ctrl+C again to
exit" (and cancels a comment being typed), and a second press within 2 seconds
quits at once without saving, unlike `:q`.

## File picker

`<leader>p` opens a popup over the diff that lists the files in the review,
so you can jump to one without showing the file list. It lists only the
files on screen: the file tree's `i` / `e` filters and hidden reviewed
files (`:set reviewed!`) apply. The diff's current file starts selected.

| Key | Action |
|-----|--------|
| `j` / `↓` | Select next file |
| `k` / `↑` | Select previous file |
| `/` | Open a fuzzy filter: as you type, paths are scored with nucleo-matcher (case-insensitive unless you type uppercase) and ranked best-first; `↑` / `↓` move the selection, `Ctrl-w` deletes the previous word, `Enter` jumps to it and closes, `Esc` drops the filter and keeps the popup open |
| `Enter` | Jump to the selected file, the same as `Enter` in the file tree (single-file view switches to it) |
| `Esc` | Close without moving |

## Diff search

Diff `/` search uses the Rust `regex` syntax, case-insensitively by default,
like the file-tree include/exclude filters. For example, `foo|bar` matches either
word, `^fn\s+` finds function declarations, and `foo\.bar` matches a literal dot.
Plain-text searches keep their existing Unicode case folding. The same compiled
pattern drives navigation and highlighting in both diff layouts; side-by-side
columns are matched independently. Zero-width matches (such as `^`) are navigable
but have no characters to highlight. An invalid expression reports an error
without moving the cursor or replacing the previous valid search; `n` / `N` can
still repeat that search. File-tree and help `/` searches remain text searches.

## Help

Press `?` to open help.

| Key | Action |
|-----|--------|
| `/` | Search within help (case-insensitive) |
| `n` / `N` | Next / previous help search match |
| `j` / `k` | Scroll down / up |
| `h` / `l` | Pan left / right |
| `Ctrl-d` / `Ctrl-u` | Half page down / up |
| `Ctrl-f` / `Ctrl-b` / `PageDown` / `PageUp` | Full page down / up |
| `g` / `G` | Go to top / bottom |
| `q` / `?` / `Esc` | Close help |

## File tree

| Key | Action |
|-----|--------|
| `Space` | Toggle expand directory |
| `Enter` | Expand directory / jump to file in diff |
| `o` | Expand all directories |
| `O` | Collapse all directories |
| `i` | Filter to files matching a regex (include) |
| `e` | Filter out files matching a regex (exclude) |
| `I` | Clear the include filter |
| `E` | Clear the exclude filter |
| `/` | Search file paths (substring) |
| `n` / `N` | Next / previous file-path match |

These keys are only active while the file tree is focused — in the diff, `i` still
edits the comment at the cursor and `/` still searches the diff.

### Filtering

`i` and `e` take case-insensitive regexes matched against each file's **full
relative path** (`^src/`, `\.rs$`, `test|spec`). Both can be active at once:
include runs first, then exclude removes from what's left.

A filter is not just a tree view — hidden files also disappear from the diff
pane, from `{`/`}` file navigation, `[`/`]` hunk navigation, and from the file
and `+/-` counts in the header. The tree title reports how much is hidden
(`Files · 2/12 · 12 of 58`), and the active patterns show in its bottom border.

Enter applies, `Esc` cancels, `Ctrl-u` clears the line. Reopening a prompt
pre-fills the pattern already applied, so submitting an emptied buffer is the
same as `I` / `E`. An invalid regex reports the error and leaves the prompt open
so it can be fixed. Comments on hidden files are not deleted and still export —
filters are a view, not an edit.

Filters are session-local: they are not written to the review session and reset
when tuicr restarts, but they survive a `:e` reload.

### Hiding reviewed files

`:set noreviewed` / `:set reviewed` / `:set reviewed!` (or the bare `:reviewed`)
hide or show files already marked reviewed with `r`. There is deliberately no
single-key binding: `H` is a vim motion, and this is a command-only feature. Like
`i` / `e`, hidden files leave the tree, the diff pane, `{`/`}` and `[`/`]`
navigation, `/` search, and the `+/-` counts in the header — so the header reports
the diff still left to review.

Two things stay deliberately unaffected. The tree title keeps counting reviewed
files in its `reviewed/total` fraction, since scoping it to the visible rows would
collapse it to `0/n` exactly when progress matters most; the bottom border carries
a `reviewed hidden` cue instead. And a file whose hunks are individually marked
with `R` is not hidden — only the file-level `r` flag counts (unless
`complete_file_on_hunks = true`, in which case the last `R` adds a file-level
mark so the filter hides the file).

While hiding, `r` becomes a burn-down loop: marking the file you are reading moves
you to the next unreviewed file, wrapping at the end. A hidden file cannot be
un-reviewed, because `r` can no longer reach it — `:set reviewed` brings it back.
Start a session with them hidden via `show_reviewed = false` in `config.toml`.
To get the same move-on while reviewed files stay visible, set
`advance_on_reviewed = true`: `r` then lands on the next unreviewed file and `R`
on the next unreviewed hunk.

### Search

`/` moves only the tree selection to the next matching path, expanding collapsed
parents as needed, and leaves the diff viewport where it was — press `Enter` to
jump the diff there. `n` / `N` step matches and wrap around. Search only ever
considers files that pass the active filters.

## Panel focus

| Key | Action |
|-----|--------|
| `Tab` / `Shift-Tab` | Cycle focus forward / backward between file list, comment navigator, diff, and commit selector |
| `<leader>h` | Move focus one panel left (side-by-side: new side → old side → file list; mirrored when `file_list_position = "right"`; with `"top"`, switches diff sides or moves from comments to file list) |
| `<leader>l` | Move focus one panel right (side-by-side: file list → diff → old side → new side; mirrored when `file_list_position = "right"`; with `"top"`, switches diff sides or moves from file list to comments) |
| `<leader>k` | Move focus up (comments to files, or diff/files to commit selector when visible; with `file_list_position = "top"`, diff to files to commit selector) |
| `<leader>j` | Move focus down (files to comments when visible, otherwise diff; with `file_list_position = "top"`, commit selector to files to diff) |
| `<leader>e` | Toggle file list visibility |
| `<leader>f` | Toggle single-file view (also `:focus` / `:f`) |
| `<leader>s` | Toggle commit selector visibility (also `:set commits!`) |
| `<leader>n` | Toggle relative line numbers (also `:set relativenumber!`) |
| `Enter` | Select file (when file list is focused) |

## Comment navigator

Shown below the file tree when local comments or visible remote PR threads exist.
The title shows the selected comment's position and the total (`Comments · 17/38`).

| Key | Action |
|-----|--------|
| `j` / `k` | Move selection |
| `h` / `l` | Scroll rows left / right |
| `Enter` | Jump to selected comment |

## Review actions

| Key | Action |
|-----|--------|
| `r` | Toggle file reviewed, saved at once (on the PR description: mark it reviewed and collapse it to one row) |
| `R` | Toggle hunk reviewed, saved at once |
| `Space` | Expand / collapse the file under the cursor, independent of reviewed/generated status (diff panel; no effect in single-file view) |
| `c` | Add line comment (on a file or hunk header it asks you to move to a diff line; use `C` for a file comment) |
| `C` | Add file comment |
| `<leader>c` | Add review comment |
| `v` / `V` | Enter visual mode for range comments |
| Paste | Start a line comment on the cursor line holding the pasted text (diff focused) |
| `dd` | Delete comment at cursor; on your own Gerrit draft, asks to confirm and deletes it from Gerrit |
| `i` | Edit comment at cursor (vim: text cursor at start) |
| `A` | Edit comment at cursor with text cursor at end (vim mode only) |
| `e` | Open focused file in `$EDITOR` |
| `y` | Copy review to clipboard |
| `Y` | Copy the comment at cursor to clipboard |
| `<leader>y` | Copy the open PR URL to clipboard (PR mode, also `:copy-url`) |
| `<leader>o` | Open the open PR in the default browser (PR mode, also `:open-url`) |

Pasting text (bracketed paste) outside a text input opens a comment the way
`c` does and fills it with the pasted text, so voice-to-text tools that paste
their transcript don't need `c` first. On a mouse or visual selection it opens a
range comment instead. Newlines are kept, and the comment stays open to finish
or save; with `comment_vim` it opens in Insert mode. With no diff line under the
cursor (a file or hunk header) the paste is dropped, like `c`. While a comment
or a prompt (`:`, `/`, the file-tree, theme-picker and file-picker filters) is
open, the text goes there.
A paste also cancels a half-typed key sequence (`z`, `Z`, `d`, the leader, a
count, or a first `Ctrl+C`), so the key after it can't finish one.

In PR review, `r` with the cursor anywhere on the PR description marks the
description reviewed and collapses it to its `═══ ✓ PR #N title` row; `r` on that
row expands it again. The mark is saved at once like a file's reviewed mark,
carries over when the PR gets new commits, and `:clear` resets it.

Files marked `linguist-generated` or `gitlab-generated` in `.gitattributes` start
collapsed to their header, labelled `[generated]`. `Space` in the diff expands or
collapses the file under the cursor, whether it is generated, reviewed, or neither,
without changing its reviewed mark. Pressing `r` on the file, `:clear`, or a change to
the file's diff drops that override, so new or freshly reviewed changes fall back to
the default. A collapsed header shows how many comments its hidden body holds
(`· 2 comments`); `c`/`C` on the header, a summary jump, or `--line` opens the file.
`:set nogenerated` shows every generated file; see
[Generated files](CONFIG.md#generated-files) for the config.

`e` opens the file at the cursor's line. Terminal editors (`vim`, `nvim`, `nano`, …)
take over the screen and tuicr reloads the diff once they exit. Windowed editors
(`code`, `cursor`, `zed`, `subl`, …) open in their own window while tuicr stays on
screen; reload with `:e` after editing. Adding `--wait` to the editor command opts a
windowed editor back into the blocking behaviour. Set the `editor` config key to
override `$EDITOR`; a leading `~/` in the executable path expands against the home
directory, and `{file}` / `{line}` placeholders let any editor or wrapper receive
the file path and line number (`{line}` defaults to `1` when no line is focused).
Never put `{file}` inside an argument parsed as a command or script (`sh -c`,
vim `+cmd`/`-c`, `emacs --eval`); pass it as its own argument (for example
`sh -c '… "$1"' _ {file}`) so untrusted PR file names are never executed.

In PR review `e` opens the revision under review, not whatever the checkout
happens to hold. When the local file *is* that revision you get the real file and
your edits land in it; otherwise — wrong branch checked out, file added or deleted
by the PR, no checkout at all — tuicr writes a read-only copy of the PR's content
to a private per-user cache directory and opens that, so the text and the line the cursor sits on
match the diff. The status bar names which one you got, e.g.
`Opened src/main.rs @ 1a2b3c4 (read-only PR copy)`. Binary files are only opened
from the checkout, never copied.

## Visual mode

| Key | Action |
|-----|--------|
| `j` / `k` | Extend selection down / up |
| `Ctrl-d` / `Ctrl-u` | Extend selection by half a page down / up |
| `Ctrl-f` / `Ctrl-b`, `PageDown` / `PageUp` | Extend selection by a full page down / up |
| `c` / `Enter` | Create comment for selected range |
| `s` | Start an editable suggestion prefilled with the selected code lines |
| Paste | Create comment for selected range holding the pasted text |
| `y` | Copy the selected source lines to the clipboard and leave visual mode |
| `Esc` / `v` / `V` | Cancel selection |

Range comments must stay within one file: if the selection spans files, `c` / `Enter` warns "Invalid selection" and cancels visual mode without creating a comment.

In side-by-side view the selection stays in the pane it started in: the motions above skip rows that have no line on that side, and `y` copies only that pane's text.

Suggestions replace whole lines on the new side of a single diff hunk. Selections
across gaps (including deleted-only rows) or expanded context are rejected.
Unchanged context between added code blocks is included in the suggestion.
GitLab suggestions can include at most 100 lines above the final selected line.

## Comment mode

| Key | Action |
|-----|--------|
| `Tab` / `Shift-Tab` | Cycle comment type forward / backward (per `comment_types` order) |
| `Enter` / `Ctrl-Enter` / `Ctrl-s` | Save comment |
| `Shift-Enter` / `Alt-Enter` / `Ctrl-j` | Insert newline (with `comment_vim = true`, `Alt-Enter` saves instead) |
| `←` / `→` / `Ctrl-b` / `Ctrl-f` | Move cursor left / right |
| `↑` / `↓` / `Ctrl-p` / `Ctrl-n` | Move cursor up / down one displayed row (default editor) |
| `Ctrl-a` / `Home` / `Cmd-←` | Move cursor to line start |
| `Ctrl-e` / `End` / `Cmd-→` | Move cursor to line end |
| `Ctrl-←` / `Alt-←` / `Alt-b` | Move cursor one word left |
| `Ctrl-→` / `Alt-→` / `Alt-f` | Move cursor one word right |
| `Backspace` / `Ctrl-h` | Delete the character before the cursor |
| `Delete` / `Ctrl-d` | Delete the character under the cursor |
| `Ctrl-w` / `Alt-Backspace` / `Cmd-Backspace` | Delete word |
| `Alt-d` | Delete the word after the cursor |
| `Ctrl-k` | Delete to the end of the line; at the end of a line, join the next line |
| `Ctrl-u` | Delete to the start of the line; at the start of a line, join the previous line |
| `Esc` / `Ctrl-c` | Cancel |

In the default editor, Up/Down move through wrapped rows and explicit newlines.
The cursor keeps its column where possible and restores it after crossing a
shorter row. Horizontal movement or editing sets the column for subsequent
vertical movement. Up/Down stop at the first or last row.

With `comment_vim = true` the box uses [`edtui`](https://github.com/preiter93/edtui)
modal editing (Normal/Insert/Visual: `hjkl`, `w`/`b`/`e`, `dd`/`D`/`ciw`/`x`,
`u`/`Ctrl-r`, visual `v`+`y`/`d`/`p`). From Normal mode `:w` (or `Enter` twice)
saves and `:q` (or `Esc`/`q` twice) cancels — the first press arms the action
and the header shows a confirm hint. `Alt-Enter` (Option+Enter) accepts and
`Alt-Esc` discards directly (no double-press) — Alt is the one modified
`Enter`/`Esc` that reaches the app across terminals, including browser/web
terminals like zellij web. `Tab` cycles the comment type in Normal
mode and inserts `comment_tab_width` spaces (default 4) in Insert mode; `Ctrl-s`
also saves.

## Apply reviewed state

Open the new local commit range, then run `:apply-review` and choose a saved local
diff review from the same checkout. This imports only reviewed marks, merging with
your current progress and saving immediately. Your selected range, comments,
notes, and the source review are unchanged.
There is no default single-stroke binding; the action name is `apply-review`.

| Key | Action |
|-----|--------|
| `j` / `↓` | Select next source review |
| `k` / `↑` | Select previous source review |
| `/` | Filter review slugs (case-insensitive substring); type to narrow, `↑` / `↓` select, `Ctrl-w` deletes a word |
| `Enter` | Apply the selected source's marks, including while filtering |
| `Esc` | Discard an open filter first; otherwise cancel without applying |

Matches require exact relative file paths and reuse tuicr's hunk fingerprints
(the same keys used by `R`). Fingerprints include line kinds, contents, and
context; unique hunks ignore header line numbers, so an unchanged hunk can move.
Duplicate hunks use line-aware fingerprints instead. Changed context,
split/merged hunks, ambiguous duplicates, and renamed paths are not matched
fuzzily. Whole-file marks also cover their original hunks, so adding a new hunk
does not reopen unrelated reviewed hunks. Binary and metadata-only changes need
an exact whole-diff identity match. `complete_file_on_hunks` still controls
whether all marked hunks complete a file.

The operation covers the current commit selection, including files hidden by
temporary tree/reviewed filters, without clearing marks elsewhere in the session.
Save or reload a pending `:clear`/`:clearc` before applying.

Older reviews did not save the hunk coverage of whole-file marks. tuicr can recover
it from available saved commits only when the reconstructed diff hash matches
the reviewed hash; it never re-resolves an old symbolic range against today's
branches. Unverifiable coverage is skipped with a warning. Explicit hunk marks
and exact whole-file matches can still be used.

## Commands

In command mode,
`Tab` and `Shift-Tab` complete or cycle command names.

| Command | Action |
|---------|--------|
| `:{N}` | Jump to new-side line N in current file |
| `:o{N}` | Jump to old-side line N in current file (matches deletions) |
| `:w` (`:write`) | Save session |
| `:e` (`:reload`) | Reload diff files |
| `:edit` | Open focused file in `$EDITOR` |
| `:clip` (`:export`) | Copy review to clipboard |
| `:clipq` | Copy review to clipboard and quit without saving, like `:q!` (stays open when nothing was copied) |
| `:file <path>` | Write the same review to `<path>`, replacing any file there (`~/` means home) |
| `:copy-url` | Copy the open PR URL to clipboard (PR mode) |
| `:open-url` | Open the open PR in the default browser (PR mode) |
| `:summary` | Show all pending local-draft comments; `j`/`k` select, `dd` deletes, and `Enter` jumps |
| `:diff` | Toggle diff view (unified / side-by-side) |
| `:theme` | Open the runtime theme picker (live preview; `/` filters, `Enter` keeps it for the session, `Esc` reverts) |
| `:theme <name>` | Apply `<name>` for this session directly, without opening the picker |
| `:focus` (`:f`) | Toggle single-file view |
| `:stage` | Stage reviewed files (unstaged diffs only) |
| `:vim` (`:set vim!`) / `:novim` (`:set novim`) / `:set vim` | Toggle / disable / enable vim modal editing in the comment box (overrides `comment_vim`) |
| `:commits` (`:targets`) | Select commits to review |
| `:prs` | Open the review target selector on Pull Requests |
| `:sessions` (`:reviews`) | Resume a saved review for this checkout |
| `:apply-review` | Apply matching reviewed marks from another saved review in this checkout |
| `:submit` | Open submit picker (Comment / Approve / Request changes / Draft) |
| `:submit comment` | Submit a Comment review |
| `:submit approve` | Submit an Approve review |
| `:submit request-changes` | Submit a Request-changes review |
| `:submit draft` | Submit a Draft (pending) review |
| `:ready` | Mark the open draft PR ready for review, after a confirmation (Gerrit: clear work in progress) |
| `:draft` | Convert the open PR back to a draft, after a confirmation (Gerrit: mark work in progress) |
| `:comments unresolved` | Show unresolved remote comments (PR mode, default) |
| `:comments all` | Show all remote comments including resolved and outdated |
| `:comments hide` | Hide remote comments in PR mode |
| `:set wrap` | Enable line wrap in diff view |
| `:set wrap!` (`:wrap`) | Toggle line wrap in diff view |
| `:set relativenumber` / `:set norelativenumber` | Enable / disable relative rendered-row numbers |
| `:set relativenumber!` | Toggle relative rendered-row numbers |
| `:set worddiff` / `:set noworddiff` | Enable / disable word-level emphasis of changed words |
| `:set worddiff!` | Toggle word-level emphasis of changed words |
| `:set commits` | Show inline commit selector |
| `:set nocommits` | Hide inline commit selector |
| `:set commits!` | Toggle inline commit selector |
| `:set reviewed` | Show files already marked reviewed |
| `:set noreviewed` | Hide files already marked reviewed |
| `:set reviewed!` / `:reviewed` | Toggle files already marked reviewed |
| `:set generated` | Collapse files marked generated in `.gitattributes` |
| `:set nogenerated` | Show generated files |
| `:set generated!`, `:generated` | Toggle generated file collapse |
| `:set minimal` / `:set nominimal` | Enable / disable minimal UI (no header, idle footer, or diff frame) |
| `:set minimal!` | Toggle minimal UI |
| `:clear` | Clear all comments and reviewed marks (not saved until `:w` or the next comment change) |
| `:clearc` | Clear comments without clearing reviewed marks (saved like `:clear`) |
| `:help` (`:h`) | Open the help screen |
| `:messages` | Open full details for the current error |
| `:version` | Show tuicr version |
| `:update` | Check for updates |
| `:q` (`:quit`) | Save unsaved changes and quit (stays open and reports the error if the save fails; refuses while a `:clear` or `:clearc` that removes saved comments is unsaved) |
| `:q!` (`:quit!`) | Quit without saving |
| `:x` / `:wq` | Save and quit (prompts to copy if comments exist; see `copy_on_quit`) |
| `ZZ` | Save and quit; when comments exist, copies the review to the clipboard without the prompt `:wq` shows (see `copy_on_quit`; stays open and reports the error if the save fails) |
| `ZQ` | Quit without saving |
| `?` | Toggle help |

Pressing bare `q` no longer quits by default; it prints a reminder to use `:q` instead. Set
`q_quits = true` to restore `q` as a quit key in review modes.

On a review opened from a symbolic revision expression (`tuicr -r main..HEAD`), `:e` resolves the
expression again before reloading. Commits made since the review opened join the same session:
reviewed marks on unchanged files stay, changed files reset, and comments remain. A range pinned
to explicit commit SHAs keeps its original commits. A combined review (`-r … -w`) keeps its
original range: `:e` refreshes only its staged/unstaged rows.

`:wq`, `:x`, and `ZZ` copy the review to the clipboard when comments exist. By default `:wq`/`:x`
ask first and `ZZ` copies without asking. Set `copy_on_quit = "always"` to never be asked, or
`copy_on_quit = "never"` to quit without copying, for example when an agent reads the comments
through `tuicr review`. `--stdout` always exports to stdout regardless of this setting.

The summary replaces the diff while leaving the file sidebar visible when it is open. The first
pending comment is selected when the summary opens. Use `j`/`k` to select the next
or previous comment and `g`/`G` to select the first or last; the view scrolls automatically to
keep the selection visible. `Ctrl-d`/`Ctrl-u` and `Ctrl-f`/`Ctrl-b` (or `PageDown`/`PageUp`)
scroll by half or full pages. `Enter` returns to the continuous diff and jumps to the selected
comment, leaving single-file view if necessary, while `Esc` or `q` returns without jumping. Reviewed files and hunks are revealed for the jump without
losing their reviewed state.
Press `dd` to delete the selected local draft, including comments whose original file or line
is absent from the current diff. Other comments are kept. Return with `Esc` and use `:w` to
save the deletion, following the existing diff-view deletion workflow.

The theme picker lists every bundled theme plus the local `*.toml` themes in the theme directory that
load. `:theme <name>` reports why a missing one does not.
`j`/`k` move the selection and immediately repaint the UI with that theme (live preview) without
saving anything. `/` opens a filter prompt — type to narrow the list by substring, `Enter` applies
the filter and returns to navigation, `Esc` discards the filter edit without changing the list.
`Enter` on the picker itself keeps the currently previewed theme for the rest of the session. Like
other `:` toggles, the choice is not written to `config.toml`; set `theme = "<name>"` there to keep
it. `Esc` on the picker reverts the preview to whatever theme was active before it opened.

Not every forge supports every event:

| Event | GitHub | GitLab | Gitea/Forgejo | Bitbucket | Azure DevOps | Gerrit |
|---|---|---|---|---|---|---|
| `comment` | yes | yes | yes | yes | yes | yes |
| `approve` | yes | yes | yes | yes | yes (vote +10) | yes (vote +2) |
| `request-changes` | yes | yes | yes | yes | yes (vote -10) | yes (vote -1) |
| `draft` | yes | yes | yes | yes | yes (plain comment) | yes |

Bitbucket `draft` posts pending comments that the author publishes from Bitbucket's own UI.
Azure DevOps has no pending-review primitive, so `draft` posts as a plain comment with no vote.
Gitea/Forgejo requires a review summary for `request-changes` and `draft`, and for `comment` when there
are no inline comments; inline comments alone do not satisfy it. GitLab `draft` creates draft
notes that the author publishes from GitLab's own "Submit review" UI. Gerrit `draft` stores draft
comments that the author publishes from Gerrit's Reply UI.

GitLab, Bitbucket and Azure DevOps post a submit as several requests. If one fails midway, the
comments that already posted are locked and not posted again; the rest stay local drafts. Retry
with the same command. `:submit request-changes` may run with nothing left but the vote (a bare
retry); GitHub rejects an empty request-changes review, so it needs a comment there.

## Commit selection / review target selector

| Key | Action |
|-----|--------|
| `Tab` / `Shift-Tab` | Switch between Local, Pull Requests, and Sessions tabs |
| `j` / `k` | Move selection |
| `Space` | Toggle local commit selection |
| `Enter` | Confirm local commit range, open PR, load more PRs, or resume a saved review |
| `/` | Filter currently loaded PR rows locally |
| `r` | In Pull Requests tab, cycle all open PRs / PRs requesting your review (the `pr_search` query on GitHub when set) / (GitHub) PRs requesting you by name |
| `a` | In Sessions tab, show or hide saved reviews holding no progress |
| `dd` | In Sessions tab, delete the saved review under the cursor (asks to confirm) |
| `Y` / `O` | In Pull Requests tab, copy / open the highlighted PR's URL (`:copy-url` / `:open-url` there do the same) |
| `Esc` | Return to the diff |
| `:q` | Quit |

In a Git repo the Local tab always starts with "Unstaged changes" and "Staged changes" rows,
even when a side is empty. An empty row is dimmed and marked "(no changes)", here and in the
inline commit selector. Picking one opens an empty review that says "No staged changes" or
"No unstaged changes" in the diff pane for as long as it stays empty, and so does `:e` once a
side has emptied. The cursor starts on the first row with something to review, so `Enter` on a clean
tree still opens the newest commit. Jujutsu and Mercurial list a row only while its side has
changes.

In the Pull Requests tab, `r` steps through the list scopes the forge supports and
refetches the first page: all open PRs, then PRs requesting your review, then back. On
GitHub a third scope, `requested (me)`, sits between "requested" and "all": it lists only
PRs that request your review by name, leaving out requests made to a team you belong to.

The Sessions tab lists saved reviews for the current checkout, so you can pick one
instead of retyping the commit range it was opened with. Rows show the review target,
comment count, reviewed files, and age. Reviews with no comments and no reviewed files
are omitted; press `a` to show them. Selecting a saved PR review re-fetches it from the
forge, the same as opening it from the Pull Requests tab.

Opening a different local target (a commit selection on the Local tab, or a saved review
on the Sessions tab) first saves the review on screen, so its unsaved marks and comments
are kept. If that save fails, the switch is aborted and the current review stays open
with its unsaved changes. The commit pane of the replaced review is closed, and focus
returns to the diff if it was in that pane.

Press `dd` to delete the saved review under the cursor. tuicr asks to confirm first. The
review this tuicr has open can be deleted too: its comments and reviewed marks are dropped
with the file, and a later save starts a fresh review. A review open in *another* tuicr is
refused, since that process would write it straight back. Combine `a` with `dd` to clear
out empty sessions left behind by a crash, or by `tuicr review delete`/`clear` emptying a
review another tuicr had open.

## Inline commit selector

Shown at the top of the diff when reviewing multiple commits. Focus it with `<leader>k` or `Tab`.
When opening a GitHub PR or GitLab MR you have reviewed before, tuicr may preselect only commits
newer than your latest submitted review; commits already covered by that review are marked with
`✓`. Use `Space` to expand or adjust the range, or `Enter` to jump to a single commit. Bitbucket does not record which
commit an approval covered, so no commits are preselected there.

When exactly one commit is selected, its message is shown above its diff as a
`Commit Message (<sha>)` entry, in local and pull request reviews alike. A review of a single
commit, including a single-commit pull request, shows the message without the selector. Comments
on a commit message in a pull request are submitted in the review summary rather than inline.
When a pull request opens with a narrowed range, the message appears once the selected range has
loaded. When the PR's diff base or its known commit list changes, a reload resets the selection to
all commits.

A reviewed mark belongs to the diff it was made on: pressing `r` on a file while narrowed to one
commit marks that commit's change to the file only. Another selection showing a different diff of
the file shows it unreviewed, and the mark comes back when a selection shows the same diff again.
Only a mark made on the whole review's diff counts toward `tuicr review list`'s `reviewed_count`.

| Key | Action |
|-----|--------|
| `j` / `k` | Navigate commits |
| `Space` | Toggle commit selection (updates diff) |
| `Enter` | Select only the commit under the cursor, unselecting the others (updates diff) |
| `(` / `)` | Cycle through individual commits |
| `Esc` | Return focus to diff |

## Confirm dialogs

| Key | Action |
|-----|--------|
| `y` / `Enter` | Yes |
| `n` / `Esc` | No |

## Submit

Bare `:submit` opens the action picker:

| Key | Action |
|-----|--------|
| `j` / `k` | Move between Comment / Approve / Request changes / Draft |
| `Enter` | Submit the selected event |
| `Esc` | Cancel |

A merged or closed PR takes only Comment. The other events show a warning and post nothing.

When some local comments cannot be posted inline (their lines are not in the
forge's diff), a resolver lists them first:

| Key | Action |
|-----|--------|
| `j` / `k` | Move between comments |
| `Enter` / `Space` | Toggle the comment between "Move to summary" and "Omit" |
| `s` | Continue to the submit |
| `Esc` | Cancel the submit |

The final confirmation (`:submit <event>`) takes:

| Key | Action |
|-----|--------|
| `y` / `Enter` | Submit |
| `n` / `Esc` | Cancel |
| `r` | Reload the PR, when the modal warns that its head moved since the review opened |

## Mouse

Mouse support is on by default. Disable with `mouse = false` in config.

| Action | Effect |
|--------|--------|
| Wheel up / down | Scroll the panel under the cursor (file list, comment navigator, diff, commit list, or help popup) without moving the cursor line |
| Click on a file | Jump to that file (lazygit-style) |
| Click on a directory | Expand or collapse it |
| Click on a diff line | Position the cursor on that line |
| Click on a commit | Toggle selection (or expand the row to load more) |
| Drag in diff | Highlight a range; press `y` to copy the selected source lines, or paste to comment on them |

For full native terminal selection across the UI, hold your terminal's bypass modifier while dragging (usually **Shift** or **Option/Alt**, depending on the terminal).
