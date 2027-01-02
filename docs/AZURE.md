# Azure DevOps

tuicr can review **Azure DevOps Git pull requests** the same way it reviews GitHub PRs and
GitLab MRs: open a PR, read its diff, leave inline comments, and push the review back.

tuicr talks to the
[Azure DevOps REST API](https://learn.microsoft.com/en-us/rest/api/azure/devops/git/pull-requests)
and picks its transport automatically:

- **Personal Access Token (preferred).** If `AZURE_DEVOPS_EXT_PAT` (or `AZURE_DEVOPS_PAT`) is
  set, tuicr calls the REST API directly over HTTPS with the PAT (HTTP Basic auth).
- **Azure CLI fallback.** Otherwise it shells out to `az rest`, reusing your `az login` AAD
  session — like the GitHub backend reuses `gh` and GitLab reuses `glab`.

**Prefer the PAT.** Many enterprise tenants don't provision the Azure DevOps AAD application,
so `az rest` fails there with `AADSTS500011: The resource principal … was not found in the
tenant`. A PAT sidesteps that entirely.

## Setup

Create a PAT in Azure DevOps (User settings → Personal access tokens) with
**Code: Read** scope for the organization. Add the [permissions](#permissions)
for any optional writes you need, then set it in your environment:

```bash
# bash/zsh
export AZURE_DEVOPS_EXT_PAT=xxxxxxxx...

# PowerShell (persist for your user)
setx AZURE_DEVOPS_EXT_PAT "xxxxxxxx..."
```

`AZURE_DEVOPS_EXT_PAT` is the same variable the `azure-devops` CLI extension uses, so if
you already use `az repos` it may already be set.

Alternatively, if your tenant allows AAD access, just install the
[Azure CLI](https://learn.microsoft.com/en-us/cli/azure/install-azure-cli) and run
`az login` — no PAT needed.

With a PAT, tuicr verifies TLS against the operating system's trust store, so a server
signed by a corporate CA installed there works without extra configuration.

## Permissions

Choose **Custom defined** scopes when creating the PAT, not Full access.
The names below are Azure DevOps token settings, with their scope identifiers
in parentheses, not tuicr configuration. Use **Show all scopes** to find
Pull Request Threads. See Microsoft's [PAT setup](https://learn.microsoft.com/en-us/azure/devops/organizations/accounts/use-personal-access-tokens-to-authenticate)
and [scope definitions](https://learn.microsoft.com/en-us/azure/devops/integrate/get-started/authentication/oauth#available-scopes).

### Resource access

Select the organization containing the PR, or the collection on Azure DevOps
Server. A PAT has no project or repository allowlist: its scopes apply across
the repositories your account can access there. Choosing a PR in tuicr does
not narrow the token's access.

Both the token's scope and your account's normal permissions must allow the
action on the target repository or PR; a PAT cannot bypass repository
permissions or review policies.

### Read-only use

**Code: Read (`vso.code`)** is sufficient to browse PRs, commits, and existing
comment threads, and to read file content when it is unavailable locally.
The [local-clone requirement](#the-local-clone-requirement) still applies to
diffs. You do not need Code write permission just to review locally.

Local comments, reviewed marks, session saves (`:w`), and clipboard exports
(`y`) do not write to Azure DevOps.

### Optional remote writes

| Optional remote write | Required permission beyond read-only use |
|-----------------------|------------------------------------------|
| `:submit comment` (inline comments and review summary) | Pull Request Threads: Read & write (`vso.threads_full`) |
| `:submit draft` (posts comments immediately) | Pull Request Threads: Read & write (`vso.threads_full`) |
| `:submit approve` | Code: Read & write (`vso.code_write`) |
| `:submit request-changes` | Code: Read & write (`vso.code_write`) |
| `:ready` / `:draft` (the PR's draft state) | Code: Read & write (`vso.code_write`) |

For comment-only reviews, keep Code: Read and add Pull Request Threads:
Read & write. This grants comment-thread access without granting source-code
write access.

Code: Read & write includes Code: Read and also permits posting comments, so
it can replace the narrower combination when you need votes or PR draft-state
changes. It is broader than review-only access: it also permits source-code
updates and other PR changes, subject to your account's rights.
Code: Status (`vso.code_status`) does not authorize review votes or draft-state
changes. None of these tuicr features needs Code: Read, write & manage or
Full access.

Azure DevOps has no pending draft review: **`:submit draft` publishes your
comments immediately** and needs the same permission as `:submit comment`.
This is separate from changing the PR's draft state with `:draft`.

### Example

Select the target organization or collection and these custom scopes:

```text
Read-only: vso.code
Comment-only reviews: vso.code vso.threads_full
Approve, request changes, or change PR draft state: vso.code_write
```

These are PAT scopes. With the `az login` fallback, tuicr reuses the CLI's
signed-in identity instead; changing PAT scopes does not restrict that login.

## Azure DevOps Server / TFS (self-hosted)

An on-premises server has no reserved hostname, so tuicr only recognizes it when you name
it. Set `AZURE_DEVOPS_SERVER_URL` to the server's host (a bare host or any URL form works;
only the hostname is used) and use a PAT — `az` AAD tokens are not accepted on-prem:

```bash
export AZURE_DEVOPS_SERVER_URL=https://tfs.example.com
export AZURE_DEVOPS_EXT_PAT=xxxxxxxx...
```

Remotes like `https://tfs.example.com/DefaultCollection/Project/_git/repo` and
`ssh://tfs.example.com/DefaultCollection/Project/_git/repo` are then detected, and PRs
open by id or full URL as shown below. The collection stays in the API path
(`https://host/{collection}/{project}/_apis/...`) and requests use `api-version=7.1`, so
the server must be Azure DevOps Server 2022.1 or newer. The API is always called over
HTTPS on the default port.

Under a virtual directory, use an explicit project path, for example
`https://tfs.example.com/tfs/Collection/Project/_git/repo`. Default-repository
shorthand (`/tfs/Collection/_git/Project`) is ambiguous and is not supported.

## Reviewing a PR

Run tuicr from inside a **local clone** of the Azure repo (see the diff note below), then:

```bash
tuicr pr 125                                                  # by PR id
tuicr pr https://dev.azure.com/org/project/_git/repo/pullrequest/125   # by URL
```

`*.visualstudio.com` URLs work too and are normalized to `dev.azure.com` internally.

Inside tuicr, review as usual (`j`/`k` to move, `c` to comment, `v` for a range comment),
then `:submit` to push:

- **Comment** — posts your inline comments as Azure PR comment threads and your review-level
  comment as a general PR comment.
- **Approve** — posts comments and casts an *Approved* vote (10).
- **Request changes** — posts comments and casts a *Rejected* vote (-10).

A review is posted as several requests: one thread per comment, then the vote. If one fails
midway, the comments already posted are locked so a retry does not post them twice, and tuicr
reports the partial submit rather than a clean failure.

On the Pull Requests tab, `r` toggles between all active PRs and the ones where you are a
reviewer (`searchCriteria.reviewerId`). If tuicr cannot resolve your user id from
`connectionData`, the filtered view silently shows all active PRs.

Existing comment threads (yours and other reviewers') are fetched when you open the PR and
render inline on their lines; PR-level (conversation) comments show in the review summary.
After you `:submit`, press `:e` to re-fetch and see your just-posted comments come back as
threads. `az`/system threads (pushes, policy, votes) are filtered out.

## Draft state

`:ready` publishes the open draft PR (`isDraft: false`), and `:draft` converts it back to a draft.
Both ask for confirmation first.

## The local-clone requirement

Azure DevOps exposes no single "unified diff" endpoint, so tuicr builds the PR diff from a
local clone with `git diff <base>...<head>`. Run tuicr from a checkout of the repo, and make
sure the PR's base and source commits are fetched (`git fetch origin`). If they aren't
present locally, tuicr will tell you to fetch and retry. Neither cloud nor self-hosted
Azure adds an explicit fetch step when opening or refreshing a PR. Object probes run with
`GIT_NO_LAZY_FETCH=1`, so in a partial clone a missing commit fails fast instead of
starting a promisor fetch; fetch the PR's commits explicitly.

File content for context expansion is read from the local clone first, falling back to the
REST API when a revision isn't present locally.

## MVP limitations

This is the first Azure DevOps slice. Not yet supported:

- **Commit-subrange selection** requires both commits to be present in the local clone. Inline
  comments submitted from a subrange must be on a commit that is an Azure PR iteration head (one
  push); otherwise submit fails before posting anything. Comments on the old (left) side also
  need the range's parent to be the PR's common base or another iteration head. Select all
  commits, or comment on the new side, to work around it.
- **Outdated threads** — existing threads are never marked outdated, even after the lines
  they were left on change.
- **Draft reviews** — Azure DevOps has no draft-review primitive, so `:submit draft` behaves
  like Comment and posts immediately.
- **Older on-premises servers** — REST API 7.1 requires Azure DevOps Server 2022.1
  or newer. API requests use HTTPS on the default port; custom API ports and
  HTTP-only servers are not supported.

## Troubleshooting

- **"…needs either a PAT (set AZURE_DEVOPS_EXT_PAT) or the Azure CLI (`az`)."** — set a PAT
  (recommended) or install the Azure CLI and run `az login`.
- **PAT rejected** — check its expiry, organization or collection, the action's
  [required scope](#permissions), and your account's access. Browsing needs
  **Code: Read**; comment-only submission can add **Pull Request Threads:
  Read & write**, while votes and PR draft-state changes need **Code: Read &
  write**.
- **`AADSTS500011: The resource principal … was not found in the tenant`** — your tenant
  hasn't provisioned the Azure DevOps AAD app, so `az rest` can't get a token. Use a PAT
  (`AZURE_DEVOPS_EXT_PAT`) instead.
- **"Could not diff …in the local checkout."** — `git fetch origin` so the PR's base and
  source commits exist locally, then retry.
