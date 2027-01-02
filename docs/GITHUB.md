# GitHub

tuicr reviews GitHub pull requests through the [GitHub CLI](https://cli.github.com/) (`gh`).

## Setup

Install `gh` and authenticate:

```bash
gh auth login
```

tuicr shells out to `gh` for every GitHub operation and stores no tokens of its own. Reviews are
submitted as whatever account `gh` is logged into. For GitHub Enterprise Server, log `gh` into
that host (`gh auth login --hostname ghe.example.com`); tuicr passes the host to `gh`.

For a fine-grained personal access token, `gh` recommends supplying it through
`GH_TOKEN` (`GH_ENTERPRISE_TOKEN` on GitHub Enterprise Server) rather than
`gh auth login --with-token`. Environment tokens override stored credentials.
The classic `repo`, `read:org`, and `gist` scopes mentioned by `gh auth login`
are not the fine-grained permissions below; see
[`gh` authentication](https://cli.github.com/manual/gh_auth_login).

## Permissions

The names below are GitHub fine-grained permission keys, written as
`permission=read` or `permission=write`, alongside their names in GitHub's
token settings. They are not tuicr configuration.
The token's resource selection, its permissions, and the account's own rights
must all allow the action. Write includes read for the same permission.
See GitHub's [token settings and limitations](https://docs.github.com/en/authentication/keeping-your-account-and-data-secure/managing-your-personal-access-tokens)
and [permission-to-endpoint reference](https://docs.github.com/en/rest/authentication/permissions-required-for-fine-grained-personal-access-tokens).

### Repository permissions: choose their reach

A fine-grained PAT has **one resource owner**: your user account or one
organization. Within that owner, choose **Only select repositories** for
narrow access or **All repositories** for wider access, including future
repositories. Tokens also include read-only access to public repositories;
that does not grant permission to write to someone else's public repository.

Select the repository **where the PR is opened**, usually the upstream
repository, not just your checkout's fork. Repository permissions apply
uniformly to the repositories selected for that token. Broad read access
and narrower write access require separate tokens, not different permission
sets within one token.

| Repository permission | Used by tuicr |
|-----------------------|---------------|
| Pull requests: read (`pull_requests=read`) | Listing/opening/reloading PRs, reading changed files and PR commits, existing reviews, inline threads, conversation comments, and review requests. No separate Issues or Discussions permission is needed just to read PR comments. |
| Metadata: read (`metadata=read`) | Repository identity and fork-parent discovery. Included automatically for repositories the token can access. |
| Contents: read (`contents=read`) | Remote file contents for context, line counts, and editor snapshots; commit-object metadata; and the compare API for merge-base resolution and commit-range diffs. Local objects can satisfy file/diff reads, but a complete remote-only review should include this permission. |

Opening a PR, writing comments locally, marking files/hunks reviewed, saving
a session (`:w`), and copying/exporting a review (`y`) do not require write
permissions. Add write access only for the optional operations you use:

| Optional remote write | Repository permission | API operation |
|-----------------------|-----------------------|---------------|
| `:submit comment` | `pull_requests=write` | Creates a review, including inline comments and the review body, with `POST …/pulls/:number/reviews`. |
| `:submit approve` | `pull_requests=write` | The same review endpoint, with an approval event. |
| `:submit request-changes` | `pull_requests=write` | The same review endpoint, with a request-changes event. |
| `:submit draft` | `pull_requests=write` | The same endpoint without a submission event, creating an unpublished pending review on GitHub. |
| `:ready` / `:draft` | `pull_requests=write`; stage mutations can additionally require `contents=write` (see below) | GraphQL `markPullRequestReadyForReview` / `convertPullRequestToDraft`, through `gh pr ready` / `--undo`. |

**A pending review is a remote write**, unlike local drafts saved with `:w`.
GitHub does not provide separate fine-grained grants for commenting,
approving, requesting changes, or creating pending reviews: they share
`pull_requests=write`, which also allows other PR writes subject to your
account's rights. Ordinary review submission does not require
`contents=write`, Actions write access, or repository administration.

The draft/ready mutations are an important exception: GitHub has required
**`contents=write` in addition to PR write access**, even though tuicr does
not edit repository files to change draft state. See the
[`gh pr ready` permission discussion](https://github.com/cli/cli/discussions/6924).
Treat this as an elevated, optional grant: Contents write also authorizes
code writes and merging where the account and branch rules allow them.
If you do not want to grant it, change the PR's draft state in the browser
instead. Token and GitHub Enterprise Server version differences can affect
GraphQL authorization; do not infer these mutation permissions from the
REST endpoint for editing a PR.

### Organization and account access: not repository-scoped

- **Members: read (`members=read`, Organization permissions)** can be needed
  to read private team reviewer details. `gh pr view` requests
  `reviewRequests.requestedReviewer`, including team names and slugs. A
  forbidden team can therefore fail opening a PR, not just hide a label.
  This grant applies to the resource-owner organization, not only the token's
  selected repositories; selecting more repositories does not replace it.
  It is conditional on the reviewer metadata GitHub protects, not a blanket
  requirement for every organization PR.
- **No additional account permission** is needed just to identify your
  authenticated login (`viewer { login }`, and `gh`'s account lookups).
  Do not add Profile write, email, Gists, or SSH-key permissions for this.
  An organization-owned token can identify its user without changing its
  resource owner to that user.

### Optional CI checks and fine-grained PAT limitations

`show_pr_checks = true` requests `statusCheckRollup` through `gh pr view`.
It is **off by default**. Commit status contexts need Commit statuses: read
(`statuses=read`), and commit traversal needs `contents=read`.

**Fine-grained PATs currently cannot call the Checks API** and have no
Checks permission to select. A rollup containing private check runs can
therefore fail with `Resource not accessible by personal access token`, even
when the token has every available read permission. Leave
`show_pr_checks = false` to avoid requesting the rollup; otherwise this can
fail opening/reloading the PR, not merely omit its checks.

For credentials that support Checks, such as GitHub App tokens, the rollup
needs Checks: read (`checks=read`) as well as the read permissions above.
Depending on the `gh` version and checks present, Actions: read
(`actions=read`) can also be needed for workflow names under
`checkSuite.workflowRun`. These are optional reads, not permissions to run
or modify CI. Adding `actions=read` to a fine-grained PAT does **not** solve
the missing Checks support: tuicr does not switch to the Actions API as a
fallback. See GitHub's [fine-grained PAT limitations](https://docs.github.com/en/authentication/keeping-your-account-and-data-secure/managing-your-personal-access-tokens#fine-grained-personal-access-tokens-limitations).

### Example and account requirements

A read-only token for a complete remote review, with CI checks disabled:

```text
Resource owner: the repository's user or organization
Repository access: Only select repositories (choose the PR's repository)
Repository permissions: metadata=read,pull_requests=read,contents=read
```

To submit reviews, upgrade only `pull_requests` to `write`; keep `contents`
at `read` unless you also need the elevated draft/ready operations above.
Add organization `members=read` only when needed for protected team metadata.
These are token settings, not a `config.toml` example.

An account with read access can ordinarily review and comment; repository
write/admin access is not required just to submit a review. Authors cannot
approve or request changes on their own PRs. Whether an approval counts or a
change request blocks merging depends on repository rules and reviewer
eligibility. Changing draft/ready state requires the PR's author or someone
with repository write access, in addition to token permission.

An organization may require token approval or restrict token use/lifetime.
GitHub also currently limits fine-grained PATs for outside collaborators
and contributions to repositories owned by other users/organizations you
do not belong to. Public read access is not evidence that such a token can
submit a review. No additional permission bit removes those token-type or
resource-owner restrictions; see the token limitations linked above.

## Open a pull request

```bash
tuicr pr                          # the PR for the branch checked out here
tuicr pr 125                      # a PR on this checkout's repository (a fork's upstream parent)
tuicr pr owner/repo#125           # a PR on another repository
tuicr pr https://github.com/owner/repo/pull/125
tuicr pr 125 --remote upstream    # resolve the repository from a named remote
```

For a fork that runs its own PRs, set `remote = "origin"` in [`config.toml`](CONFIG.md#options) to
use the fork instead of its upstream parent.

`tuicr` with no arguments opens the review target selector; its Pull Requests tab lists open PRs,
and `r` cycles all open PRs, PRs requesting your review (or the `[forge] pr_search` query when set),
and PRs requesting you by name (leaving out team requests). See [KEYBINDINGS.md](KEYBINDINGS.md#commit-selection--review-target-selector).

GitHub is the fallback forge: a remote whose host no other forge claims is treated as GitHub,
which is how Enterprise hosts are picked up. `--repo-url` overrides detection
([CLI.md](CLI.md#flags)).

When you reopen a pull request you have reviewed before, tuicr preselects the commits newer than
your latest submitted review and marks the commits that review already covered with `✓`
([KEYBINDINGS.md](KEYBINDINGS.md#inline-commit-selector)).

## Submit a review

`:submit` opens a picker with four events:

| Event | Result |
|-------|--------|
| Comment | Posts your inline and review-level comments without changing approval state. |
| Approve | Posts your comments and approves the pull request. |
| Request changes | Posts your comments and requests changes. |
| Draft | Creates a pending review that only you can see, to finish on GitHub. |

`:submit comment`, `:submit approve`, `:submit request-changes` and `:submit draft` skip the
picker. The whole review, including multi-line comments and suggestions (`s` in visual mode), is
created in one request against the head commit you reviewed (in a commit subset, the newest
selected commit). Review-level comments become the
review body. Comments on a commit message cannot be posted inline, so they go into the review body.

A merged or closed pull request takes only a Comment review. Approve, Request changes and Draft
are refused with a warning.

## Draft state

`:ready` marks the open draft pull request ready for review (`gh pr ready`), and `:draft` converts
it back (`gh pr ready --undo`). Both ask for confirmation first, since marking ready notifies
reviewers. On success the PR info panel and the `:prs` list drop or show `[draft]` without a reload.

## Existing comments

Unresolved review threads from GitHub show inline in the diff. `:comments all` also shows
resolved and outdated threads, `:comments hide` hides them. Set `show_pr_comments = false` to skip
fetching PR conversation comments, and `show_pr_checks = true` to show CI check rollups
([CONFIG.md](CONFIG.md#options)); see the [CI permission and token limitations](#optional-ci-checks-and-fine-grained-pat-limitations)
before enabling checks with a fine-grained PAT. A copied review (`y`) lists unresolved threads under
`## Existing GitHub Comments`.

## Troubleshooting

- **`GitHub integration requires gh`**: install the GitHub CLI and run `gh auth login`.
- **`GitHub authentication failed`**: run `gh auth login` for the host named in the message.
- **`GitHub token lacks pull request write permission`**: the `gh` token cannot write reviews to
  this repository. Check `pull_requests=write`, the resource owner and selected repository,
  and the account's own rights; see [Permissions](#permissions).
- **`Cannot change draft state: you lack write access to this PR`**: `:ready` / `:draft` need
  permission to change the PR (its author or a collaborator with write permission).
  The GraphQL stage mutations can additionally require `contents=write`; see [Permissions](#permissions).
- **`Resource not accessible by personal access token` / `Resource not accessible by integration`**:
  check the permission and resource boundary for the failing field/endpoint. Check runs have a
  fine-grained PAT limitation; private team reviewer details can need organization `members=read`.
  For REST failures, GitHub's `X-Accepted-GitHub-Permissions` response header names accepted
  permission sets. More permissions cannot overcome a token-type restriction.
- **`You already have a pending review on this PR`**: GitHub allows one pending review per user.
  Submit or discard the existing one on GitHub, then retry.
- **`(diff unavailable)`** on a file, **`HTTP 406: Sorry, the diff exceeded the maximum number`** after
  selecting commits, or **`exceeds the 3000-file REST API limit`**:
  GitHub does not send the full diff of a PR above 300 files or 20,000 lines. tuicr then reads the PR's
  file list, which leaves out some patches (binary and large files) and stops at 3,000 files. For the
  full diff, run `tuicr pr` in a checkout that holds the PR's base and head commits (for example, after
  `git fetch origin pull/<N>/head`). tuicr then reads the diff from git.
- **`the selected commit is not part of this PR`**: the PR was force-pushed since you opened it.
  Reload with `:e` and submit again.
- **`GitHub's REST API returned 250 commits without reaching the pull request head`**:
  GitHub caps the PR commit list at 250. Open a smaller PR or review a local commit range.
