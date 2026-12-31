# Configuration

tuicr reads a TOML config file at startup.

| Platform      | Path                                                                          |
| ------------- | ----------------------------------------------------------------------------- |
| Linux / macOS | `$XDG_CONFIG_HOME/tuicr/config.toml` (default: `~/.config/tuicr/config.toml`) |
| Windows       | `%APPDATA%\tuicr\config.toml`                                                 |

Local themes live in the sibling `themes/` directory:

| Platform      | Theme directory                                                       |
| ------------- | --------------------------------------------------------------------- |
| Linux / macOS | `$XDG_CONFIG_HOME/tuicr/themes/` (default: `~/.config/tuicr/themes/`) |
| Windows       | `%APPDATA%\tuicr\themes\`                                             |

Unknown keys are ignored with a startup warning.

## Full example

```toml
theme = "catppuccin-mocha"
appearance = "system"
theme_dark = "gruvbox-dark"
theme_light = "gruvbox-light"

diff_view = "side-by-side"
ignore_whitespace = "auto" # or true / false; omitted defaults to false
commit_order = "descending"
initial_commit_selection = "all"
include_untracked = true
staged_markers = false
show_file_list = true
minimal_ui = false
file_list_position = "left"
compact_folders = false
show_pr_checks = false
show_pr_comments = true
pr_comments_visibility = "unresolved"
show_commits = true
show_reviewed = true
mouse = true
mouse_scroll_lines = 3
leader = ","
shortcut_map = ["олсйб", "jkcq,"]
editor = "nvim"
comment_vim = false
q_quits = false
advance_on_reviewed = false
complete_file_on_hunks = false
copy_on_quit = "ask"
comment_tab_width = 4
wrap = false
wrap_style = "flow"
export_legend = true # superseded by [export].legend
relative_line_numbers = false
word_diff = true
cursor_line = true
search_highlight = true
transparent_background = true
scroll_offset = 5
hunk_jump_align = "visible"
no_update_check = false
review_watch_interval_ms = 1000
single_file_view = false
username = "user"
remote = "origin"
diff_watch_interval_ms = 0

backend = "libgit2"

# Clipboard mechanism override. Omit for automatic per-environment detection
# (the default). When set, it is an ordered list tried in turn.
# clipboard = ["arboard", "osc52"]

# Command that receives copied text on stdin, tried first. It gets 5 seconds;
# on failure tuicr warns and falls back to the normal order.
# clipboard_command = "tmux load-buffer -"

comment_types = [
  { id = "note", label = "question", definition = "ask for clarification", color = "yellow" },
  { id = "suggestion", definition = "possible improvements" },
  { id = "issue", definition = "problems to fix" },
  { id = "praise", definition = "positive feedback" },
  { id = "nit", label = "nitpick", definition = "small optional tweaks", color = "#d19a66" },
]

[ignore_whitespace_overrides] # only used with ignore_whitespace = "auto"
rs = false                    # keep Rust whitespace changes
custom = true                 # ignore whitespace in *.custom files

[forge]
comment_type_prefix = true
comment_type_format = "[{LABEL}] "
pr_search = "review-requested:@me draft:false"
gitlab_diff_page_size = 100

[export]
intro = "I reviewed your code and have the following comments. Please address them."
scope_line = true
pr_metadata = true
comments_header = "## Local tuicr Comments"
# Omit to name the pull request's forge ("## Existing GitLab Comments", ...).
# remote_comments_header = "## Existing GitHub Comments"
legend = true
session_header = true
code_context = false
exclude_types = []

[generated]
collapse = true
count = true

[keys.normal]
"<C-s>" = "submit"
"Y" = "none"
```

## Options

| Key                        | Default      | Description                                                                                                                                                |
| -------------------------- | ------------ | ---------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `theme`                    | (none)       | Explicit theme name. See [Themes](#themes) for bundled names and local theme lookup.                                                                       |
| `appearance`               | `system`     | `dark`, `light`, or `system`. Used when no explicit theme is set.                                                                                          |
| `theme_dark`               | (none)       | Theme name for dark appearance (paired with `theme_light`).                                                                                                |
| `theme_light`              | (none)       | Theme name for light appearance (paired with `theme_dark`).                                                                                                |
| `diff_view`                | `unified`    | `unified` or `side-by-side`. Toggle in-app with `:diff`.                                                                                                   |
| `commit_order`             | `descending` | Inline commit selector order: `descending` (newest on top, the default) or `ascending` (oldest on top).                                                    |
| `initial_commit_selection` | `all`        | Which commits are selected when a multi-commit review first opens: `all`, or `oldest` to start on just the oldest commit and walk forward with `(` / `)`.  |
| `ignore_whitespace`        | `false`      | Whitespace comparison for local Git, jj, and hg diffs: `false` compares normally, `true` ignores all whitespace, and `"auto"` chooses by file extension. PR diffs are unchanged. See [Whitespace comparison](#whitespace-comparison). |
| `ignore_whitespace_overrides` | (none)    | Table of extension-to-boolean overrides, used only with `ignore_whitespace = "auto"`. `true` ignores whitespace; `false` compares normally. |
| `include_untracked`        | `true`       | Include untracked files in local Git working-tree and unstaged reviews, including `-r ... -w` and selector status checks. Set `false` to skip the untracked-file scan; tracked and staged changes remain visible. |
| `staged_markers`           | `false`      | Set `true` to mark staged (`●`) and unstaged (`○`) lines in both diff layouts of a combined staged and unstaged Git review (`tuicr -w`). Each combined diff load then reads the staged and unstaged diffs, including during diff watching. |
| `show_file_list`           | `true`       | Whether the file list panel is visible on startup. Toggle with `<leader>e`.                                                                                |
| `minimal_ui`               | `false`      | Diff-focused presentation: hides the brand header, the diff panel frame, and the status footer's contents while idle (the row stays reserved for commands and messages), and opens on the first file instead of the overview. Toggle with `:set minimal!`. |
| `file_list_position`       | `left`       | `left`, `right`, or `top`: where the file list and comment navigator sit relative to the diff. `<leader>h` / `<leader>l` and `<leader>k` / `<leader>j` move focus following the layout. |
| `compact_folders` | `false` | Join single-child directory chains into one file-tree row. Restart tuicr after changing this setting. |
| `show_pr_checks`           | `false`      | Whether PR CI checks are fetched and shown. Set to `true` to include GitHub check rollups.                                                           |
| `show_pr_comments`         | `true`       | Whether PR conversation comments are fetched and shown. Set to `false` to skip PR comments.                                                         |
| `pr_comments_visibility`   | `unresolved` | Default visibility for PR review comment threads: `unresolved` (default), `all` (resolved/outdated threads shown muted), or `hide`. Seeds each review that starts at the default; `:comments` still switches mid-session and a restored session keeps its saved visibility. |
| `show_commits`             | `true`       | Whether the inline commit selector pane is shown when a multi-commit review opens, including reviews opened later from the selector or a PR. Toggle it for the current review with `<leader>s` or `:set commits!`. |
| `show_reviewed`            | `true`       | Whether files already marked reviewed appear in the file tree and the diff. Set `false` to start a session showing only what is left. Toggle with `:set reviewed!`. |
| `mouse`                    | `true`       | Wheel scrolling, clicks, and drag-to-select.                                                                                                               |
| `mouse_scroll_lines`       | `3`          | Lines scrolled per mouse wheel tick in the diff, file list, comment list, help, and summary views; the commit list moves its cursor this many rows. Must be between 1 and 100; other values are ignored with a startup warning. |
| `leader`                   | `;`          | Single-character prefix for panel focus, sidebar toggles, and review-comment shortcuts, written `<leader>` in [`[keys]`](#keys). Invalid multi-character values are ignored with a startup warning. |
| `shortcut_map`             | (none)       | Translate shortcut characters from another [keyboard layout](#keyboard-layouts) while keeping typed text literal. |
| `editor`                   | `$EDITOR`    | Editor command for the `e` / `:edit` handoff, split with shell-like quoting rules (e.g. `"code -w"`). A leading `~/` in the executable path expands against the home directory. Include `{file}` and/or `{line}` placeholders to control argument placement for any editor or wrapper (e.g. `"tuicr-editor --line {line} {file}"` or `"zed {file}:{line}"`); `{line}` defaults to `1` when no line is focused, and the file path is appended when `{file}` is omitted. Never put `{file}` inside an argument parsed as a command or script (`sh -c`, vim `+cmd`/`-c`, `emacs --eval`); pass it as its own argument (e.g. `sh -c '… "$1"' _ {file}`) so untrusted PR file names are never executed. Falls back to `$EDITOR`, then `vi`. |
| `comment_vim`              | `false`      | Vim modal editing in the comment box; toggle at runtime with `:vim`. When off, default emacs/readline bindings.                                            |
| `q_quits`                  | `false`      | Restore bare `q` as a quit key in review modes. `:q`, `ZZ`, and `ZQ` work regardless of this setting. Binds `q` to `quit` in review panes, visual selection, the target selector, and the submit picker. A [`[keys]`](#keys) binding for `q` wins in its context. |
| `advance_on_reviewed`      | `false`      | After `r` marks a file reviewed, move to the next unreviewed file (wrapping at the end); after `R` marks a hunk reviewed, move to the next unreviewed hunk. Unmarking leaves the cursor where it is. |
| `complete_file_on_hunks`   | `false`      | Automatically mark a file reviewed once all of its hunks are marked reviewed with `R`. |
| `copy_on_quit`             | `"ask"`      | Whether `:wq`, `:x`, and `ZZ` copy the review to the clipboard when comments exist. `"ask"` prompts on `:wq`/`:x` and copies on `ZZ`; `"always"` copies without asking; `"never"` saves and quits without copying (for workflows that hand comments off with `tuicr review`). `--stdout` always exports. |
| `keys`                     | (none)       | Key bindings per context. See [Keys](#keys).                                                                                                               |
| `comment_tab_width`        | `4`          | Spaces inserted by Tab while typing in the vim comment box (Insert mode).                                                                                  |
| `wrap`                     | `false`      | Line wrap in the diff view. Toggle with `:set wrap!`.                                                                                                      |
| `wrap_style`               | `flow`       | Where wrapped unified diff rows continue: `flow` wraps from the left edge, `gutter` keeps wrapped content after the line-number gutter, leaving continuation rows without a line number or change bar. |
| `relative_line_numbers`    | `false`      | Show gutter numbers as rendered-row distances from the cursor; the cursor line keeps its own line number. Toggle with `:set relativenumber!`.              |
| `word_diff`                | `true`       | Pair each changed line's old and new versions and give the words that differ a stronger background. Lines rewritten past recognition stay unemphasized. Toggle with `:set worddiff!`. |
| `cursor_line`              | `true`       | Highlight the current cursor line and visual selection.                                                                                                    |
| `search_highlight`         | `true`       | Highlight `/` search matches in the diff view. Clear at runtime with `Esc`; `n` / `N` re-enable.                                                           |
| `transparent_background`   | `true`       | Let the terminal background show through panels. `false` paints the theme's `panel_bg`.                                                                    |
| `scroll_offset`            | `0`          | Minimum lines visible above and below the cursor when scrolling (like Vim's `scrolloff`).                                                                  |
| `hunk_jump_align`          | `visible`    | Where `]`/`[` hunk jumps and `}`/`{` file jumps leave their target: `visible` scrolls hunk jumps only as far as needed and keeps a file jump's new file header at the top, `top` puts the target at the top and `center` centers it. `top` and `center` leave `scroll_offset` lines above the target when the diff has them. |
| `no_update_check`          | `false`      | Skip startup update check when `true`.                                                                                                                     |
| `review_watch_interval_ms` | `1000`       | Poll interval for persisted review-session changes. Set to `0` to disable automatic local-session reloads.                                                 |
| `single_file_view`         | `false`      | Start in single-file view for supported review targets. Pristine `--all-files` mode always starts in single-file view.                                     |
| `username`                 | `"user"`     | Display name stamped on local comments and used as the viewer identity for local comment coloring.                                                         |
| `remote`                   | unset        | Default for [`--remote`](CLI.md#flags): the Git remote whose repository PR operations use. Set it to `"origin"` to work on a fork's own PRs instead of its upstream's. `--remote` and `--repo-url` override it. A checkout where the remote is missing or has no recognized forge URL uses the default repository, without a warning. |
| `diff_watch_interval_ms`   | `0`          | Poll interval for re-reading the local diff so uncommitted changes show without `:e`. The same tick refreshes the commit pane, including the "Staged changes" and "Unstaged changes" rows (in Git repos both rows always stay, even when a side is empty). A commit-range review, from `-r` or picked in the commit selector, keeps its range in the pane. With `-w` it refreshes only those two rows. Without it the pane never gains them. `0` (default) disables it. Ignored for PR and `--all-files` reviews. |
| `backend`                  | `libgit2`    | Git backend: `libgit2` or `cli`. Sparse-checkout repos auto-route to `cli`.                                                                                |
| `clipboard`                | (none)       | Ordered list of clipboard mechanisms for `:clip` / visual yank, e.g. `["arboard", "osc52"]`. Values: `arboard`, `pbcopy`, `subprocess` (xclip/wl-copy), `osc52`. Omit the key for automatic per-environment detection. |
| `clipboard_command`        | (none)       | Shell command that receives copied text on stdin, e.g. `"tmux load-buffer -"`. Tried before any other method. It must read all of the text and exit 0 within 5 seconds; a slower command is killed. If it fails or times out, tuicr copies with the normal order and warns, naming the failure and the method that copied instead: on the status bar, or on stderr after exit for a copy made or still running while quitting. |
| `comment_types`            | (none)       | Comment categories. Untyped by default. See [Comment types](#comment-types).                                                                               |
| `generated`                | (table)      | Collapse and progress settings for files `.gitattributes` marks `linguist-generated` or `gitlab-generated`. Collapsed by default. See [Generated files](#generated-files). |
| `export_legend`            | `true`       | Include the `Comment types:` legend in the exported review. Superseded by `legend` under [Export](#export).                                                |

## Git diff generation

The default `libgit2` backend uses patience diff and the indent heuristic to
keep changes aligned with code blocks. Set `backend = "cli"` to use Git's diff
output and its configured diff algorithm. These choices affect local Git
reviews; pull-request diffs come from the forge.

## Keys

`[keys.<context>]` tables rebind keys. Each entry maps a key sequence to an
action name, or to `"none"` to remove a binding.

```toml
[keys.normal]
"<C-s>" = "submit"
"<leader>w" = "toggle-wrap"
"Y" = "none"

[keys.file-tree]
"H" = "toggle-show-reviewed"

[keys.diff]
"M" = "go-to-viewport-middle"
```

`H`/`L` jump to the top/bottom of the diff viewport by default. `M` is
already previous comment there; binding `go-to-viewport-middle` to `M` under
`[keys.diff]` replaces it for the diff only.

### Keyboard layouts

Set `shortcut_map` at the top level, before any tables, to use the same
shortcuts with another keyboard layout. For example, this maps Russian
letters to the keys at the same positions on a US keyboard.

```toml
shortcut_map = [
  "ёйцукенгшщзхъфывапролджэячсмитьбюЁЙЦУКЕНГШЩЗХЪФЫВАПРОЛДЖЭЯЧСМИТЬБЮ",
  "`qwertyuiop[]asdfghjkl;'zxcvbnm,.~QWERTYUIOP{}ASDFGHJKL:\"ZXCVBNM<>",
]
```

The two strings pair characters by position. Include shifted characters
separately. If either string is empty, their lengths differ, or a character
repeats in the first string, tuicr warns at startup and ignores the map.

tuicr translates each key once before looking up its binding. Modifiers
stay the same except when an uppercase letter maps to ASCII punctuation
and Shift is the only modifier. For example, `Э` becomes a plain `"`.
With the default leader, `жу` runs `;e`, even if you have a binding for
`ж`. Help and hints still show the configured bindings.

This also applies in Vim Normal and Visual modes in the comment box.
The target character after `f` or `t` stays literal, including in `df`, `dt`,
`cf` and `ct`. Comments in Insert mode, searches, filters, command lines
and pasted text keep their original characters. The terminal sends
characters, so a key shared by two layouts always gets the same translation.

### Key notation

Key sequences use Vim notation. Plain characters stand for themselves, and
several in a row form a sequence. Everything else goes in `<...>`.

| Form       | Meaning                             | Examples                |
| ---------- | ----------------------------------- | ----------------------- |
| Plain text | Literal characters or a sequence    | `j`, `G`, `{`, `zz`     |
| `C-`       | Ctrl modifier inside `<...>`        | `<C-d>`                 |
| `A-`, `M-` | Alt modifier inside `<...>`         | `<A-x>`                 |
| `S-`       | Shift modifier inside `<...>`       | `<S-Tab>`               |
| `<lt>`     | Literal `<`                         | `<lt>`                  |
| `<leader>` | The key set by [`leader`](#options) | `<leader>w`             |
| `<Name>`   | Named key, case-insensitive         | `<Esc>`, `<CR>`, `<F5>` |

Write a shifted character as the character itself (`G`, `{`), not `<S-g>`. You
can combine modifier prefixes inside `<...>`.

A bare uppercase letter or symbol, and `<S-Tab>`, match with any modifiers held,
because terminals differ in whether they report Shift for them. Lowercase
letters, digits, and named keys match exactly the modifiers written.

Named keys are `Esc`, `Enter` (also `CR`, `Return`), `Tab`, `Backspace` (also
`BS`), `Delete` (also `Del`), `Insert`, `Up`, `Down`, `Left`, `Right`, `Home`,
`End`, `PageUp`, `PageDown`, `Space`, and `F1` to `F24`.

### Contexts

A binding in a more specific context wins over the same key sequence in a parent
context. A config binding wins over a built-in binding in the same context.

| Context           | Inherits | Active when                                         |
| ----------------- | -------- | --------------------------------------------------- |
| `global`          | (none)   | Always, even while typing                           |
| `normal`          | `global` | Any review pane                                     |
| `diff`            | `normal` | The diff is focused                                 |
| `file-tree`       | `normal` | The file tree is focused                            |
| `comments`        | `normal` | The comment navigator is focused                    |
| `commits`         | `normal` | The inline commit selector is focused               |
| `visual`          | `global` | Visual selection                                    |
| `summary`         | `global` | The `:summary` list                                 |
| `help`            | `global` | The help screen                                     |
| `messages`        | `global` | The `:messages` error view                          |
| `confirm`         | `global` | A yes/no dialog                                     |
| `targets`         | `global` | The review target selector (commits, PRs, sessions) |
| `theme-picker`    | `global` | The `:theme` picker                                 |
| `file-picker`     | `global` | The `<leader>p` file picker                         |
| `submit-picker`   | `global` | The bare `:submit` action picker                    |
| `submit-resolver` | `global` | The unmappable-comments step of `:submit`           |
| `submit-confirm`  | `global` | The final `:submit` confirmation                    |

Typing in the `:` line, a `/` search, a filter prompt, or the comment box uses
fixed editing keys and is not configurable.

`global` keys are read ahead of those inputs. A `[keys.global]` entry must be a
single key that holds Ctrl or Alt, or a function key, so it cannot take a
character you type. tuicr ignores any other entry with a startup warning. A
global key still wins over an editing key: `<C-s>` bound there no longer saves a
comment. A context that binds the same key wins over `global`.

There are no key timeouts. A key cannot both run an action and start a longer
sequence in the same context, so binding `d` removes `dd`. tuicr warns at
startup when a binding displaces another. Bind the displaced sequence to
`"none"` to silence the warning. `Ctrl-c` always exits and cannot be rebound.

A `{N}` count typed before a key in a review pane multiplies moves and scrolls,
repeats file and hunk jumps, and turns `go-to-bottom` into a jump to line `N`.

### Actions

You can bind any action in any context. Some only apply in specific contexts,
such as `toggle-select` in lists and `comment-range` in visual selection.

| Action                    | Description                                                        | Command                         |
| ------------------------- | ------------------------------------------------------------------ | ------------------------------- |
| `cursor-down`             | Move down                                                          |                                 |
| `cursor-up`               | Move up                                                            |                                 |
| `scroll-view-down`        | Scroll view down                                                   |                                 |
| `scroll-view-up`          | Scroll view up                                                     |                                 |
| `half-page-down`          | Half page down                                                     |                                 |
| `half-page-up`            | Half page up                                                       |                                 |
| `page-down`               | Full page down                                                     |                                 |
| `page-up`                 | Full page up                                                       |                                 |
| `scroll-left`             | Scroll left                                                        |                                 |
| `scroll-right`            | Scroll right                                                       |                                 |
| `go-to-top`               | Go to top                                                          |                                 |
| `go-to-bottom`            | Go to bottom ({N} jumps to line N)                                 |                                 |
| `go-to-line`              | Go to new-side line {N}                                            |                                 |
| `go-to-old-line`          | Go to old-side line {N}                                            |                                 |
| `next-file`               | Next file                                                          |                                 |
| `prev-file`               | Previous file                                                      |                                 |
| `next-hunk`               | Next hunk                                                          |                                 |
| `prev-hunk`               | Previous hunk                                                      |                                 |
| `next-comment`            | Next comment                                                       |                                 |
| `prev-comment`            | Previous comment                                                   |                                 |
| `next-commit`             | Show next commit                                                   |                                 |
| `prev-commit`             | Show previous commit                                               |                                 |
| `center-cursor`           | Center the cursor line                                             |                                 |
| `cursor-to-top`           | Scroll the cursor line to the top                                  |                                 |
| `cursor-to-bottom`        | Scroll the cursor line to the bottom                               |                                 |
| `go-to-viewport-top`      | Move the cursor to the top of the viewport                         |                                 |
| `go-to-viewport-middle`   | Move the cursor to the middle of the viewport                      |                                 |
| `go-to-viewport-bottom`   | Move the cursor to the bottom of the viewport                      |                                 |
| `focus-next`              | Focus next pane                                                    |                                 |
| `focus-prev`              | Focus previous pane                                                |                                 |
| `focus-left`              | Focus the pane to the left                                         |                                 |
| `focus-right`             | Focus the pane to the right                                        |                                 |
| `focus-up`                | Focus the pane above                                               |                                 |
| `focus-down`              | Focus the pane below                                               |                                 |
| `toggle-file-list`        | Show or hide the file list                                         |                                 |
| `select`                  | Open or activate the item under the cursor                         |                                 |
| `select-full`             | Expand the whole gap under the cursor                              |                                 |
| `toggle-select`           | Toggle the item under the cursor                                   |                                 |
| `toggle-expand`           | Toggle directory or gap                                            |                                 |
| `expand-all`              | Expand all directories                                             |                                 |
| `collapse-all`            | Collapse all directories                                           |                                 |
| `filter-include`          | Include files matching a regex                                     |                                 |
| `filter-exclude`          | Exclude files matching a regex                                     |                                 |
| `clear-include`           | Clear the include filter                                           |                                 |
| `clear-exclude`           | Clear the exclude filter                                           |                                 |
| `quit`                    | Quit                                                               |                                 |
| `quit-if-saved`           | Save unsaved changes, then quit                                    | `:q`, `:quit`                   |
| `force-quit`              | Quit without saving                                                | `:q!`, `:quit!`                 |
| `write`                   | Save the session                                                   | `:w`, `:write`                  |
| `write-quit`              | Save and quit, asking to copy the review if comments exist         | `:x`, `:wq`                     |
| `export-quit`             | Save, copy the review if comments exist, and quit                  |                                 |
| `reload`                  | Reload the diff and comments (PR mode: refetch the PR)             | `:e`, `:reload`                 |
| `toggle-reviewed`         | Toggle file reviewed                                               |                                 |
| `toggle-hunk-reviewed`    | Toggle hunk reviewed                                               |                                 |
| `comment-line`            | Comment on the cursor line                                         |                                 |
| `comment-file`            | Comment on the file                                                |                                 |
| `comment-review`          | Comment on the whole review                                        |                                 |
| `edit-comment`            | Edit the comment at cursor                                         |                                 |
| `edit-comment-at-end`     | Edit the comment at cursor, text cursor at end                     |                                 |
| `delete-comment`          | Delete the comment at cursor                                       |                                 |
| `edit-file`               | Open the focused file in $EDITOR                                   | `:edit`                         |
| `visual-mode`             | Start a visual selection                                           |                                 |
| `comment-range`           | Comment on the selection                                           |                                 |
| `suggest-range`           | Suggest a change to the selection                                  |                                 |
| `copy-selection`          | Copy the selected text                                             |                                 |
| `export`                  | Copy the review to the clipboard                                   | `:clip`, `:export`              |
| `export-force-quit`       | Copy the review to the clipboard and quit without saving           | `:clipq`                        |
| `copy-comment`            | Copy the comment at cursor                                         |                                 |
| `copy-url`                | Copy the pull request URL (PR mode)                                | `:copy-url`                     |
| `open-url`                | Open the pull request in the browser (PR mode)                     | `:open-url`                     |
| `clear`                   | Clear comments and reviewed marks                                  | `:clear`                        |
| `clear-comments`          | Clear comments                                                     | `:clearc`                       |
| `search`                  | Search (filter in lists)                                           |                                 |
| `search-next`             | Next search match                                                  |                                 |
| `search-prev`             | Previous search match                                              |                                 |
| `clear-search-highlight`  | Clear search highlight                                             |                                 |
| `command-mode`            | Enter command mode                                                 |                                 |
| `help`                    | Toggle help                                                        | `:help`, `:h`                   |
| `messages`                | Show full details for the current error                            | `:messages`                     |
| `version`                 | Show the version                                                   | `:version`                      |
| `check-update`            | Check for updates                                                  | `:update`                       |
| `exit`                    | Close or cancel                                                    |                                 |
| `redraw`                  | Redraw the screen                                                  |                                 |
| `set-wrap`                | Wrap long lines                                                    | `:set wrap`                     |
| `toggle-wrap`             | Toggle line wrap                                                   | `:set wrap!`, `:wrap`           |
| `set-relativenumber`      | Show relative line numbers                                         | `:set relativenumber`           |
| `set-norelativenumber`    | Show absolute line numbers                                         | `:set norelativenumber`         |
| `toggle-relativenumber`   | Toggle relative line numbers                                       | `:set relativenumber!`          |
| `set-worddiff`            | Emphasize changed words                                            | `:set worddiff`                 |
| `set-noworddiff`          | Do not emphasize changed words                                     | `:set noworddiff`               |
| `toggle-worddiff`         | Toggle changed-word emphasis                                       | `:set worddiff!`                |
| `toggle-vim`              | Toggle vim editing in comments                                     | `:vim`, `:set vim!`             |
| `set-vim`                 | Use vim editing in comments                                        | `:set vim`                      |
| `set-novim`               | Use plain editing in comments                                      | `:novim`, `:set novim`          |
| `show-commits`            | Show the commit selector                                           | `:set commits`                  |
| `hide-commits`            | Hide the commit selector                                           | `:set nocommits`                |
| `toggle-commits`          | Show or hide the commit selector                                   | `:set commits!`                 |
| `show-reviewed`           | Show reviewed files                                                | `:set reviewed`                 |
| `hide-reviewed`           | Hide reviewed files                                                | `:set noreviewed`               |
| `toggle-show-reviewed`    | Show or hide reviewed files                                        | `:reviewed`, `:set reviewed!`   |
| `set-minimal`             | Use the minimal UI                                                 | `:set minimal`                  |
| `set-nominimal`           | Use the full UI                                                    | `:set nominimal`                |
| `toggle-minimal`          | Toggle the minimal UI                                              | `:set minimal!`                 |
| `collapse-generated`      | Collapse generated files                                           | `:set generated`                |
| `expand-generated`        | Expand generated files                                             | `:set nogenerated`              |
| `toggle-generated`        | Collapse or expand generated files                                 | `:generated`, `:set generated!` |
| `toggle-diff-view`        | Switch unified and side-by-side diff                               | `:diff`                         |
| `toggle-single-file-view` | Toggle single-file view                                            | `:focus`, `:f`                  |
| `stage`                   | Stage reviewed files                                               | `:stage`                        |
| `open-commits`            | Open the review target selector on Local                           | `:commits`, `:targets`          |
| `open-prs`                | Open the review target selector on Pull Requests                   | `:prs`                          |
| `open-sessions`           | Open the review target selector on Sessions                        | `:sessions`, `:reviews`         |
| `next-tab`                | Next tab                                                           |                                 |
| `prev-tab`                | Previous tab                                                       |                                 |
| `toggle-review-requested` | Cycle the PR scope: all, review requested, requested by name       |                                 |
| `toggle-empty-sessions`   | Show or hide empty sessions                                        |                                 |
| `delete-session`          | Delete the session under the cursor                                |                                 |
| `submit`                  | Pick a review event to submit (PR mode)                            | `:submit`                       |
| `submit-comment`          | Submit a COMMENT review                                            | `:submit comment`               |
| `submit-approve`          | Submit an APPROVE review                                           | `:submit approve`               |
| `submit-request-changes`  | Submit a REQUEST_CHANGES review                                    | `:submit request-changes`       |
| `submit-draft`            | Push a pending (draft) review                                      | `:submit draft`                 |
| `mark-ready`              | Mark the pull request ready for review (PR mode)                   | `:ready`                        |
| `mark-draft`              | Convert the pull request back to draft (PR mode)                   | `:draft`                        |
| `summary`                 | List pending comments                                              | `:summary`                      |
| `theme-picker`            | Pick a theme                                                       | `:theme`                        |
| `comments-unresolved`     | Show unresolved remote comments (PR mode)                          | `:comments unresolved`          |
| `comments-all`            | Show all remote comments, resolved and outdated included (PR mode) | `:comments all`                 |
| `comments-hide`           | Hide remote comments (PR mode)                                     | `:comments hide`                |
| `submit-advance`          | Continue to submit confirmation                                    |                                 |
| `reload-pr`               | Reload the pull request                                            |                                 |
| `file-picker`             | Jump to a file by path                                             |                                 |
| `yes`                     | Confirm                                                            |                                 |
| `no`                      | Decline                                                            |                                 |

## Whitespace comparison

`ignore_whitespace = "auto"` ignores whitespace in files with extensions
`json`, `js`, `jsx`, `mjs`, `cjs`, `ts`, `tsx`, and `rs`. Unknown extensions,
extensionless files, Python, and YAML compare normally unless overridden.

Use `[ignore_whitespace_overrides]` to replace the decision for an extension.
For example, `rs = false` keeps Rust whitespace changes and `custom = true`
ignores whitespace in `*.custom` files. Values keep the same meaning regardless
of the built-in defaults. Keys are case-insensitive extensions without a leading
dot, path, or glob. The table is ignored with a warning outside auto mode.

Auto mode is a review heuristic, not a guarantee of equivalent behavior:
whitespace inside strings can still matter in the listed languages. These
settings affect only local VCS diffs; pull-request diffs are unchanged.

## Themes

Bundled themes:

`dark`, `light`, `ayu-light`, `ayu-mirage`, `onedark`, `github-light`, `github-dark`, `github-dark-colorblind`, `catppuccin-latte`, `catppuccin-frappe`, `catppuccin-macchiato`, `catppuccin-mocha`, `everforest-dark`, `everforest-light`, `gruvbox-dark`, `gruvbox-light`, `nord-dark`, `nord-light`, `nord-dark-high-contrast`, `nord-light-high-contrast`, `solarized-light`, `solarized-dark`, `tokyo-night-storm`, `tokyo-night-day`.

Local themes:

- `--theme <name>` and config `theme = "<name>"` first check bundled theme names, then try `<themes dir>/<name>.toml`.
- `theme_dark` and `theme_light` follow the same bundled-then-local lookup.
- Bundled names win if a local file uses the same name.
- TOML comments are supported, so local theme files can document where palette values came from.

### Local theme file format

Local theme files are flat TOML files with required palette keys matching tuicr's UI colors.
Use the checked-in example for a complete file, then adjust the palette values to taste.

```toml
# ~/.config/tuicr/themes/my-theme.toml
# Local theme file names are selected by theme name.
# `theme = "my-theme"` loads `my-theme.toml` from the local themes directory.

panel_bg = "#011627"
bg_highlight = "#1d3b53"
fg_primary = "#c3ccdc"
fg_secondary = "#a1aab8"
# Optional: color selection markers independently of focused pane borders.
selection_marker = "#242d38"
# `syntax_theme` points to a local `.tmTheme` file, relative to this file.
syntax_theme = "my-theme.tmTheme"

# Remaining keys are required. See `examples/tuicr-teal.toml` for the full list.
diff_add = "#21c7a8"
diff_del = "#ff5874"
status_bar_bg = "#252c3f"
mode_bg = "#82aaff"
```

Notes:

- Palette color keys are required, except for the optional `selection_marker`.
- Color values accept named terminal colors or `#RRGGBB`.
- `syntax_theme` is optional. When present it must point to a local `.tmTheme` file.
- Relative `syntax_theme` paths resolve relative to the local theme TOML file. If the local theme TOML file is a symlink and the syntax theme is not beside the symlink, tuicr also looks beside the symlink target.
- If `syntax_theme` is omitted, tuicr falls back to a bundled dark or light syntax theme based on the local theme background.
- If the configured syntax theme is missing or invalid, tuicr warns and uses the bundled syntax theme while keeping the local UI theme.
- `theme`, `theme_dark`, and `theme_light` may name either a bundled theme or a local theme file without the `.toml` suffix.
- A ready-to-copy example lives at [`examples/tuicr-teal.toml`](../examples/tuicr-teal.toml) with its matching [`examples/tuicr-teal-syntax.tmTheme`](../examples/tuicr-teal-syntax.tmTheme) syntax theme.

To try the checked-in example locally:

```sh
mkdir -p ~/.config/tuicr/themes
cp examples/tuicr-teal.toml examples/tuicr-teal-syntax.tmTheme ~/.config/tuicr/themes/
tuicr --theme tuicr-teal
```

### Selection markers

Local themes can set the optional `selection_marker` color independently of
`border_focused`, which otherwise colors both diff cursor markers/range bars and
focused pane borders. Selector arrows also use `selection_marker` when set;
omitting it preserves each indicator's existing appearance.

For matching marker and highlight colors, set these in your **local theme file**:

```toml
selection_marker = "#242d38" # optional marker foreground
cursor_line_bg = "#242d38"   # existing diff cursor-row background
bg_highlight = "#242d38"     # existing list/visual-selection background
```

The marker setting does not change row backgrounds, focused pane borders, or
informational text. PR numbers and commit hashes continue to use `cursor_color`.
It does not add backgrounds to selected commit-range rows that previously had none.
Values accept the same named colors or `#RRGGBB` syntax as other theme colors;
an invalid value rejects the theme. Switching themes uses the new theme's marker
setting; cancelling a theme preview restores the original setting.

### Resolution precedence

When multiple sources are set, tuicr resolves the theme in this order:

1. `--theme <THEME>` flag
2. `theme` in the config file
3. `theme_dark` + `theme_light` in config (chosen by appearance)
4. `theme_dark` alone or `theme_light` alone in config (appearance ignored)
5. `--appearance <MODE>` flag (only when no explicit theme or variants are set)
6. `appearance` in config (only when no explicit theme or variants are set)
7. Bundled default (`system`)

Invalid `--theme` values cause an immediate non-zero exit. The same is true when a selected
local theme file exists but is invalid. Invalid config-selected local themes emit startup warnings
and fall back through normal precedence.

## Syntaxes

Diffs are highlighted with the grammars bundled from [bat](https://github.com/sharkdp/bat). For a
language they lack, drop its Sublime Text grammar (`*.sublime-syntax`) into the sibling
`syntaxes/` directory (`~/.config/tuicr/syntaxes/` on Linux / macOS, `%APPDATA%\tuicr\syntaxes\`
on Windows). It applies to the file extensions the grammar's `file_extensions` lists.

Grammars that `extends:` another (a Sublime Text 4 feature) are not supported. A file that fails to
parse is skipped with a startup warning, as is one with an empty context list in a `push`/`set` list
(`push: [[]]`) or a non-string `escape`, which crash the grammar loader. Loading any grammar here adds about 200ms to startup.

## Comment types

Comment categories control:

- The classification badge shown in the TUI (color + label)
- The `[TYPE]` tag in the exported markdown and in comments submitted to a forge
- The Tab cycle order in comment mode

### Fields

| Field        | Required | Description                                                                             |
| ------------ | -------- | --------------------------------------------------------------------------------------- |
| `id`         | yes      | Stable internal value. Saved in sessions and used for matching.                         |
| `label`      | no       | Visible tag in the UI, export, and submitted comments (`[QUESTION]`, `[NITPICK]`). Defaults to `id` uppercased. |
| `definition` | no       | Guidance text for LLMs, included in the exported `Comment types:` legend.               |
| `color`      | no       | Comment badge / border color. Terminal name (`yellow`, `light_red`) or hex (`#RRGGBB`). |

### Defaults

If `comment_types` is missing, comments are **untyped** (`None`): no `[TYPE]` tag is prepended on
submit or export, and no badge is shown in the TUI. Define `comment_types` to opt into
classifications.

### The `None` type

`None` is always available regardless of config — it is the default when no types are configured,
and it is appended to the end of the Tab cycle when they are, so you can always leave a comment
untyped. An untyped comment never renders a `[TYPE]` tag, a badge, or a legend entry (file-level
comments still keep their `File-level:` marker on submit).

### `tuicr review add --type`

When `comment_types` is configured, `tuicr review add --type <id>` warns on stderr if `<id>` is not
one of them, listing the ids that are. The comment is still stored and the command still exits `0`,
so scripted callers keep working. With `comment_types` unset there is nothing to check against and
no warning is emitted.

### Replacement semantics

`comment_types` is a full replacement of the _configured_ types. If you define 2 types, those 2 —
plus `None` — are available, and the first configured type becomes the default. Invalid entries are
ignored with startup warnings; if every entry is invalid, tuicr falls back to `None` only.

### Minimal example

```toml
comment_types = [
  { id = "question", definition = "ask for clarification" },
  { id = "blocker", color = "red", definition = "must be fixed before merge" },
]
```

## Forge

Settings under the `[forge]` section control how tuicr submits reviews to GitHub, GitLab, Gitea/Forgejo,
Bitbucket, Azure DevOps, and Gerrit.

```toml
[forge]
comment_type_prefix = false
```

| Key                   | Default | Description                                                                                                                                                                 |
| --------------------- | ------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `comment_type_prefix` | `true`  | Prepend `[TYPE] ` to comment bodies on submit (e.g. `[ISSUE] Magic number should be a constant`). The tag uses the type's `label`, uppercased — the same text the TUI badge and export show. Set to `false` to send the raw comment body without a classification tag. |
| `comment_type_format` | `"[{LABEL}] "` | Template for that prefix. `{label}` is the type's `label` as written in `comment_types` (or its `id`), `{LABEL}` the same uppercased. Must contain one of them, otherwise it is ignored with a startup warning. Only affects submitted comments; the TUI badge and the clipboard export keep the `[TYPE]` form. |
| `pr_search`           | unset   | GitHub search for the Pull Requests review scope (`r`). Same syntax as `gh pr list --search` (for example `review-requested:@me draft:false status:success`). Applied only on GitHub; other forges ignore it. Unset keeps `review-requested:@me`. When set, the scope shows as `search` in the PR tab. |
| `gitlab_diff_page_size` | `100` | Files per page when tuicr reads a GitLab merge request's diff (`per_page` of the `/diffs` endpoint), from 1 to 100. Some self-hosted GitLab instances answer HTTP 500 for a page above their own limit, whatever the size of the merge request; tuicr then fails to open it and names this key. Set it to a value the instance accepts (for example `30`). Diffs are read up to 100 pages, so the largest merge request that opens is 100 × this value files. Applied only on GitLab. |

When enabled (the default), submitted comments look like:

```
[SUGGESTION] Consider adding unit tests
[ISSUE] Magic number should be a named constant
[NOTE] File-level: This module could use a doc comment
```

When disabled, the same comments are submitted without the prefix:

```
Consider adding unit tests
Magic number should be a named constant
This module could use a doc comment
```

For [Conventional Comments](https://conventionalcomments.org/), use lowercase labels and a
`label:` format. Decorations go in the label itself:

```toml
comment_types = [
  { id = "suggestion" },
  { id = "nitpick", label = "nitpick (non-blocking)" },
]

[forge]
comment_type_format = "**{label}:** "
```

```
**suggestion:** Consider adding unit tests
**nitpick (non-blocking):** File-level: Prefer `snake_case` here
```

This applies to inline line comments, file-level comments, and review-level comments pushed via
`:submit`. The prefix works the same way on GitLab, Gitea/Forgejo, Bitbucket, Azure DevOps, and Gerrit
submissions.

## Export

Settings under the `[export]` section control the Markdown that `y` and `:clip` copy to the clipboard, and that `--stdout` prints. They do not affect reviews you push to a forge with `:submit`; see [Forge](#forge) for those.

Every key defaults to what tuicr has always emitted, so your exports stay byte-identical until you set one. Setting a string key to `""` omits that line along with the blank line after it:

```toml
[export]
intro = ""
scope_line = false
comments_header = "## Comments"
```

| Key                      | Default                                                                      | Description                                                                                                                                 |
| ------------------------ | ---------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------- |
| `intro`                  | `I reviewed your code and have the following comments. Please address them.` | Opening line above the comment list. Set to `""` to omit it.                                                                                |
| `scope_line`             | `true`                                                                       | Emit the `Reviewing <scope>` line naming the staged, unstaged, commit, or pull request scope.                                               |
| `pr_metadata`            | `true`                                                                       | Emit the `URL:` and `Head:` lines in pull request mode. Independent of `scope_line`, because an agent needs both to fetch the pull request. |
| `comments_header`        | `## Local tuicr Comments`                                                    | Heading above comments you wrote in the TUI. Set to `""` to omit it.                                                                        |
| `remote_comments_header` | `## Existing <Forge> Comments`                                               | Heading above unresolved forge threads. Appears only in pull request mode. Unset, it names the pull request's forge (`GitHub`, `GitLab`, `Gitea/Forgejo`, `Bitbucket`, `Azure DevOps`, `Gerrit`). Set to `""` to omit it. |
| `legend`                 | `true`                                                                       | Emit the `Comment types:` legend. Takes precedence over the top-level `export_legend` key when set.                                         |
| `session_header`         | `true`                                                                       | Emit the `## Session: <slug>` header naming the session. Set to `false` for agents that treat it as noise.                                  |
| `code_context`           | `false`                                                                      | Put the commented lines, plus up to two diff lines either side, in a `diff` code block under each line and range comment. See [Code context](#code-context). |
| `exclude_types`          | `[]`                                                                         | Comment type ids to leave out of the export, and out of its `Comment types:` legend. `"none"` names untyped comments. See [Excluding comment types](#excluding-comment-types). |

The example above produces an export that opens directly on the comment list:

```markdown
## Comments

1. **[ISSUE]** `src/auth.rs:42` - Magic number should be a named constant
```

### Code context

With `code_context = true`, each line and range comment carries the code it is about, so an agent need not open the file to see it:

````markdown
1. **[ISSUE]** `src/lib.rs:13` - Name this
   ```diff
   @@ -12,3 +12,4 @@
   -    let y = 2;
   +    let y = 3;
   +    let z = 4;
        x + y + z
    }
   ```
````

The lines come from the diff already loaded, so context stops at the edge of the hunk rather than reaching into unchanged code. The two lines of context are diff rows, whether added, removed or unchanged, so they can cover fewer than two lines of the new file. The `@@` header gives the first line number on each side.

File-level and review-level comments stay as they are. A line or range comment also gets no block when:

- its lines are not in the hunks, including lines you revealed by expanding a gap;
- the diff shown now is not the one it was written against. A comment made on one commit gets code only while exactly that commit is selected, and a comment made on the full diff gets code only while no commit subset is selected.

### Excluding comment types

`exclude_types` keeps comments meant for someone else out of the export. With one type for the pull request author and one for an agent, the agent's export holds only its own comments:

```toml
comment_types = [
  { id = "agent", definition = "for the agent: a question or a change to make" },
  { id = "pr", definition = "for the pull request author" },
]

[export]
exclude_types = ["pr", "none"]
```

Ids match the `id` of a `comment_types` entry, ignoring case. `"none"` names untyped comments, the same id `tuicr review add --type none` uses. An id that no `comment_types` entry defines still applies, since comments added with `tuicr review add --type` may carry it, but tuicr warns about it at startup.

Excluded comments stay in the session, so `:submit` still posts them and `tuicr review comments` still lists them. When every comment is excluded, `y` and `:clip` say there are no comments to export, and `:wq` quits without offering to copy.

### Relationship to `export_legend`

The top-level `export_legend` key predates this section and still works. When both are set, `legend` wins. When `[export]` omits `legend`, `export_legend` stays in force, so adding an `[export]` block to trim the intro will not switch the legend back on.

## Generated files

Files marked as code-generated in `.gitattributes` start collapsed to their header row, so a review of hand-written code is not buried under regenerated protobufs or API clients. Press `Space` in the diff to expand one.

A file counts as generated when `.gitattributes` sets either `linguist-generated` (GitHub's Linguist) or `gitlab-generated`. Both documented spellings work:

```gitattributes
*.pb.go linguist-generated=true
schema.generated.ts gitlab-generated
vendor/** linguist-generated=true
```

Resolution is delegated to git itself, so nested `.gitattributes` files, `.git/info/attributes`, `core.attributesFile`, and `[attr]` macros all behave the way `git check-attr` does. An explicit opt-out — `-linguist-generated`, `linguist-generated=false`, `-gitlab-generated`, or `gitlab-generated=false` — wins over an opt-in on either attribute, so a directory-wide rule can be excepted per file.

To show generated files expanded, or to leave them out of review progress:

```toml
[generated]
collapse = false
count = false
```

| Key        | Default | Description                                                                                                                       |
| ---------- | ------- | --------------------------------------------------------------------------------------------------------------------------------- |
| `collapse` | `true`  | Hide the diff body of generated files, leaving the header row. `Space` expands one file; `:set generated!` toggles all of them.     |
| `count`    | `true`  | Count generated files toward the `Files · reviewed/total` progress indicator. |

Whenever generated files are detected (`collapse = true` or `count = false`), the file list title reports `N generated`, headers carry a `[generated]` label, and generated filenames are dimmed in the tree. A collapsed file's header also shows how many comments and visible remote threads its hidden body holds, for example `· 2 comments`.

`count` is deliberately independent of `collapse`: expanding a generated file to look at it should not add it to the denominator, or review progress would drop as a side effect of looking. You can also exclude generated files from progress without collapsing them.

Runtime commands:

| Command             | Effect                                            |
| ------------------- | ------------------------------------------------- |
| `:set generated`    | Collapse generated files.                         |
| `:set nogenerated`  | Show generated files.                             |
| `:set generated!`, `:generated` | Toggle.                               |

`.gitattributes` is read from the local worktree, so this needs a git repository: mercurial and non-colocated jujutsu repos report nothing as generated (colocated jujutsu repos work), and in pull request mode the attributes come from your local checkout rather than the pull request's head; with no matching local checkout nothing is collapsed. Detection also quietly finds nothing when libgit2 cannot open the repository, for example one using the reftable ref format or the `relativeworktrees` extension. Attributes are re-read on reload (`:e`), so editing `.gitattributes` mid-session takes effect without a restart.

To hide files from a review entirely rather than collapse them, use `.tuicrignore` below.

## .tuicrignore

tuicr reads `.tuicrignore` from the repository root and excludes matching files from all review diffs. Rules follow gitignore-style pattern matching, including `!` negation.

`.gitignore` files are also honored automatically, at every directory level the way git applies them: a nested `.gitignore` can re-include what a parent one ignores.

Example:

```gitignore
target/
dist/
*.lock
!Cargo.lock
```

## Compact folders

Set `compact_folders = true` to reduce nesting in the file tree. For example,
`app/src/main/kotlin/Editor.kt` appears as one `app/src/main/kotlin/` directory
row with `Editor.kt` one level below it.

A chain stops at a directory containing a review file directly or more than one
child directory. Chains follow the active file filters, so hiding a sibling can
join more directories. Opening or closing a joined row affects the whole chain;
expand-all, collapse-all, and full-path search continue to work. Long labels use
the existing horizontal scrolling. The default is `false`; there is no runtime
toggle.

## Home Manager

With Home Manager, enable tuicr with `programs.tuicr.enable = true;` and put the
same settings in `programs.tuicr.settings`:

```nix
programs.tuicr = {
  enable = true;
  settings = {
    theme = "catppuccin-mocha";
    diff_view = "side-by-side";
    mouse = true;
  };
};
```
