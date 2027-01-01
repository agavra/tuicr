# Changelog

All notable changes to this project will be documented in this file.

## [0.32.0] - 2027-01-01

### Bug Fixes

- **nix:** Add aws-lc to buildInputs for aws-lc-sys 0.48 (#1068)
- **review:** Display expander button even when its adjacent hunk is collapsed (#1071)
- **path:** Normalize dot-prefixed pathspecs (#1077)
- **diff:** Accept blank context lines without space prefix (#1078)
- **stdin:** Preserve no-prefix paths starting with diff prefix letters (#1079)
- **review:** Save reviewed marks as they are made (#1081)
- **sessions:** Drop locked comments when deleting the open review (#1085)
- **selector:** Show checkout VCS on Local tab in PR mode (#1094)
- **search:** Match remote comment search against forge badge (#1095)
- **export:** Name the PR's forge in default remote-comments header (#1096)
- **single-file:** Defer startup scroll until viewport is measured (#1087) (#1088)
- **review:** Keep whole-review marks across narrowed reloads (#1028) (#1104)
- **pr:** Refresh read-only state on same-head reload (#1091) (#1105)
- **all-files:** Honor repository-root ignore rules from a subdirectory (#1106)
- **diff:** Handle zero-count hunk sides in gap math (#1109)
- **github:** Preserve stderr for non-permission HTTP 403 on review submit (#1119)
- Harden persistence locks/registry, slug parsing, CLI validation, and input/update bugs (#1145)
- **vcs,syntax,theme:** Fix jj 0.48 timestamps, git glob/textconv, hg encoding, stdin paths, cyclic grammars, and themes (#1146)
- **app:** Fix PR editor/submit range guards, watch/gap state, mouse hscroll, subdir attributes, and picker paths (#1149)
- **forge:** Fix GitLab diff anchoring, GitHub/Azure/Gitea pagination & parsers, Gerrit refs, and PR retarget race (#1147)
- **ui:** Fix modal/selector/layout bugs, honest non-pending draft wording, and deduplicate help_popup (-570 lines) (#1148)
- **ui:** Fix unified comment bg, SBS commit-message search/hscroll/selection, and comment bar layout (#1151)

### Documentation

- Add multi-SCM/forge core-isolation invariant (#1) to AGENTS.md (#1093)

### Features

- **pr:** Open the PR in the browser and bind keys to copy its URL (#1074)
- **cli:** Export the bundled tuicr skill to a directory (#1080)
- **forge:** Support Forgejo/Codeberg through the Gitea backend (#1083)
- **diff:** Add viewport jump actions and bind H/L (#1082) (#1086)
- **submit:** Allow a comment review on a merged or closed PR (#1091)
- **input:** Fuzzy-find files in <leader>p file picker (#1089)
- **config:** Add remote key as the default for --remote (#1113)
- **layout:** Support file_list_position = "top" (#1125)
- **config:** Add complete_file_on_hunks option (#1120)
- **github:** Rebuild the PR diff when it exceeds 300 files (#636)

### Performance

- **diff:** Key line-count cache by rev+path, memoize failures, and fetch PR line counts off UI thread (#1130)
- **persistence:** Index session discovery, empty-prune, and display-slug metadata in manifest (#1132)
- **render:** Cap per-line syntax highlight, window long lines, and preallocate frame lines (#1133)
- **theme:** Recolor ordinary diff hunks on demand (#1137)
- **tree:** Reconcile collapsed directories on reload in a single ancestor pass (#1134)
- **ui:** Avoid hover mouse tracking and skip redraws on MouseEventKind::Moved (#1128)
- **word_diff:** Trim common prefix/suffix and bound token budget for large lines (#1139)
- **syntax:** Stop container-grammar highlighting after the last hunk line (#1136)
- **file:** Read --all-files / --file directories once in bounded parallel (#1135)
- **ui:** Index remote PR review threads by anchor in diff renderers (#1138)
- **clipboard:** Run interactive clipboard helpers off the UI thread (#1140)
- **review:** Cache hunk review keys and skip key hashing when empty (#1129)
- **nav:** Index file offsets and hunk rows for O(1)/O(log N) cursor navigation (#1131)
- **export:** Index diff files and hunk line numbers for O(log N) code-context export (#1141)

### Refactor

- **forge:** Move backend factory and PR-target parsing into src/forge (#1097)
- **vcs:** Move calculate_gap and gitattributes detection under src/vcs (#1098)
- **vcs:** Replace VcsType branches in core with WorkingCopyModel (#1100)
- **forge:** Add ForgeKind capabilities and runner-free canonical lookup (#1099)
- **vcs:** Route -r --file drafts through VcsBackend (#1101)
- **vcs:** Route --all-files through VcsBackend (#1102)

### Testing

- **e2e:** Remove races in PR search load-more and fake clipboard scenarios (#1142)
- Isolate unit and integration tests from live forges and host paths (#1143)
- **e2e:** Fix harness crash/quarantine/demo bugs, unfailable scenarios, and helper duplication (#1144)
- **ci:** Purge redundant tests, fix E2E flakes, and parallelize CI (#1150)

### Ci

- **e2e:** Run full suite on Linux and a 30-scenario random sample on macOS (#1122)
- **e2e:** Parallelize e2e/run.py across up to 4 workers with locked fixture cache (#1123)
## [0.31.0] - 2026-12-12

### Bug Fixes

- **sbs:** Allow suggestions across a deletion run (#986)
- **skills:** Create wrapper temp files in $TMPDIR (#1002)
- **input:** Request modifyOtherKeys when the kitty probe fails (#985)
- **skills:** Quote the target directory in the tmux pane command (#1001)
- **diff:** Keep a revision range's base for `-r` with `-w` (#1003)
- **pr:** Wrap tokens wider than the PR info panel (#1013)
- **diff:** Keep g on the current file in single-file view (#1015)
- **ui:** Align the Local branch indicator by display width (#1017)
- **export:** Include unresolved PR threads on stdout write-quit (#1018)
- **github:** Read the PR diff from a local checkout before calling gh (#1016)
- **comment:** Make Vim Ctrl-W deletion undoable (#1014)
- **pr:** Keep unchanged folders collapsed when reloading a PR (#1037)
- **review:** Report already-deleted sessions when rm or prune fails (#1044)
- **persistence:** Keep active session markers fresh while the TUI is open (#1043)
- **skills:** Launch the Rex wrapper without REX_SESSION (#1047)
- **clipboard:** Detect Rex panes by REX_BLOCK (#1054)
- **comment:** Save the session when a comment is deleted (#1052)
- **pr:** Leave out what a base merge brought in from a commit range diff (#1026)
- **git:** Split a typechange raw record into its deletion and addition (#1060)
- **jj:** Identify commits by change id so comments survive amends (#1059)
- **ui,theme:** Fix SBS caret/row-height bugs and mixed-case local theme loading (#1062)
- **nav,input:** Map tree index on cursor sync, clear pending keys on mouse, keep TUI open on export-quit error (#1063)
- **git,test:** Force diff.submodule=short in raw git diff and isolate empty_revision_startup test (#1064)
- **persistence,review:** Preserve locked comments on clear, follow symlinks, recover stale PR manifest, reject ambiguous review targets (#1065)
- **export,docs:** Fall through on TerminalRelay error, write OSC52 to tty, mark Left remote threads, and fix stale docs (#1066)

### Features

- **diff:** Mark staged and unstaged lines in the gutter (#883)
- **cli:** Review untracked files alongside Git revisions (#998)
- **layout:** Size the file list to its content, capped at 20% (#770)
- **config:** Add copy_on_quit to control the clipboard step of :wq/:x/ZZ (#827)
- **input:** Support half and full page motions in visual mode (#1008)
- **command:** Add :clipq to copy the review and quit without saving (#1006)
- **diff:** Read piped diffs from stdin so tuicr works as git pager.diff (#831)
- **local:** Refresh symbolic revision ranges on :reload (#1010)
- **comments:** Start a comment when text is pasted outside an input (#812)
- **pr:** Add :ready and :draft commands (#1005)
- **local:** Reopen a revision review by its -r expression (#1039)
- **config:** Add advance_on_reviewed to move on after r and R (#1023)
- **config:** Bind keys to actions under [keys.<context>] (#1038)
- **comment:** Add readline editing keys to the comment box (#1040)
- **export:** Add exclude_types to leave comment types out of the export (#1053)
- **editor:** Support `{file}`/`{line}` placeholders and leading `~/` expansion (#1050)
- **gitlab:** Make the MR diff page size configurable (#1056)
- **ui:** Report the resume command over OSC 7577 (#1058)
- **ui:** Read help and status hint keys from the keymap (#1055)

### Miscellaneous

- Remove redundant .github/copilot-instructions.md (#1034)
- **nix,ci:** Modernize flake, update tool pins, and upgrade Nix CI (#1033)
- **ci:** Move e2e Linux runner to ubuntu-latest (Ubuntu 26.04) (#1061)

### Refactor

- **input:** Register named actions and dispatch counts in one place (#1009)
- **input:** Resolve : commands and prefix keys to registered actions (#1022)
- **input:** Resolve keys through a context keymap (#1025)

### Testing

- **input:** Pin the action of every default key and the routing around it (#1004)
- **input:** Reset the reviews dir when a default-keys test ends (#1012)
- **e2e:** Fix race conditions in stdout_write_quit_pr_threads and summary_jump (#1036)
## [0.30.0] - 2026-11-23

### Bug Fixes

- **editor:** Ignore shift-tab before forwarding to edtui (#853)
- **gitlab:** Map a glab ssh_host remote back to its configured host (#866)
- **diff:** Keep a revision range's base on reload (#889)
- **tree:** Keep a PR review at the top when hiding reviewed files (#944)
- **hg:** Resolve revision ranges oldest-first, and quote the user's revset in errors (#942)
- **ui:** Let pull request titles use the full terminal width (#943)
- **terminal:** Send each --stdout frame to /dev/tty in one write (#949)
- **comment:** Make Ctrl-W delete the previous word in vim insert mode (#951)
- **sessions:** Let the Sessions tab delete the review this tuicr has open (#865) (#948)
- **git:** Align review hunks with code blocks (#950)
- **forge:** Verify Gerrit and Azure DevOps TLS against the OS trust store (#947)
- **commits:** Honour show_commits = false for every multi-commit review (#968)
- **cli:** Name every supported forge in help text (#969)
- **commits:** Return focus to the diff on Esc in the commit selector (#967)
- **update:** Match the Homebrew formula and refuse pacman/Home Manager installs (#966)
- **forge:** Avoid lazy promisor fetches when probing local objects (#963)
- **sbs:** Keep visual selection on its anchored side (#984)
- **app:** Target selector Esc, :set generated cursor clamp, worktree cache, and filter navigation (#989)
- **ui,config,persistence:** Grapheme-safe word diff, blank clipboard_command, and teardown fixes (#990)
- **vcs,process:** Symlink guards, hg merge-parent ranges, sparse untracked files, and subprocess stdin (#991)
- **forge,docs:** Azure commit order/pagination, SSH-over-443 host normalization, and stale docs (#992)

### Documentation

- Fix stale and wrong docs found in an audit against source (#964)
- **readme:** Rewrite the README for first-time visitors (#965)
- **agents:** Ask for a red e2e run before the change (#970)
- **agents:** Compress AGENTS.md, move subsystem notes to docs/INTERNALS.md (#971)
- **readme:** Broaden the tagline beyond AI-generated diffs (#973)

### Features

- **export:** Add :file to write the review to a file (#890)
- **pr:** Configurable GitHub search for the review-requested PR list (#854)
- **cli:** Review the current branch's PR when tuicr pr has no target (#928)
- **config:** Add include_untracked option for local diffs (#946)
- **init:** Add an opt-in minimal UI mode for diff-focused reviews (#787)
- **clipboard:** Add clipboard_command to copy through your own command (#895)
- **ui:** Show the selected comment's position in the navigator title (#955)
- **forge:** Add comment_type_format for the submitted type prefix (#945)
- **gerrit:** Delete your own draft comments with dd (#957)
- **nav:** Add hunk_jump_align for hunk and file jumps (#956)
- **export:** Add opt-in code context under line comments (#873)
- **generated:** Collapse generated files by default (#874)
- **selector:** Always show staged and unstaged rows for git repos (#872)
- **ui:** Emphasize the changed words of modified lines (#860)

### Performance

- **vcs:** Detect ordinary Git repositories without launching git (#987)

### Testing

- **git:** Pass include_untracked in the hunk-alignment test helper (#961)
- **e2e:** Stop listing scenarios in COVERAGE.md (#960)
- **e2e:** Make the harness fail instead of passing vacuously (#972)
- **e2e:** Make forge scenarios and fakes assert what they claim (#974)
- **e2e:** Make PR scenarios assert what they claim (#975)
- **e2e:** Make local scenarios assert what they claim (#976)
- **e2e:** Make cli and export scenarios assert what they claim (#977)
- **e2e:** Make comments, diff and review scenarios assert what they claim (#978)
- **e2e:** Make tree, input, ui, help, theme and syntax scenarios assert what they claim (#979)
- **e2e:** Read the whole CONNECT head in the smoke scenario's proxy (#980)
- **e2e:** Start far fewer processes per run (#981)
- **vcs,forge,core:** Tighten vacuous assertions, env isolation, and concurrency checks (#994)
- **app,ui:** Fix vacuous assertions, fake test harnesses, and flaky waits (#993)

### Ci

- **e2e:** Cache jj on Linux and skip fat LTO for the e2e build (#988)
## [0.29.0] - 2026-11-14

### Bug Fixes

- **ui:** Match the single-file hints to what j/k actually do (#811)
- Preserve working-tree review for empty ranges (#804)
- Allow deleting local comments from summary (#813)
- **gerrit:** Show your drafts after submitting a review as Draft (#825)
- **ui:** Show remote comments on lines outside the diff hunks (#828)
- **ui:** Keep cycled commits visible in the inline selector (#835)
- **clipboard:** Prefer OSC 52 in Rex sessions (#837)
- **git:** Detect renames in libgit2 reviews (#838)
- **comments:** Show tabs in suggestions and comments (#839)
- **skills:** Wait for a running tuicr instead of exiting 0 (#840)
- **skills:** Read Rex block ref from JSON and document :q to quit (#829)
- **git:** Resolve worktree for separate git dirs (#819)
- **ui:** Do not leave a blank row when a wrapped word does not fit after the indent (#820)
- **bitbucket:** Recognize ssh.bitbucket.org remotes (#847)
- **gitlab:** Paginate merge request picker beyond API limit (#864)
- **ui:** Draw the change bar on the row's background (#861)
- **gitlab:** Strip a relative-URL install's subfolder from API project ids (#862)
- **pr:** Tidy and harden commit messages on pull requests (#848 follow-up) (#867)
- **pr:** Keep the cumulative PR diff cache fresh and submit what is displayed (#868)
- **cli:** Re-check option conflicts after merging subcommand flags (#869)
- **git:** Reload the index in the libgit2 backend and fix EOF/binary/symlink handling (#870)
- **hg:** Pair Mercurial file metadata with its patch by path (#875)
- **forge:** Read submitted drafts back on Gitea and GitLab (#876)
- **forge:** Encode file paths in forge content requests and keep Unix backslashes (#878)
- **pr:** Drop late reload, range and submit results that belong to another PR (#879)
- **editor:** Keep PR snapshots in a private directory keyed by the full head (#880)
- **ui:** Drop stale file-list hit areas and map partly visible wrapped lines (#881)
- **input:** Keep visual selections in one file and guard comment edits and gap jumps (#885)
- **gerrit:** Take thread resolution from the latest reply and fix root-revision and detail fetches (#884)
- **ui:** Show old-side comments on side-by-side context rows (#887)
- **slug:** Parse forge: paths faithfully and strip .git before the empty check (#886)
- **ui:** Scroll and fill by display width in the diff and file tree (#888)
- **gitlab:** Mark outdated discussions and keep replied general comments (#891)
- **bitbucket:** Keep file-level comments and replies to deleted roots (#892)
- **pr:** Reject a PR open when the head moved between metadata and diff requests (#893)
- **app:** Reset the commit pane when switching local targets and on session resume (#896)
- **forge:** Parse Azure/Gerrit PR URLs with query strings, fragments and path prefixes (#897)
- **git:** Harden the git CLI diff adapter (color config, merge conflicts, unborn HEAD, untracked symlinks) (#899)
- **input:** Route keys to the open file-tree prompt and paste only where text is accepted (#900)
- **forge:** Keep receipts for comments that posted before a submit failed (#898)
- **submit:** Accept old-side context lines in range comments and share the type-label resolver (#902)
- **gitea:** Take commit-range paths from git, not patch headers (#903)
- **ui:** Clamp help scroll after a resize (#905)
- **ui:** Measure comment input, titles, filters and branch chips by display width (#906)
- **syntax:** Color container grammars for --file reviews and skip malformed user grammars (#907)
- **selector:** Keep loaded PR rows when load-more fails (#908)
- **ui:** Lay out the PR info panel at the real width and cache its rows (#904)
- **update:** Detect Cargo installs behind symlinked homes and send a tuicr User-Agent (#909)
- **theme:** Preview and apply themes fully, including transparent backgrounds (#901)
- **app:** Keep reviewed marks when narrowing commits and merge external hunk marks (#912)
- **ui:** Scroll the submit resolver so the selected row and footer stay visible (#911)
- **forge:** Resolve SSH aliases before host matching and route GitLab subgroup targets (#910)
- **export:** Escape remote comment bodies and replies (#913)
- **app:** Restore the local VCS after leaving PR mode (#916)
- **github:** Pass repository coordinates to gh api as strings (#915)
- **gitea:** Keep the decisive review vote and fetch PR details once (#914)
- **forge:** Fetch every page of commits, threads and PR lists (#917)
- **azure:** Anchor inline comments to the reviewed iteration (#918)
- **config:** Default wrap to false, as documented (#924)
- **persistence:** Include the forge host in PR session identity, with a safe migration (#925)
- **persistence:** Write session edits back to the referenced file and recover a corrupt manifest (#930)
- **app:** Never discard a session with agent-added comments on quit, and make ZZ fail like :wq (#932)

### Documentation

- **agents:** Compress AGENTS.md (#877)
- Require e2e scenarios for user-visible changes (#926)

### Features

- **skills:** Add a Rex wrapper for launching tuicr (#821)
- **azure:** Support self-hosted Azure DevOps Server / TFS (#796)
- **comments:** Prefill suggestions from visual code selections (#793)
- **editor:** Open fresh and flow at the cursor line (#836)
- **syntax:** Load user grammars from the config syntaxes directory (#792)
- **bitbucket:** Support request-changes and draft submits (#849)
- **commits:** Enter in the inline commit selector selects only that commit (#851)
- **pr:** Show the last commit time on GitHub pull request rows (#858)
- **pr:** Collapse the PR description with r (#857)
- **ui:** Add a <leader>p file picker popup (#859)
- **pr:** Add a GitHub scope for PRs requesting you by name (#855)
- **ui:** Add file_list_position config to show the file list on the right (#856)

### Miscellaneous

- Remove dead code and duplicated forge range-diff helpers (#921)

### Performance

- **pr:** Skip the fork-parent lookup when the target names its repository (#843)
- **pr:** Read every changed file's line count in one batch on open (#844)

### README

- Add Home Manager install and config examples (#863)

### Refactor

- **forge:** Share remote URL, SSH and detail helpers across backends (#920)
- **ui:** Share the review-comments section and EOF culling between renderers (#919)
- **ui:** Share the file preamble, inter-hunk gap and EOF-gap blocks between renderers (#922)

### Testing

- **e2e:** Add a tmux-driven end-to-end suite with fake forges (#923)
- **e2e:** Plain fixture names; Windows-safe special-path fixtures with a name guard (#927)
- **e2e:** Python driver beside the bash library, with a ported self-test (#933)
- **e2e:** Port the diff tree input theme ui help syntax scenarios to Python (#934)
- **e2e:** Port the cli export scenarios to Python (#937)
- **e2e:** Port the pr gitlab gitea bitbucket gerrit azure scenarios to Python (#938)
- **e2e:** Ruff check/format and ty check for the Python e2e code, with type annotations (#935)
- **e2e:** Remove the bash scenario library; Python only (#939)

### Build

- Enable fat LTO, codegen-units=1 and strip for release builds (#929)

### Diff

- Show commit messages on pull requests (#848)

### E2e

- Port the local, review and comments scenarios to Python (#936)
## [0.28.0] - 2026-10-26

### Bug Fixes

- **search:** Use regexes for diff search (#752)
- **comments:** Support vertical cursor movement (#744)
- Resolve nested GitLab group owners as the full namespace (#656)
- Keep the comment input on screen at EOF when lines wrap (#605)
- **forge:** Resolve PR diff bases to the merge base (#756)
- **watch:** Keep a -r range in the commit pane on watch ticks (#757)
- **ignore:** Honor nested .gitignore files like git does (#763)
- **cli:** Keep an emptied session that a running tuicr has open (#773)
- **pr:** Carry the review forward when a PR is reopened at a new head (#762)
- **ignore:** Don't follow a symlinked .gitignore, as git doesn't (#774)
- **terminal:** Bound the keyboard enhancement probe so startup cannot hang (#779)
- **gitlab:** Accept null MR description (#789)
- **theme:** Keep local themes usable with linked or missing syntax themes (#768)
- **ui:** Map selection and wrapping by display cells, not chars (#776)
- **file:** Isolate single-file review sessions (#775)
- **azure:** Cap error details by characters so non-ASCII bodies don't panic (#805)
- **ui:** Stop j/k at the file's edges when the terminal can't report key releases (#800)
- **jj:** Diff merge commits with a revset range instead of <id>- (#807)

### Features

- **cli:** Open at a source line with --line (#755)
- **ui:** Toggle relative line numbers with <leader>n (#747)
- **selector:** Delete and unhide saved reviews from the Sessions tab (#679)
- **ui:** Show the cursor line's own number with relative numbering (#780)
- **config:** Add mouse_scroll_lines to set lines per wheel tick (#798)
- Add an independent selection marker theme color (#777)
- **ui:** Add Ctrl-l to clear and redraw the whole screen (#806)

### Performance

- Syntax highlight diff lines as they scroll into view (#712)
- **github:** Fetch independent PR data concurrently on open (#797)

### Comments

- Ask about the comment the annotation points at (#758)

### Ui

- Align wrapped diff content after the gutter (#760)
## [0.27.0] - 2026-09-23

### Bug Fixes

- **editor:** Open the PR revision with 'e', not the worktree copy (#627)
- Address self-review findings (#729)
- **forge:** Detect remotes in reftable and SHA-256 checkouts (#725)
- **diff:** Show the commit message for a commit picked from the list (#727)
- **editor:** Re-attach editor stdio to /dev/tty in --stdout mode (#740)
- **navigation:** Target rendered hunk headers (#737)
- **comments:** Copy all remote comment types at cursor (#733)

### Documentation

- Reserve README config entries for critical options (#731)

### Features

- **config:** Add pr_comments_visibility option (#730)
- Add runtime theme picker with :theme command (#732)

### Performance

- **syntax:** Cap Oniguruma's backtracking budget (#726)

### Skill

- Put the tmux review pane where its caller is (#736)
## [0.26.0] - 2026-09-15

### Bug Fixes

- **forge:** Use the comment type label in the submit prefix (#611)
- Avoid keyboard probe for piped stdin (#678)
- **cli:** Warn when review add --type is not a configured type (#682)
- Stage deleted files with libgit2 (#684)
- **forge:** Return GitLab MR commits oldest-first (#691)
- Scroll side-by-side diffs horizontally (#693)
- **input:** Type AltGr characters in the command, search and filter prompts (#694)
- **cli:** Include comment author in review output (#690)
- Persist reload reconciliation (#704)
- **git:** Support SHA-256 repositories via CLI backend (#716)

### Documentation

- **skill:** Guide agents through seeding comments correctly (#680)
- Add a CLI reference and correct stale forge claims (#705)
- **skill:** Correct review comment author guidance (#706)

### Features

- **export:** Add export.session_header to drop the session slug (#676)
- **config:** Add editor key to override $EDITOR for e/:edit (#677)
- **forge:** Add Gitea pull request review support (#652)
- **gerrit:** Add Gerrit Code Review as a supported forge (#692)
- Add opt-in compact folders to the file tree (#698)
- **pr:** Add named remote selection (#715)

### Diff

- Drop the frame and fold the header when the diff is the sole pane (#666)

### Skill

- Put the zellij review pane where its caller is (#687)
## [0.25.0] - 2026-09-02

### Bug Fixes

- **ui:** Render a visible stand-in for whitespace leader keys in help (#646)
- Address self-review findings (#651)
- Update naersk lock for static.crates.io crate downloads (#661)
- Resolve Azure DevOps remote owners as org/project (#654)
- Apply .tuicrignore before parsing PR diffs (#668)
- **pr:** Render Markdown in description panel (#671)
- **gitlab:** Open merge requests through API (#665)

### Features

- **config:** Add confirm_quit to gate the bare q quit (#630)
- **selector:** Add a Sessions tab to resume saved reviews (#669)
- **help:** Pan the help popup with h/l (#673)

### Side-by-side

- Pick the comment side with the leader panel walk (#634)
## [0.24.0] - 2026-08-25

### Bug Fixes

- **tui:** Resume from an editor without querying the cursor (#648)
- Detect self-hosted GitLab before resolving SSH host (#631)

### Documentation

- Add pacman installation (#635)

### Comment_panel

- Adapt newline hint to terminal (#641)

### Vcs/jj

- Use as_chunks to parse diff metadata (#642)
## [0.23.1] - 2026-08-20

### Performance

- **comments:** Parse comment markdown with pulldown-cmark (#628)
- **comments:** Cull comment boxes outside the viewport (#600)
## [0.23.0] - 2026-08-18

### Bug Fixes

- **vcs:** Quote file paths passed to jj and hg (#619)
- Resolve the local clone for PRs opened after the first (#593)
- **jj:** Remove Git staging concepts from local selector (#612)
- **release:** Dynamically link GNU Linux binaries (#620)
- **diff:** Keep hunk lines whose content starts with --- or +++ (#534)
- **test:** Assert the real 50ms first-poll drain timeout (#621)

### Documentation

- Mark Hunk as a standalone binary (#614)

### Features

- Add a summary command (#582)

### Performance

- **tui:** Coalesce queued input events into one repaint (#617)

### Refactor

- **diff:** Use structured file metadata (#622)
## [0.22.0] - 2026-08-13

### Bug Fixes

- Reindex recovered PR sessions (#561)
- Prevent cursor-overflow panic on PR reload that shrinks the diff (#574)
- Keep the TUI on screen when opening a windowed editor (#581)
- Open Helix at the selected line (#590)
- Run Herdr pane payload under bash so non-bash shells work (#594)
- Keep a zz centering when opening a comment near EOF (#595)
- **gitlab:** Submit multi-line range comments without schema errors (#598)
- **release:** Build static musl binaries for Linux artifacts (#537)

### Features

- Copy open PR URL (#546)
- **ui:** Copy the comment at the cursor with Y (#570)
- **search:** Highlight search matches in the diff (#571)
- Add diff_watch_interval + fix some bugs (#566)
- **skills:** Add a cmux wrapper for launching tuicr (#589)

### Performance

- **git:** Speed up CLI backend startup (#568)
## [0.21.0] - 2026-08-05

### Bug Fixes

- **tree:** Keep a directory's files together when a sibling shares its prefix (#528)
- Label remote comments by forge (#530)
- **ui:** Give the reviewed banner an annotation slot in single-file view (#535)
- Deduplicate remote review threads (#550)
- Cover Bitbucket variant in forge_badge_label (#564)

### Documentation

- Use official homebrew-core formula (#522) (#541)
- Document remaining config keys (#527)

### Features

- **ui:** Always show the commit under review in the header (#529)
- **ui:** Filter the file tree by include/exclude regex (#497)
- **forge:** Add Bitbucket backend (#533)
## [0.20.0] - 2026-08-02

### Bug Fixes

- Users can set diff.mnemonicPrefix = true in their git config which breaks diff parsing, override this setting in tuicr (#470)
- Update README and docs with GitLab Support (#393) (#485)
- **ui:** Make scroll and cursor jumps wrap-aware (#477)
- Status messages don't show on commit selection screen (#101) (#490)
- Keep tree selection when collapsing directories (#492)
- Keep Escape from hiding file panel (#493)
- **jj:** Remove ANSI escape sequences by disabling revision ids coloring (#510)
- Option for relative line numbers in the diff gutter (#509) (#517)
- Jj worktree support (#328) (#531)

### Features

- Add search to help popup (#474)
- Add installation-aware updates and rollbacks (#473)
- **export:** Make the review export preamble configurable (#496)
- **skill:** Add Herdr launcher support (#502)
- Show github PR description & top-level comments (#495)

### Ci

- Remove flaky "Update command" job (#539)

### Diff

- Render commit message as prose, not a diff (#471)
## [0.19.1] - 2026-07-13

### Bug Fixes

- Route PR inline commit-range reload through the forge backend (#462) (#464)
## [0.19.0] - 2026-07-09

### Bug Fixes

- **forge:** Show expand row after last hunk in PR review (#426)
- **keybinds:** Missing common readline motions (alt-f/b) (#429)
- Fixed session detection on Linux (#435)
- **pr:** Preserve reviewed markers on refresh (#437)
- **comments:** Associate comments with their commit when reviewing per-commit (#442)
- **ui:** Make word wrap work in side-by-side diff view (#450)

### Features

- **comment:** Opt-in vim modal editing in the review comment box (#430)
- **comment:** Alt+Enter accepts and Alt+Esc discards in the vim comment box (#440)
- **ui:** Detect light/dark theme from terminal background (#448)

### Performance

- **main:** Only redraw when state changed (#428)

### Refactor

- **app:** Split app.rs into focused submodules (#456)
## [0.18.0] - 2026-06-20

### Bug Fixes

- Map SSH-over-443 transport hosts back to api host (#412)
- **clipboard:** Copy to system clipboard inside tmux on macOS (#413)
- **markdown:** Indent multiline comments (#417)

### Documentation

- Document GitLab merge request support (#419)

### Features

- **cli:** Add 'mr' as an alias for the 'pr' subcommand (#416)
- Tab cycle through comments, comment auto-follow, cursor decoration-skip (#385)
- **gitlab:** Support request-changes reviews on merge requests (#421)
- **gitlab:** Support draft reviews on merge requests (#422)
- Default to cursor commit when no range selected (#424)

### Review

- Attribute commit-message comments to their commit (#414)
## [0.17.1] - 2026-06-02

### Bug Fixes

- Make `tuicr review --repo` a repo selector that finds PR sessions (#399) (#400)
- **ui:** Align diff row backgrounds with word-wrapped text (#401)
## [0.17.0] - 2026-06-02

### Bug Fixes

- **ui:** Preserve wrapped revision headers (#387)
- **gitlab:** Use full URL in --repo flag for non-default hosts (#392)
- **git:** Preserve revision diff endpoints (#395)

### Features

- **vcs:** Add whitespace-ignore diffs (#376)
- (cosmetic) delta-style box separator between files in multi-file view (#379)
- Tab unhides the file list, Esc hides it (#373)
- Gutter-aligned word wrap with continuation marker (#382)
- **commands:** Add command prompt completion (#386)
- Open focused file in editor (#377)
- **theme:** Bundle higher-contrast syntax for tokyo-night-day (#389)
- Allow :q to quit when only files are marked reviewed (#397)

### Refactor

- **commands:** Add command registry (#375)
## [0.16.1] - 2026-05-26

### Bug Fixes

- **vcs:** Detect reftable repos and fall back to CLI backend (#366)
- Use macos-15-intel runner for x86_64-apple-darwin builds (#362)
- Clipboard copy silently drops content on Linux (#372)
- Replace deprecated flake output attributes (#374)
- Include HEAD SHA in live diff source slugs (#378) (#380)

### Features

- Deterministic slug-addressed sessions for agent discovery (#339)
- **forge:** Resolve canonical (fork-parent) repo for PR ops (#347)
- Route mouse horizontal scroll directly to the diff viewport (#367)
- Clicking anywhere on a panel sets focus (#371)

### Performance

- **startup:** Verify change status via cheap path probe (#346)
- **ui:** Skip span allocation for off-screen diff lines (#365)

### Refactor

- **cli:** Migrate argument parsing to clap (#349)
## [0.16.0] - 2026-05-21

### Bug Fixes

- **forge:** Clear submitted comments from local session on success (#332)
- **forge:** Count remote-thread rows in file_render_height (#336)

### Features

- **forge:** Remove the "Reviewed with tuicr" review-body footer (#334)
- **theme:** Add tokyo-night-day light theme (#340)
- Add single-file view with file-walking navigation (#342)
## [0.15.0] - 2026-05-19

### Bug Fixes

- **config:** Honour `wrap = false` (#323)
- **vcs:** Open worktrees from bare clones, and don't crash on unborn HEAD (#325)
- Pre-wrap comment box content to prevent border overflow (#318)

### Documentation

- Remove docs/decisions directory

### Features

- Add no_update_check config option (#319)
- Allow --file to accept a directory for codebase review (#321)
- Add --all-files for whole-repo annotation (#324)

### Performance

- **ui:** Bracket each frame in synchronized output (DEC 2026) (#322)

### Demo

- Automate README gif recording with bash + claude bookends (#316)
- Nested fixture tree + cleaner claude tail (#317)
## [0.14.1] - 2026-05-16

### Ui

- Make it more beauitful (#314)
## [0.14.0] - 2026-05-16

### Documentation

- Add CodeRabbit sponsor section to README (#309)

### Forge

- Review target selector UX (PR 2 of forge v1) (#292)
- PR diff mode + remote context expansion
- Existing remote GitHub comments, read-only (PR 4 of forge v1) (#295)
- Per-commit selector in PR review mode (PR 4.5) (#296)
- Submit preflight + resolver + payload (PR 5 of forge v1) (#297)
- GitHub review creation + locking (PR 6 of forge v1) (#298)
- Resolve SSH host aliases for GitHub remotes (#303)

### Input

- Route bracketed paste to text-input modes
- Add :<n> and :o<n> jump-to-line commands (#305)

### Ui

- Split app_layout.rs by feature (PR 2.5) (#293)
- Revamp diff frame chrome and comment-box presentation
## [0.13.0] - 2026-05-13

### Bug Fixes

- **syntax:** Full-file context for container-grammar diffs (vue, svelte, astro, mdx) (#273)

### Features

- **theme:** Add tokyo-night-storm theme (#272)
- **theme:** Add ayu-mirage color scheme (#276)

### Performance

- **syntax:** Parallelize full-file highlighting across files (#280)
## [0.12.0] - 2026-05-08

### Bug Fixes

- **ui:** Cursor-line highlight covers +/- code in unified diff (#267)

### Features

- Add command :clearc to clear comments without clearing reviewed files marks (#258)
- Stage file (#259)
- **input:** Support Alt+Backspace to delete previous word (#260)
- **mouse:** Wheel + clicks behind opt-in 'mouse = true' (closes #140) (#261)
- **mouse:** Drag-to-select with cell-precise copy and visual range comments (#262)
- **theme:** Github-light, github-dark, and --transparent (#264)
- **mouse:** Click on expand/hidden markers to toggle them (#263)
- **mouse:** Wheel + click on commit list (full-screen and inline) (#266)
- **ui:** Auto-clear status messages after a TTL (#268)
- **mouse:** On by default (#270)
- **theme:** Default to transparent panel background (#269)

### Miscellaneous

- **help:** Shorten --transparent description (#265)
## [0.11.0] - 2026-05-04

### Bug Fixes

- Reset cursor to overview in sort_files_by_directory, not just new() (#246)
- Hitting esc on commit selection shows empty diff (#249)

### Features

- Display diff stats (+insertions -deletions) in diff panel title (#245)
- Unset reviewed if file has changed, fixes #191 (#250)
## [0.10.0] - 2026-04-10

### Bug Fixes

- Auto-scroll viewport to keep comment input box visible (#235)
- Align side-by-side diff separator by stripping trailing \n from highlighted spans (#238)
- GoToBottom (Shift+G) moves to last line, not top of last file (#240)
- GoToBottom (Shift+G) positions last line at bottom of viewport, not top

### Features

- Add Solarized Light and Solarized Dark themes (#224)
- Add ZZ (export+quit) and ZQ (quit) vim keybindings (#225)
- Add --path flag to filter diff to a specific file or directory (#227)
- **ignore:** Also read .gitignore when filtering diff files (#231)
- **ui:** Show current file path in diff panel header (#234)
- Update clear comments so that it resets reviewed status too, closes #228 (#237)
- Incremental gap expansion with 20-line default, Shift+Enter for full expand (#239)
- Directional gap expansion with ↓/↑/↕ arrows
- **export:** Filter comment type legend to used types and add export_legend config (#242)
## [0.9.0] - 2026-03-24

### Bug Fixes

- Append newline to lines passed to syntect parser for correct scope matching (#202)
- **diff-parser:** Handle empty files and mode-only changes in git-style diffs (#215)
- **input:** Support Shift+Tab reverse cycling (#213)

### Documentation

- Add {N}G jump-to-line shortcut to README and AGENTS.md (#216)

### Features

- **skill:** Improve skill integration with other agents (#201)
- **config:** Customizable comment types with labels, colors and definitions (#211)
- Add --version flag (#212)
- **config:** Add show_file_list, diff_view, and wrap config options (#218)
- Add Nord theme (#219)
- Add staged and unstaged review options (#183)
## [0.8.0] - 2026-03-11

### Bug Fixes

- **ui:** Make diff row backgrounds consistent to eol (#180)
- **diff:** Normalize tabs across parsers and add coverage (#179)
- **ui:** Shift focus to diff when file list is collapsed (#185)
- Remove nix result symlink that breaks cargo publish

### Features

- **theme:** Add gruvbox-dark, gruvbox-light themes (#181)
- Show commit message as reviewable entry for single-commit reviews (#182)
- Add {N}G shortcut to jump to source line in diff view (#193)
- **theme:** Add ayu-light and onedark themes (#195)
- **theme:** Add appearance mode and split dark/light config variants (#196)
- **comments:** Add review-level comments across review scope (#197)
## [0.7.2] - 2026-02-12

### Bug Fixes

- Skip large untracked files to prevent startup hang (#177)
- Prefer OSC 52 clipboard in Zellij sessions (#176)
## [0.7.0] - 2026-02-10

### Bug Fixes

- **diff:** Expand collapsed lines in side-by-side mode (#156)
- **config:** Ignore unknown keys while preserving known settings (#166)

### Features

- **syntax:** Add syntax highlighting for diffs (#154)
- **syntax:** Replace syntect defaults with two-face for expanded syntax highlighting (#155)
- Add inline commit selector for multi-commit reviews (#160)
- Allow selecting both worktree and commits in the selector (#161)
- Add configuration file support and catppuccin themes (#162)
## [0.6.0] - 2026-01-30

### Bug Fixes

- **ui:** Render comment input inline instead of as overlay (#137)
- **jj:** Show closest bookmark instead of 'detached' in UI (#144)
- **input:** Handle multi-byte UTF-8 characters in comment input (#132) (#147)

### Documentation

- **ui:** Update help and docs for search, commands, and stdout export (#148)

### Features

- **cli:** Add --stdout flag to output export to stdout (#142)
- **skill:** Add Claude Code skill for interactive review (#143)
- **app:** Support expandable commit list and adjust default commit loading (#138)
- **update:** Check crates.io for new releases and surface update status in UI (#150)
## [0.5.0] - 2026-01-23

### Bug Fixes

- Use absolute path for git repository discovery in worktrees (#123)
- Parse paths from rename/copy metadata and binary file lines (#124)
- Correct scroll behavior when line wrapping is enabled (#130)
- **ui:** Status bar not appearing on commit panel (#121)
- **clipboard:** Prefer OSC 52 in tmux/SSH sessions (#135)

### Features

- Add line range comment support with visual selection mode (#115)
- Add manual commit selection mode (#91)
- Add vim-style warning on exit with unsaved changes (#122)

### Ci

- Use cargo-binstall for faster jj installation (#126)
## [0.4.0] - 2026-01-17

### Bug Fixes

- Replace tabs with space (#106)

### Documentation

- Update demo for v0.3.0 (#99)

### Features

- Add optional Mercurial (hg) support (#93)
- Add OSC 52 clipboard fallback for remote sessions (#94)
- Add optional Jujutsu (jj) support (#96)
- Add Ctrl+C twice to exit (#100)
- Add commit selection support for hg and jj backends (#103)
- Display VCS type in status bar header (#102)
- Add PageUp/PageDown key support for scrolling (#112)

### Refactor

- Introduce VCS abstraction layer (#92)

### Ui

- Add theme support with dark and light modes (#105)
## [0.3.0] - 2026-01-15

### Bug Fixes

- Enforce scroll bounds to prevent scrolling past content (#75)
- `r` when focused on file viewer should mark file reviewed (#85)
- Lines at the bottom of diff were clipped (#89)

### Features

- Use `/` to enter search mode (#79)
- Support command `:clear` to clear comments (#80)
- Improve commenting experience navigation (#83)
- Improve color theme contrast (#84)
- Support cmd+delete to delete last word in comment (#87)
- Add line wrapping for unified view (#88)
## [0.2.0] - 2026-01-13

### Bug Fixes

- Support wayland clipboard. update arboard dependency to include wayland-data-control feature (#54)

### Features

- Add horizontal scroll to file list and ;h/;l panel navigation (#56)
- Add hierarchical file tree with expand/collapse (#50)
- Add support for expanding/collapsing files (#69)
- Enforce contiguous commit range selection (#70)

### Refactor

- Improve signal handling (#65)
## [0.1.3] - 2026-01-11

### Features

- Add scrolling support for file list panel (#47)
## [0.1.2] - 2026-01-10

### Documentation

- Add Homebrew installation and tap update instructions

### Features

- Add commit selection when no unstaged changes (#38)

### Release

- V0.1.2 (#46)
## [0.1.1] - 2026-01-09

### Bug Fixes

- Use native macOS runners for each architecture
- Drop Intel macOS build (macos-13 runners retired)
- Use vendored OpenSSL (via git2) for cross-compilation
- Use native runners instead of cross for binary builds

### Features

- Reload command refreshes diffs w/ scroll preservation and adds :clip export (#23)
- Add cross-compiled binary builds to release workflow (#33)

