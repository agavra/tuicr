# Gitea and Forgejo

tuicr reviews Gitea and Forgejo pull requests — including Codeberg, the big
public Forgejo instance — the same way it reviews GitHub pull requests,
through the [`tea`](https://gitea.com/gitea/tea) CLI. Forgejo serves a
compatible API, so both forges share one backend; `tea` is the underlying
CLI for either.

## Setup

Install `tea` and add a login for your instance:

```bash
tea logins add --name work --url https://gitea.example.com --token <token>
# Codeberg:  tea logins add --name codeberg --url https://codeberg.org --token <token>
```

The token needs `repository` and `issue` scopes to read pull requests, and write
access to the repository to submit reviews.

tuicr shells out to `tea` for every Gitea/Forgejo operation and stores no
tokens of its own. tuicr submits as whatever account the matching `tea` login is for.

## Open a pull request

```bash
tuicr pr 125
```

The target accepts several forms:

| Target | Example |
|--------|---------|
| PR index | `125` |
| PR URL | `https://gitea.example.com/owner/repo/pulls/125` |
| Codeberg PR URL | `https://codeberg.org/owner/repo/pulls/125` |
| `host/owner/repo#index` | `gitea.example.com/owner/repo#125` |

Note the plural `/pulls/` in Gitea URLs — GitHub uses the singular `/pull/`,
which is how tuicr tells the two URL shapes apart.

The bare `owner/repo#125` form (no host) resolves to GitHub. Use the
host-qualified form for Gitea/Forgejo.

## Forge detection

tuicr detects the forge from the repository's remotes. A remote routes to this
backend when any of these hold:

- its host contains `gitea`;
- its host contains `forgejo`, or is `codeberg.org`; or
- its host matches a login configured in `tea logins list`.

The last rule is what makes self-hosted instances work under arbitrary names:
a Gitea or Forgejo server at `git.example.com` looks like nothing in
particular from its hostname alone, so a configured `tea` login is the signal.
Add the login before opening a PR and the remote is recognized.

For HTTP clone and PR URLs, tuicr looks for a login with the same host and
port. For an SSH clone or a URL without a port, it tries the hostname first.
If there is no exact match, it uses the login's HTTP port when all matching
logins point to one instance. If the hostname serves several instances on
different ports, specify the instance's HTTP clone or PR URL with its port.

## Forgejo and Codeberg

Forgejo is supported through this backend, Codeberg included. It serves a
compatible REST API and `tea` talks to it the same way, so opening, commenting
on, approving, requesting changes on, and drafting pull requests all work as
described below. You still need a `tea` login for the instance — recognition
by hostname decides where a remote routes, not who you are.

Gitea and Forgejo are separate projects and can diverge; if a Forgejo instance
behaves differently from what this page describes, that is a bug worth filing
against tuicr, ideally with the Forgejo version from the instance's footer.

## Submit a review

`:submit` opens a picker. On Gitea/Forgejo it offers four events:

| Event | Result |
|-------|--------|
| Comment | Posts your inline and review-level comments without changing approval state. |
| Approve | Posts your comments and approves the pull request. |
| Request changes | Posts your comments and sets the review to changes requested. |
| Draft | Files a pending review that only you can see, to finish in the web UI. |

Inline comments land on their lines as review comments. Review-level comments
become the review summary. The whole review is created in a single request, so
comments and the summary post atomically.

### When a summary is required

Gitea/Forgejo requires a review summary for some events, and **inline comments do not
substitute for one**. Add a summary with `<leader>c` (`;c` by default) — the
same "add review comment" binding used on every other forge. Anything you write
there becomes the review body.

| Event | Needs a summary? |
|-------|------------------|
| Approve | No. A bare approval is fine. |
| Comment | Only if there are no inline comments either. |
| Request changes | **Yes**, always. |
| Draft | **Yes**, always. |

Draft is the surprising one: on GitHub a pending review can hold nothing but
line comments, whereas Gitea/Forgejo refuses it without a body.

tuicr checks all of this before sending, so you get a message naming the fix
rather than the server's bare `review event X requires a body`.

One rejection comes from the server itself, since tuicr cannot know it in
advance: you cannot approve or request changes on your own pull request. tuicr
surfaces the server's message rather than reporting success.

## Draft state

Gitea/Forgejo marks a pull request work in progress by a title prefix.
`:ready` strips a leading `WIP:` or `[WIP]` (case-insensitive) from the title, and `:draft` prepends `WIP: ` unless one is already there.
Both ask for confirmation first, and the new title shows without a reload. An instance with custom `WORK_IN_PROGRESS_PREFIXES` may keep the PR in progress; tuicr then
reports that the draft state did not change.

## Limitations

- Gitea/Forgejo collections (PRs, files, reviews) are read up to 200 pages and beyond that the call fails with an explicit error rather than returning a partial list.

**Multi-line comments collapse to a single line.** The Gitea/Forgejo review API takes one
line number per comment and has no range form. A comment on a visual selection
posts on the selection's last line, which is where GitHub renders its marker
too. The comment text is never altered.

**Outdated threads are not marked.** Gitea/Forgejo tracks internally whether a
force-push invalidated a review comment but does not expose it on the API, so
tuicr shows every existing thread as current. `:comments unresolved` still hides
resolved ones.

**Review-requested filtering is approximate.** Gitea/Forgejo exposes that filter only on
a cross-repository search endpoint that returns issues rather than pulls, so
those rows carry no branch names and the selector's branch-name filter does not
match against them.

**Commit-range diffs need a local clone.** The Gitea/Forgejo compare endpoint returns a raw
diff with no structured file list, and tuicr never trusts patch headers for file
paths. Reviewing a commit range therefore runs `git diff` in a clone whose remote
matches the PR's repository. If either commit is missing, tuicr runs
`git fetch --no-tags <remote> refs/pull/<n>/head` first; the result lands in
`FETCH_HEAD` only, so no branch, tag or tracking ref moves. Outside a clone, or if
the commits are still absent afterwards (for example after a force-push), the range
fails with an error asking you to fetch them.

## Troubleshooting

`tea api` exits 0 for every HTTP response, including errors, so tuicr reads the
status line rather than the exit code. If a request fails you get the status and
the server's own message.

Common errors:

| Message | Fix |
|---------|-----|
| ``` `tea` CLI not found. ``` | Install `tea`, then run `tea logins add`. |
| `Not authenticated to Gitea/Forgejo host …` | The token expired or was never added. Re-run `tea logins add`. |
| `Gitea/Forgejo host … refused the request` | The token lacks repository or pull-request scope. |
| `Gitea/Forgejo host … returned not found` | Check the slug, and that the token's account can see the repository. |
| `… did not report head and base commit SHAs` | The instance returned an incomplete pull request; check that it is reachable and not mid-migration. |
