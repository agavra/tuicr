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

For the normal `tea` login flow and complete read-only reviewing, use
`read:repository,read:issue,read:user`. To submit reviews, upgrade
`read:repository` to `write:repository`; the account itself does not need code
push access just to review. See [Permissions](#permissions) for optional
features and repository-restricted token limitations.

tuicr shells out to `tea` for every Gitea/Forgejo operation and stores no
tokens of its own. tuicr submits as whatever account the matching `tea` login is for.

## Permissions

Gitea and Forgejo use **API category scopes**, such as `read:repository` and
`write:repository`, rather than separate permission bits for reviews and code
contents. A write scope includes read access in that category. The token's
resource restrictions, its scopes, and the account's repository/unit
permissions must all allow an operation.

The mapping below follows the REST v1 endpoints tuicr calls. Server version
and edition can affect token restrictions; consult the instance's API
reference and the [Forgejo scope documentation](https://forgejo.org/docs/latest/user/authentication/token-scope/)
or [Gitea scope documentation](https://docs.gitea.com/development/oauth2-provider/#scopes).

### Repository and issue scopes: choose their reach

Scope categories control **what** a token can do, not **which repositories**
it can access. Choose the narrowest resource mode your server and `tea`
support:

- **All**: the category scopes apply across resources the account can access
  on that instance, including private repositories. A scope named
  `repository` does not restrict the token to one repository or organization.
- **Public only** (`public-only` on standard scoped tokens): excludes private
  resources. This is not inherently read-only: a `write:repository` token can
  still write to permitted public repositories.
- **Specific repositories** on Forgejo versions that offer it: selects
  individual repositories, including repositories under different owners.
  Other public repositories remain accessible through read-only APIs.
  Only `read:repository`, `write:repository`, `read:issue`, and `write:issue`
  can be granted in this mode; see the `tea` compatibility warning below.

All here is the **resource-access setting**, not the unrestricted `all`
scope. The example scopes below deliberately do not grant `all`.

Standard Gitea scoped tokens offer category scopes and `public-only`; do not
assume they have Forgejo's specific-repository selection.
[Gitea Enterprise fine-grained tokens](https://docs.gitea.com/enterprise/features/access/fine-grained-access-tokens/)
are a separate feature: they select one owner and repositories, require
approval for organization-owned tokens, and make their public-only mode
read-only. Organization-owned tokens have no user/account access, which also
matters for the login requirement below.

For selected-repository tokens, select the repository **where the PR is
opened**, not just the contributor's fork. Resource selection applies to the
token's category scopes together; it does not create per-repository
permission levels within one token.

| Scope | Used by tuicr |
|-------|---------------|
| `read:repository` | Listing/opening/reloading PRs (`/repos/:owner/:repo/pulls`), changed files, `.diff`, PR commits, reviews and review comments. Also remote raw-file reads for context, line counts, and editor snapshots. These are all repository-category endpoints. |
| `read:issue` | Optional conversation comments (`GET …/issues/:index/comments`, fetched by default) and the review-requested list (`GET /repos/issues/search?type=pulls&…`). That search is an issue-category endpoint even though the results are PRs. |

`show_pr_comments = false` skips the conversation-comment fetch. If you also
do not use the review-requested list, these features do not need
`read:issue`; ordinary PR/review reads use `read:repository`. Missing issue
access can leave conversation comments absent while the PR still opens, or
fail the review-requested list.

### User scope: login and account identity

**`read:user`** is generally required to use tuicr through `tea`, including
when adding a login. tuicr also uses it to identify your account for the
commits-since-your-last-review hint. Repository or issue access does not
grant this permission.

This conflicts with Forgejo's **Specific repositories** token mode, which
cannot include `read:user`. Such a token can grant repository access but
fail the documented `tea logins add` setup.
Do not try to solve that by adding `read:user` to a repository-specific
token: Forgejo rejects that combination. The normal stored-login flow needs
a token/resource mode that permits `read:user`; choosing All
instead widens the token's reach even if the scopes remain read-only.
An organization-owned Gitea Enterprise token without user access has the
same login obstacle. tuicr does not combine separate tokens for identity
and repository requests.

### Optional writes and their broader grant

Local comments, reviewed marks, session saves (`:w`), and clipboard exports
(`y`) do not write to the forge. The optional remote writes require:

| Optional remote write | Required scope |
|-----------------------|----------------|
| `:submit comment` (inline comments and review summary) | `write:repository` |
| `:submit approve` | `write:repository` |
| `:submit request-changes` | `write:repository` |
| `:submit draft` (pending review) | `write:repository` |
| `:ready` / `:draft` (the PR's work-in-progress title prefix) | `write:repository` |

An unpublished pending review is still a remote write. Review summaries
need the same permission as inline comments; neither requires `write:issue`.

There is no review-only write scope here: `write:repository` also permits
other repository API writes, including file edits and merging where the
account and repository rules allow them. Forgejo's specific-repository
tokens additionally prohibit repository administration operations. No
`write:user`, organization, notification, package, or site-admin scope is
needed for the tuicr operations listed above.

### Optional CI status and Git reads

`show_pr_checks = true` reads the head commit's combined status with
`GET …/commits/:sha/status`; it is off by default and uses
`read:repository`. On Gitea versions with a separate `read:commitstatus`
scope, that permission is included in `read:repository`, so no extra grant
is needed. tuicr does not fetch workflow logs or control Actions/runners.
A failed status read leaves checks unavailable rather than failing the PR.

Commit-range review may fetch missing commits using Git, separately from
`tea`. That fetch uses the checkout's SSH or HTTPS credentials; no API write
scope is needed to fetch. See [Limitations](#limitations).

### Example and account requirements

For the normal stored-login flow, choose All (or Public only if sufficient)
and these scopes:

```text
Read-only: read:repository,read:issue,read:user
Submit reviews or change WIP state: write:repository,read:issue,read:user
```

These are token scope lists, not tuicr configuration. Omit `read:issue` only
if you do not use its optional features. Neither example claims to work
with Forgejo's specific-repository token mode and `tea logins add`.

The account needs access to the Code and PullRequests units to read the
diff and review it. Read access allows ordinary reviewing; the token's
`write:repository` scope does not mean the account must be able to push
code. Approving or requesting changes on your own PR is refused. Required
approvals and merge blocking depend on repository rules and reviewer
eligibility. Editing the WIP title requires permission to edit that PR,
normally its author or someone with the relevant PullRequests write access.
See [Gitea's unit permissions](https://docs.gitea.com/usage/access-control/permissions/).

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
| `Gitea/Forgejo host … refused the request` | Check the action's `read:repository` / `write:repository`, optional `read:issue`, or account-level `read:user`, plus the token's resource selection and the account's rights. There is no separate pull-request token scope; see [Permissions](#permissions). |
| `token does not have … required scope(s) … read:user` during `tea logins add` | Normal `tea` usage requires `read:user`. Forgejo specific-repository tokens cannot grant it; see [login and account identity](#user-scope-login-and-account-identity). |
| `Cannot change draft state: you lack write access to this pull request.` | The token needs `write:repository` and the account must be able to edit this PR. `write:issue` alone is insufficient. |
| `Gitea/Forgejo host … returned not found` | Check the slug, and that the token's account can see the repository. |
| `… did not report head and base commit SHAs` | The instance returned an incomplete pull request; check that it is reachable and not mid-migration. |
