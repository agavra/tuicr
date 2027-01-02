# Bitbucket

tuicr reviews Bitbucket pull requests the same way it reviews GitHub pull
requests, through the [`bkt`](https://github.com/avivsinai/bitbucket-cli) CLI.

**Bitbucket Cloud only.** Bitbucket Data Center speaks an unrelated REST 1.0
API that tuicr does not implement, so remotes on self-hosted Bitbucket hosts are
not recognized as Bitbucket. See [Data Center](#data-center) below.

## Setup

Install `bkt` and authenticate against Bitbucket Cloud:

```bash
brew install avivsinai/tap/bitbucket-cli
bkt auth login https://bitbucket.org --kind cloud --web-token
```

`--web-token` opens Atlassian's token page and then prompts for the token
locally. Create an **API token with scopes** (not a general API token), select
**Bitbucket** as the application, and grant the [browsing permissions](#permissions)
below. Add write permission only for the optional features that need it.

Check it worked:

```bash
bkt auth status
```

tuicr shells out to `bkt` for every Bitbucket operation and stores no tokens of
its own. It submits as whatever account `bkt` is logged into.

tuicr always passes the workspace and repository explicitly, so you do **not**
need a `bkt` context for tuicr's sake — though one is convenient for using `bkt`
directly:

```bash
bkt context create work --host bitbucket.org --workspace myteam --set-active
```

## Permissions

The names below are Bitbucket API-token scopes, alongside their names in the
token settings, not tuicr configuration. Both the token's scopes and your
account's normal permissions must allow the action on the target repository
or PR. See Atlassian's [API token permissions](https://support.atlassian.com/bitbucket-cloud/docs/api-token-permissions/).

### Resource access

A user API token's repository and PR scopes apply to the repositories your
account can access; there is no per-repository allowlist in these token
settings. Choosing a repository or `bkt` context selects what tuicr reviews,
not what the token can access.

Bitbucket also offers separate [repository, project, and workspace access
tokens](https://support.atlassian.com/bitbucket-cloud/docs/access-tokens/).
These restrict access to that resource, but do not provide the account
permission required by the user-token login documented above. They are not
drop-in replacements for that setup.

### Repository and pull request permissions

Grant both of these to browse PRs:

| Scope | Token setting | Used by tuicr |
|-------|---------------|---------------|
| `read:pullrequest:bitbucket` | Pull requests: Read | PR lists and details, commits, existing comments, and review participation. |
| `read:repository:bitbucket` | Repositories: Read | Diffs, full commit identifiers, and file content for context expansion or opening a file. |

PR read permission does not include repository read permission. Grant the
repository scope even when you only intend to review PRs.

### Account identity

**`read:user:bitbucket`** (Account/User: Read) is required for the
documented `bkt` login. tuicr also uses it to identify your account for the
review-requested PR list and review-history matching. Repository and PR
permissions do not replace this grant.

### Optional remote writes

Local comments, reviewed marks, session saves (`:w`), and clipboard exports
(`y`) do not write to Bitbucket. The remote actions need:

| Optional remote write | Required PR scope |
|-----------------------|-------------------|
| `:submit comment` (inline comments and review summary) | `read:pullrequest:bitbucket`, already granted above |
| `:submit draft` (pending comments) | `read:pullrequest:bitbucket`, already granted above |
| `:submit approve` | Add `write:pullrequest:bitbucket` |
| `:submit request-changes` | Add `write:pullrequest:bitbucket` |
| `:ready` / `:draft` (the PR's draft state) | Add `write:pullrequest:bitbucket` |

**“Pull requests: Read” is not strictly read-only:** Bitbucket includes
commenting in this permission. Posting pending comments is also a remote
write, even though no extra scope is needed.

Keep the read scopes when adding write: API-token write scopes do not imply
read. PR write permission also permits creating, declining, and merging PRs,
subject to your account's rights. None of these tuicr features needs
repository write, issue, or administrator scopes.

### Example

For a user API token:

```text
Browse and comment: read:user:bitbucket,read:repository:bitbucket,read:pullrequest:bitbucket
Approve, request changes, or change PR draft state: add write:pullrequest:bitbucket
```

## Open a pull request

```bash
tuicr pr 830
```

The target accepts several forms:

| Target | Example |
|--------|---------|
| PR id | `830` |
| PR URL | `https://bitbucket.org/myteam/my-service/pull-requests/830` |
| `host/workspace/repo#id` | `bitbucket.org/myteam/my-service#830` |

A PR URL with trailing path segments — the form Bitbucket puts in your address
bar, like `.../pull-requests/830/my-branch/diff` — works too.

Note that a bare `workspace/repo#830` is **not** treated as Bitbucket. That
shape is ambiguous across forges and resolves to GitHub, so spell out the host
when you need to name a Bitbucket repository explicitly.

tuicr detects the forge from the repository's remotes. A remote routes to
Bitbucket when its host is `bitbucket.org`, `ssh.bitbucket.org` (SSH), or
`altssh.bitbucket.org` (SSH over port 443). Bitbucket is checked before GitLab
and GitHub, because
the GitHub parser accepts any host and would otherwise claim your Bitbucket
remotes.

## Submit a review

`:submit` opens a picker. On Bitbucket it offers four events:

| Event | Result |
|-------|--------|
| Comment | Posts your inline and review-level comments without changing approval state. |
| Approve | Posts your comments, then approves the pull request. |
| Request changes | Posts your comments, then marks the pull request as changes requested. |
| Draft | Posts your comments as pending. Only you see them until you publish them from Bitbucket. |

Comments are posted before the approval or change request, so if that second
step is rejected — you may not be a reviewer on the pull request — your
feedback is already saved and tuicr says so rather than reporting a clean
failure.

A draft leaves Bitbucket's own pending-comment banner on the pull request;
publish from there. Until you do, tuicr shows those comments marked `draft`
(and `(draft)` in exports), and a pending review-level comment shows as a
pending review summary.

Inline comments land on their lines as Bitbucket inline pull request comments.
Multi-line selections are preserved: Bitbucket's `inline` anchor supports
`start_to` / `start_from`, so a range comment stays a range. Review-level
comments post as general (non-line-anchored) pull request comments.

Because Bitbucket has no "review" object, existing general comments on a pull
request show up in tuicr's review-summary area, and existing inline comments
show up as threads on their lines. Approvals appear through the pull request's
participants rather than as comments.

## Draft state

`:ready` marks the open draft pull request ready for review, and `:draft` converts it back to a
draft (a `PUT` setting `draft`). Both ask for confirmation first.

## Data Center

Only Bitbucket Cloud is supported. `bkt` itself handles both, but the two
platforms share almost no API surface: Data Center uses project keys instead of
workspaces, `/rest/api/1.0` instead of `/2.0`, requires comment version numbers
on edits, and expresses "request changes" as a `NEEDS_WORK` participant status.

Rather than half-work against a Data Center host, tuicr does not claim those
remotes as Bitbucket — `parse_bitbucket_remote_url` accepts `bitbucket.org`
only. A `bitbucket.example.com` remote therefore falls through to the other
forge parsers and ends up treated as a GitHub repository (GitHub's parser
accepts any host), so the pull request tab opens and its `gh` calls fail.

## Limitations and troubleshooting

- Collections (commits, comments, diffstat) are read up to 100 pages; beyond that the PR fails to open with an explicit error rather than showing a partial list.

**Reviewer names, not usernames.** Bitbucket Cloud returns an empty `username`
for every account, so tuicr displays `display_name` (for example, "Example User")
where GitHub would show a handle (`@example-user`). Identity comparisons — "is this PR
awaiting my review", "have I already reviewed this" — use account UUIDs
internally.

**Commits since your last review is approximate.** Bitbucket does not record
which commit an approval was against, so tuicr cannot scope the diff to "what
changed since I approved". The commit selector still works for manual ranges.

**Comment bodies appear in the process list.** `bkt api` has no way to read a
request body from stdin — `-d -` is parsed as literal JSON, not a stdin
sentinel — so tuicr passes comment JSON as a command-line argument. On a shared
machine, other users can see your comment text in `ps` output while the command
runs. GitHub and GitLab submissions use stdin and are not affected.

**Abbreviated commit hashes.** Bitbucket's pull request payloads report 12-char
commit hashes while its commits endpoint reports the full 40. tuicr widens the
short ones when it opens a pull request, at the cost of two extra API calls, so
review sessions stay keyed to a stable SHA.

Common errors:

| Message | Fix |
|---------|-----|
| `Bitbucket integration requires bkt.` | Install `bkt`, then run `bkt auth login https://bitbucket.org --kind cloud --web-token`. |
| `Bitbucket authentication failed.` | Run `bkt auth status`; re-run `bkt auth login` if the token is missing or expired. |
| `your token lacks pull request write access` | Check the action's scope in [Permissions](#permissions) and your account's rights. Approvals, change requests, and PR draft-state changes need `write:pullrequest:bitbucket`; comments use `read:pullrequest:bitbucket`. |
| `Could not determine the authenticated Bitbucket user.` | Run `bkt auth status` and check `read:user:bitbucket`. The reviewer-scoped PR list needs your account UUID. |
| `403 Forbidden` when loading a diff or file | Check `read:repository:bitbucket` as well as PR read access and your account's access to the repository. |
| Repeated macOS Keychain prompts | Run `bkt auth doctor`. After `brew upgrade`, the stored token's signing requirement no longer matches the binary; `bkt auth login` recreates it. |

To verify the read path end to end against one of your own pull requests:

```bash
TUICR_BB_WORKSPACE=myteam TUICR_BB_REPO=my-service TUICR_BB_PR=830 \
  cargo test bitbucket_live -- --ignored --nocapture
```

That test is read-only — it never posts a comment or approves anything.
