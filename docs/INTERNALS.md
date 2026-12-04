# App internals (tuicr)

Subsystem invariants, loaded on demand from `AGENTS.md`. Cross-cutting rules and the numbered general gotchas stay in `AGENTS.md`; forge and PR mode live in [FORGES.md](FORGES.md). User-facing behaviour is in [KEYBINDINGS.md](KEYBINDINGS.md), [CONFIG.md](CONFIG.md) and [CLI.md](CLI.md); this page holds only what the code needs beyond it.

## File tree filters (`FileTreeFilter`, `src/app/file_filter.rs`)

- `show_reviewed` (`:set reviewed!`, config `show_reviewed`) is command-only: single-stroke keys are reserved for vim motions.
- Two predicates on purpose: `file_matches_patterns()` (`i`/`e` only: the review *population*, used by `file_count()`, `reviewed_count()`, `/` search) vs `file_passes_filter()` (that plus `show_reviewed`). Counting visible rows would render the progress fraction as `0/n` when reviewed files are hidden. Only the file-level `reviewed` flag hides; a file with individually `R`-marked hunks stays visible. `is_hunk_reviewed` hashes every hunk, so call it only when the answer is needed.
- `FileTreeFilter` has a hand-written `Default` because `show_reviewed` defaults to *true*.
- Marking a file reviewed while hiding deletes the cursor's row, so `toggle_reviewed_for_file_idx` calls `advance_past_hidden_file()` (next visible file, wrapping, parking at the overview when empty) regardless of `adjust_cursor`.
- `file_filter.draft` makes the tree a text-input sub-state of `InputMode::Normal` (same shape as `pr_filter_draft`); `App::key_context()` returns `None` while it is `Some`, so keys go to the prompt editor (`map_prompt_key`). An open prompt owns input whatever panel has focus (a click can move focus to the diff): `handler::handle_normal_action` checks it before `focused_panel`, and a diff drag is ignored while it is open (no `VisualSelect`).
- `handler::handle_paste` is the one paste table: prompts and picker filters accept paste; other Normal-mode paste is dropped on purpose.
- `main.rs` routes keys through `handler::handle_key`, so tests drive the real path. Keys are focus-scoped through `KeyContext::FileTree`: the tree claims `i`/`e`/`I`/`E`/`/` (with `/` bound to `FileTreeSearch`); the diff keeps `i` = edit comment, `/` = search diff.
- Filters apply at render/measure time and are never persisted, unlike `.tuicrignore`, which drops files at load time.

## Input: actions and keymap (`src/input/`, `src/handler.rs`)

- Every user intent is an `Action` (`action.rs`). Keys and `:` commands both resolve to one and go through dispatch, which calls `App`.
- `ACTIONS` registers each bindable action once with its config name (`toggle-reviewed`), `:` command names, help text, and `CountMode`. `CountMode` defines how a `{N}` count prefix applies (scale the step, repeat, turn `G` into `GoToLine`, or pass it through). Variants omitted from `ACTIONS` are unbindable: internal input events (`InsertChar`, `Paste`, mouse scrolls) and mode-specific duplicates of listed actions (such as `CommitSelectDown`, `SubmitPickerConfirm`, and `FileTreeSearch`).
- Dispatch takes `Invocation { action, count }`. `:42` is `Invocation { GoToLine, Some(42) }`, which does the same as `42G`. `handler::dispatch_action` resolves the count, then tries `handle_mode_independent_action` (behavior that is the same in every mode: quit, write, option toggles, submit, …) before the active mode or pane handler.
- `handle_command_action` exits command mode before dispatching. Only `:theme <name>` and `:file <path>` take a free-form argument (`ParsedCommand`).
- `DEFAULT_BINDINGS` (`keymap.rs`) lists every default key as a `Binding` (context, key notation, action), the same type `[keys]` entries parse into. `KeyContext` mirrors the input state (`App::key_context()`). The four review panes inherit `Normal`, and every context inherits `Global` (`<C-l>` → `Redraw`). A more specific context overrides a parent binding for the same sequence. Text-input states have no `KeyContext` and use `text_input::map_prompt_key`/`map_command_key`/`map_comment_key` (`map_file_picker_filter_key` adds `↑`/`↓`).
- Multi-key sequences (`zz`, `ZZ`, `dd`, `<leader>e`) live in the same map without timeouts. A key cannot be both a standalone binding and a prefix of a longer one. A key that breaks a pending sequence resolves on its own (`z` then `j` moves down).
- `handler::handle_key` is the full key path: the double `Ctrl-c` exit, `global` bindings, the vim comment editor, `{N}` digits (review panes only), sequence resolution through `App::pending_keys` against the context's effective map, then `dispatch_action`. Text-input states use the fixed editor keys in `text_input.rs` instead of the map. `global` bindings run first, so they never reach a text buffer or break a pending sequence.
- `KeyChord` (`keyspec.rs`) compares the key code and the exact modifiers. A binding written `<*-G>` accepts any modifiers. The defaults use it where terminals disagree on reporting Shift for a shifted character.
- `src/app/tests/default_keys_tests.rs` pins default key behavior. Its table test (`should_map_every_key_to_its_action`) checks the `Action` that `handler::map_normal_path_key` returns for every key in every context (review panes, popups and dialogs, text inputs); changing a default binding must update a row in that table. A second group drives `handler::handle_key` and `handler::handle_paste` for behavior a single key's action cannot show: prefix keys (`zz`, `ZZ`, `dd`, `<leader>e`), `{N}` counts, the vim comment editor, paste, and keys read before any map (`Ctrl-c`, `Ctrl-l`).

## Modes and pickers (`InputMode`, `src/app/mod.rs`)

- `Summary`: `Enter` jumps to the comment in the continuous diff (leaving single-file view); a reviewed file/hunk is revealed without clearing its persisted state.
- `ThemePicker` (`src/app/theme_picker.rs`): previews go through `App::set_theme` (renderers read `&app.theme` per frame, so nothing else needs invalidating; `set_theme` also drops `App::pr_info_rows_cache`). `Enter` never writes `config.toml`; `Esc` reverts to a `Theme` snapshot taken on entry. `Theme` has a manual `Clone` because its `OnceLock` highlighter cache is not `Clone`. `:theme <name>` applies directly.
- `FilePicker` (`src/app/file_picker.rs`): built like `ThemePicker`. Candidates are captured on open from files passing `file_passes_filter`; a background reload can replace `diff_files` meanwhile, so `Enter` re-resolves by display path and re-checks the filter (`jump_to_file`).
- Comment navigation (`CommentNavigatorState`/`CommentNavigatorItem`) derives from `line_annotations`, so local comments and visible remote threads jump to the annotations the diff renders (`move_cursor_to_annotation`). The navigator hides when no comment rows exist.

## Startup, themes, syntaxes, update

- `src/syntax/mod.rs` translates the ANSI-slot placeholders some bat-compatible Base16 `.tmTheme` files use.
- `syntax::load_user_syntaxes` adds sibling `syntaxes/*.sublime-syntax` once, before the first `SyntaxHighlighter` exists; an absent/empty dir skips the ~200ms relink.
- `tuicr update` exits before TUI setup (flow in `src/update/`). `installation::detect_external_manager` (pacman DB ownership, Home Manager generation links under `$XDG_STATE_HOME`, declarative Nix profiles in `/etc/profiles/per-user` and `/run/current-system/sw`) runs before path-based detection. Homebrew core vs tap comes from the keg's `INSTALL_RECEIPT.json`, since the Cellar path is identical for both.
- **GNU Linux release binaries stay dynamically linked** (static glibc can crash loading a host NSS module such as Fedora's `libnss_myhostname`); musl artifacts are the static builds. Direct updates keep the running binary's GNU/musl target when choosing an asset.
- **`--line N`**: `App::pending_start_line` is applied by `apply_pending_start_line` after the first `terminal.draw`, because centering needs the viewport height render measures; it waits while a modal/selector is open or no rows exist. `main.rs` repaints in the same synchronized update so the unpositioned frame never shows.

## Render, coloring, layout

**Generated files** (`src/generated.rs`, `src/app/generated.rs`): files `.gitattributes` marks `linguist-generated` or `gitlab-generated` collapse by default (`[generated] collapse`, `:set generated!`) but stay in the diff.
- `App::should_collapse_file` is the single collapse predicate for annotations, both renderers and height math. Order: reveal (`revealed_reviewed_file`), then the `Space` override (`collapse_override`, keyed to the file's `content_hash`), then reviewed, then generated.
- Collapsed bodies emit no annotations, so `collapsed_file_comment_count` puts `· N comments` on the header instead.
- Detection is memoized per attributes root (`generated_root`) and display path (`generated_probed`); changing roots, including to no matching checkout, clears both caches. Reload also clears them. `-attr` or `attr=false` on either attribute wins. Uses `Repository::open`, not `discover`, so an hg or non-colocated jj root never reads an enclosing repo's attributes. PR mode reads the local checkout's attributes, if any.

- All files become one `Vec<Line>` sliced by `scroll_offset`.
- Syntax coloring happens at render, not parse: backends leave `highlighted_spans` as `None`; the diff view calls `App::color_visible_hunks` (`src/app/coloring.rs`) for hunks in the viewport ±1 screen (`colored_hunks` records visited hunks; rebuilding annotations clears it). Container grammars (`needs_full_file_highlight`: Vue, Svelte, PHP, ...) are colored from whole-file content at parse time (`enhance_with_full_file_highlight`); if that cannot run (file >1 MB, no content) they stay uncolored.
- The same pass fills `App::word_diff_ranges` (`word_diff::hunk_changed_ranges`): within each run of deletions followed directly by additions, the k-th deletion pairs with the k-th addition, and an LCS over word/whitespace/punctuation tokens yields each side's changed byte ranges of `DiffLine::content`; pairs changing more than 60% of their bytes stay unemphasized. Both renderers patch `styles::word_emphasis_style` over those ranges after the end-of-line fill style is taken and before search highlighting, so a search match still wins.
- Diff search highlighting patches `theme.search_match_bg` via `ui::text_utils::apply_search_highlight_*`.
- With `file_list_position = "right"`, `App::focus_pane_left`/`focus_pane_right` mirror the `<leader>h`/`<leader>l` walk; mouse hit-testing reads the rendered `file_list_area`/`diff_area` rects, so it needs no change.
- **TestBackend modal sizing**: 60%×40% on 120×24 is 72×9 (7 content rows). The submit confirmation modal needs 70% height, the submit-action picker 50% (footer line).

## Diff watch and reloads

- A watch result of `NoChanges` is an empty diff, distinct from an unchanged fetch (`None`). Eligible staged and unstaged targets clear via `show_emptied_review`, preserving persisted comments. Empty-target checks use `narrowed_fetch_source`.
- **Staged/unstaged rows**: in Git the target selector and inline pane always show both rows, dimmed with "(no changes)" when a side is empty (`App::worktree_status`, updated on each diff-watch tick), so rows never shift. Opening an empty side, or `:e` on a review that emptied, shows an empty review with a message (`App::show_emptied_review` leaves the session unreconciled so marks and comments survive). The cursor starts on the first row with content (`App::initial_selector_cursor`). jj and Mercurial show a row only while its side has changes.
- **Stage marks**: with `staged_markers = true`, `App::get_working_tree_diff_with_ignore` sets `DiffLine::stage` via `vcs::stage_marks` (`●`/`○` after the line number in both layouts). `App::stage_mark_side_diffs` uses the same loaders as the main diff so `.tuicrignore` and `--path` apply. The diff-watch worker uses the startup setting and includes the marks in its fingerprint because staging can change them without changing the diff text.
- `diff_watch_interval_ms` reloads leave a `DiffSource::CommitRange` pane alone; `StagedUnstagedAndCommits` (`-r -w`) keeps its range and refreshes only the two working-tree rows.
- Watch ticks on a `-r` range diff from the base resolved at startup (`RevisionReview::range`, used only while the fetched commit list matches), so `A...B` keeps its merge base. `:e` (and the editor-exit reload) additionally re-resolves `RevisionReview::spec`; a symbolic range such as `main..HEAD` picks up commits made since startup and updates `range`, `DiffSource` and the session identity, while a SHA-pinned range resolves to the same commits and is unchanged. The refreshed session is saved under its new slug before it becomes live (`App::persist_refreshed_session`); a file already there merges in additively (comments and marks), never as a base whose missing comments delete the live ones, and an in-flight diff-watch result fetched against the old range is dropped. A combined `-r -w` review is not re-resolved: `:e` refreshes only its staged/unstaged rows. The combined `-r -w` diff takes the same base through `VcsBackend::get_working_tree_with_range_diff`, so a merge in the range does not move it (`A..B` starts at `A`). A commit pick in the selector drops the review, so it and its reloads use the oldest picked commit's parent.
- Explicit `-r --file` drafts belong to the open revision review. Git supplies the committed diff, then the draft loader adds worktree files by checkout-relative path. The inline commit cache holds only the committed diff so selection changes and reloads read the current drafts.

## Persistence (`src/persistence/`, `src/review_store.rs`)

Local and PR session slug identity (`resolve_owner_repo`): `docs/FORGES.md` F12.

- Sessions live in the platform data dir's `reviews/` (`ProjectDirs`; `~/.local/share/tuicr/reviews/` on Linux); `active_sessions.json` beside `index.json` records open TUIs (pid, slug, path, last-seen); the registry replaces only the current pid's entry. PR session files and manifest buckets: FORGES.md G13.
- `ReviewStore` is the library facade; `add_comment_to_session()` is shared with `App::save_comment()` (which builds an `AddCommentRequest`).
- `update_session_in_dir` (`tuicr review add|delete|clear`) writes a local session back to the exact file it loaded (never a re-derived slug path) and indexes it by path only when it lives under `reviews/`.
- A corrupt `index.json` is moved to `index.json.corrupt` and rebuilt from `sessions/`, as is a missing `index.json` beside existing sessions (`manifest_for_update`/`read_manifest`).
- Session paths serialize through `path_codec` (non-UTF-8 Unix paths as a NUL-tagged hex string).
- Saves use a storage lock plus temp-file rename with stale sidecar lock recovery. Successful comment submits autosave with a locked atomic write that merges external comments first.
- The TUI keeps a persisted-session snapshot so polling (`review_watch_interval_ms`), `:e` and autosave merge external comment adds/edits/deletes (`tuicr review ...`) without overwriting local edits.
- The session file exists as soon as a session is active; TUI-created empty ones are deleted on exit. `tuicr review delete|clearc|clear` delete a session they empty unless `active_sessions.json` lists a live owner.
- `ReviewStore::delete_open_review` (Sessions tab `dd`) ignores only this process's own registry entry, so the review the TUI itself loaded is deletable; `App::forget_deleted_session` drops that in-memory copy, or autosave and diff reconciliation would write the deleted comments back.
- `DiffFile::content_hash` is what a reviewed mark is checked against. Hunk lines alone cannot tell apart diffs without hunks (binary, too large, rename or mode only), so those hash an identity instead (`DiffFile::compute_identity_hash`: blob ids and paths in libgit2, the raw patch text elsewhere).
- Local reloads re-run VCS diff loading and `.tuicrignore` filtering; full reloads persist file hashes and invalidated review markers without saving unrelated dirty state; strict commit subsets stay live-only; manual `:e` also reloads persisted comments before applying the diff.
- Switching local targets (`confirm_commit_selection`, `sessions_tab_select`) saves the outgoing session via `App::save_outgoing_session` in the loaders only, after the diff fetched (not on NoChanges/failed resumes), aborting on save failure; `sessions_tab_select` re-reads the selected JSON after the loader, since the row may be the open session.
- `clear_commit_pane` and `install_review_commits` move focus off a hidden commit pane.

## Clipboard and export (`src/output/markdown.rs`)

- `copy_method_order`: config `clipboard = [...]` replaces the per-environment order, with OSC 52 appended when omitted. Per-environment defaults: CLI.md "Environment variables"; on non-macOS, SSH (`SSH_TTY` or `SSH_CONNECTION`) and Rex use only OSC 52 (macOS keeps `pbcopy` first), since local tools would copy on the remote host.
- `clipboard_command` runs through `sh -c` (`cmd /C` on Windows) before all of them, in its own process group, with a fixed 5 s `CLIPBOARD_COMMAND_TIMEOUT` (the stdin write runs on a thread so a non-reading command cannot outlast it); success needs the whole text written and exit 0. On timeout the group is killed and the child reaped.
- Any failure falls back to that order and `ClipboardCopy::fallback_warning` names the failure and the method used; callers show it through `App::set_copy_status`, except the `:wq` copy offer, which quits at once and prints it to stderr after teardown (`App::pending_exit_warning`).
- `:clip`/`:export` → `export_to_clipboard()` (stdout with `--stdout`). `[export] code_context` blocks come from the loaded hunks (`App::export_diff()`), never fetched.
