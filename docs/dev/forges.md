# Forges

Issues and pull requests from GitHub, GitLab, and Forgejo as a [plugin page](plugin-ui.md)
beside the Overview, open pulls with their CI and review: filtered by project, kind, state,
label, and whether they are the owner's;
copied, sent to an agent, or made into a new agent's first message.

## Pieces

| Where | What |
|---|---|
| `crates/forge` (`vendetta-forge`) | `Item` and its words (`key`, `reference`, `kind_word`, `mine`, `draft`), `PullStatus`, the `Forge` trait, `parse_remote`, the refresh policy (`poll`), and `fake::Fake`. No HTTP. |
| `plugins/forges` (`vendetta-forges`) | Config, projects ↔ repos (`projects.rs`), the fetch thread, the cache on disk (`cache.rs`), the pages (`page.rs`), Refresh, item pages on request. One provider module per forge: `github.rs`, `gitlab.rs`, `forgejo.rs`, each `impl Forge`, made in `main.rs`'s `make`. |
| `plugins/github` | Keeps the github.com connection (device flow, `github/account.json`). Serves service `github`, method `token` (callers `plugin`; it refuses any caller but plugin `forges`): `{token, host, account}`. |

Who holds which token: GitLab and Forgejo tokens are loaded by `vendetta-forges` from
`token` (`{command}` or `{env}`, a `vendetta_credentials::TokenSource`; or `{secret}`, read
with `secret_config {path: ["hosts", "N", "token"]}`, N the host's index; the worker does not
serve `secret_config` yet, so such a host shows "Couldn't read it" until it does) and kept in its
memory: on first use, and again after a `401`. A host without `token` is not read, except
GitHub: it asks the github plugin's `token` service, on a connection of its own, on first use
and after a `401` (each minute while it fails, as any login), and never stores it. The
plugin must serve the same host; its own `api` setting is not followed (set the forges
host's `api` for a stand-in). No token, header, or response body reaches a log, the page, or
state. Each person's worker runs its own copy with their own connections.

## Config

```toml
[plugins.forges]
# fake = true                  # sample items on git.example.dev, one repo per project

[[plugins.forges.hosts]]
kind = "github"                # github.com through the github plugin's connection

[[plugins.forges.hosts]]
kind = "forgejo"               # or "gitlab" (host defaults to gitlab.com)
host = "git.example.com"
token = { command = ["/home/you/bin/forge-token"] }   # or { env = "NAME" }
# api = "https://git.example.com/api/v1"           # default by kind, below
# repos = ["me/notes"]         # besides those the projects' remotes name
```

API defaults: GitHub `https://api.github.com` (`https://HOST/api/v3` for another host),
GitLab `https://HOST/api/v4`, Forgejo `https://HOST/api/v1`. Only `https` (`http` on
loopback, for tests).

## Items

`Item {forge, repo {host, path}, number, kind (issue|pull), state (open|closed|merged), title,
author, assignees, labels, url, updated_ms, draft, status?}`. Its key is `HOST/PATH:KIND:NUMBER`.
`status` (open pulls only) is `PullStatus {checks? (pending|passed|failed), review? (approved|
changes_requested|required), reviewers}`, `reviewers` those asked who have not yet answered.
`mine(account)` is `assigned`, `authored`, and/or `review` (in `reviewers`), logins compared
without case.

`Forge`: `kind()`, `host()`, `account()` (the token's login), `detail(item)` (below),
`list(repo, query, etag)` → `Listing::Items {items, etag}` or `NotModified`, or a `ForgeError`
(`Unauthorized`, `RateLimited {retry_at_ms}`, `NotFound`, `Other`), and `pulls(repo, numbers)` →
each open pull's `PullStatus` by number. A list returns every open item and those
closed or merged since `query.closed_since_ms` (30 days), newest first, at most
`query.limit` (100) of each kind, following pages until then. Per forge:

- GitHub: `GET /repos/P/issues?sort=updated&direction=desc&per_page=100` with
  `state=open`, and `state=closed&since` (the window's first day; issues and pulls together; pulls carry
  `pull_request`, `pull_request.merged_at` makes `merged`, `draft`); `limit` of each kind
  from the two.
- GitLab: `GET /projects/URLENCODED_P/issues` (`state=opened`; `state=closed&updated_after`)
  and `/merge_requests` (`state=opened`; `state=all&updated_after`, the open ones dropped),
  `order_by=updated_at&sort=desc&per_page=100`; MR `state` `merged`; `draft`.
- Forgejo: `GET /repos/P/issues?type=issues|pulls&limit=50` (its page cap), `state=open` and
  `state=closed&since` (the window's first day, so the URL keeps its ETag all day); `pull_request.merged`; `pull_request.draft` or a `WIP:` title.

### CI and review (`pulls`)

CI and reviews move without moving a pull's `updated_at`, so after every successful listing
(a `304` too) of a repo with open pulls, at most `MAX_PULL_STATUSES` (50, newest first), the
fetch thread asks `pulls`; a repo with none costs nothing. A failure keeps the last statuses
(a rate limit delays the repo's next read), never fails the listing, and is logged.

| Forge | Requests per repo read | Cost |
|---|---|---|
| GitHub | One GraphQL `POST /graphql` (`/api/graphql` on Enterprise): open `pullRequests(first: 50)` with `reviewDecision`, `reviewRequests` (users), and the last commit's `statusCheckRollup` (check runs and statuses together). | About 2 points of the 5,000/h GraphQL budget, apart from REST's: 64 repos every 5 min is at most ~1,500/h. GraphQL has no `304`. |
| GitLab | One GraphQL `POST /api/graphql`: `mergeRequests(iids)` with `headPipeline.status`, `approved`, `approvedBy`, `detailedMergeStatus` (`REQUESTED_CHANGES`, `NOT_APPROVED`), `reviewers`. | One request; GitLab 15.6 or later. |
| Forgejo | `GET /repos/P/pulls?state=open&sort=recentupdate&limit=50` with its ETag (`requested_reviewers`, `head.sha`); per pull `GET /commits/SHA/status` until it finishes (a finished commit is kept), and `GET /pulls/N/reviews?limit=50` when the pull's `updated_at` moved. | 1 request (`304` when unchanged) plus one per pull with CI running or new. |

Words: GitHub's rollup `SUCCESS` passed, `FAILURE`/`ERROR` failed, `PENDING`/`EXPECTED` pending;
`reviewDecision` as is. GitLab's pipeline `SUCCESS` passed, `FAILED`/`CANCELED` failed,
`SKIPPED` none, others pending; approved only with an approver (with no rules `approved` is
always true); approvers drop out of `reviewers`. Forgejo's combined state `success`/`warning`
passed, `failure`/`error` failed, else pending, none with no statuses; each reviewer's last
undismissed `REQUEST_CHANGES` or `APPROVED` decides (any change request wins), else
`required` while someone is asked.

GraphQL goes only to the REST base's own origin. Its `errors` with no `data` fail
(`RATE_LIMITED` → `RateLimited`).

### Lists

GitLab and Forgejo have no sort that puts closed items after open ones, so each kind is two
lists: every open one, then those closed in the window. Each list pages up to `limit`. Every
list's first page is asked with its own ETag; when all answer `304` the listing is
`NotModified`, else a `304`'d list is read again in full. The listing's `etag` is the lists'
ETags joined by newlines, kept only when every list fit in one page (`http.rs`,
`read_chains`). After `account()` fails it answers the same error for a minute.

Each request has a 20 s timeout, `Authorization: Bearer TOKEN`, and a `User-Agent:
vendetta-forges`, and follows no redirect. 429, or 403 with `Retry-After` or a remaining count
of `0`, → `RateLimited` (until `Retry-After` seconds, else `X-RateLimit-Reset`/`RateLimit-Reset`:
epoch seconds, or seconds from now when small). Another 403, 404, 410 → `NotFound`; 401 →
`Unauthorized`.

## Item detail

`detail(item)` → `Detail {body, comments, comment_count}`: the description and the latest 20
comments (`Comment {author, created_ms, text}`), oldest first, so the newest is last.
`plain_text` makes each plain: HTML comments (template hints) and control characters dropped,
at most one blank line in a row, the description cut at 4,000 characters and a comment at
1,500 with "…"; Markdown stays as written. Per forge:

- GitHub: `GET /repos/P/issues/N` (`body`, `comments`), then `…/comments?per_page=100&page=K`,
  the last page by the count, and the one before when the last holds fewer than 20.
- GitLab: `GET /projects/P/issues/IID` or `/merge_requests/IID` (`description`,
  `user_notes_count`), then `…/notes?sort=desc&order_by=created_at&per_page=100`, `system`
  notes (GitLab's events) left out.
- Forgejo: `GET /repos/P/issues/N` (`body`, `comments`; pulls too), then `…/comments` (all).

The comments list is asked only when the count is above 0. Opening an item page (`UiWanted`)
asks for its detail; the fetch thread reads it before its next repo (a page waits at most one
repo's read). It is kept with the item page (at most 32), read again on an open 2 min after the
last read (15 s after a failure), and while the page is kept, whenever its item's `updated_ms`
changes. It is memory only: never in the cache on disk.

## Refresh and rate limits (`poll`)

- One fetch thread reads repos one at a time, each every 5 min, conditional on its last
  ETag, so an unchanged repo costs a `304` (free on GitHub's limit).
- A host's login (`account`) is asked for first; while it fails, its repos wait and it is
  asked again each minute; once it answers, its repos are read at once.
- An item whose `url` is not an https link (`web_link`) is dropped.
- A failure backs off from 1 min, doubling to 1 h; a rate limit waits for its reset.
  `Unauthorized` asks for the account (and GitHub's token) again. `NotFound` empties it.
- Refresh (the page's button) reads every repo not read in the last 30 s and not backing
  off, and reads the projects' remotes again (else every 10 min, every 15 s while no project
  has a repo). `list_tmux_sessions` is asked on a connection of its own: one opened before the
  tmux host started never lists its sessions.
- At most 64 repos, and 1,500 rows or 1.5 MiB of them on the page (open items first).

## Cache on disk (`cache.rs`)

`forges/cache.json` in the person's state folder (0600, written whole to a `.tmp` and
renamed, by its own thread, at most every 30 s after a change, and on exit): `version`, each
host's login, and each repo's items, ETag, and last read. No token, body, or comment; at most
8 MiB, else not written. On start it is loaded and published before the first read; each repo
is read again 5 min after its cached read, with its ETag, so a `304` keeps the cached items.
A file of another version, larger than the limit, a link, or bad is ignored; items whose
link is not https or whose repo differs are dropped. Cached repos no project names are
dropped once the terminal host has listed its sessions.

## Projects and repos

Projects are `list_tmux_sessions`' `{tmux_session_name, cwd}`, asked on a new connection each
time (and every 15 s while none has a repo), the list New agent offers, so the item's
project is a name `new_agent` takes. Each folder's remotes (`git config --get-regexp
'^remote\..*\.url$'`, 5 s, `origin` first) go through `parse_remote` (https, `ssh://`,
`git@HOST:PATH`, ports and credentials dropped, GitLab subgroups kept). A repo two
projects name goes to the first by name. Only repos on a configured host are read;
`repos` adds more, with no project.

## Page `forges`

Contribution `forges`: `nav`, "Issues", `list`, `order` 20, both modes, `badge` the open items
that are the owner's; `on_demand: ["item-"]`.

| Key | Node |
|---|---|
| `top` | `stack`: `head`, `filters`, `notices`, `open`, `closed` |
| `head` | `header` "Issues and pull requests", subtitle "12 open · 3 yours", search, trailing `refresh` |
| `refresh` | `button` "Refresh", ghost, `{action: "refresh"}` → notice "Refreshing" |
| `filters` | `filter_bar`: `project` (chips, with `project`), `kind` (`issue`, `pull`), `state` (`open`, `closed`, `merged`), `mine` "Role" (`assigned`, `authored`, `review` "Review requested"), `label` "Label" (menu: the 30 most used labels on the page, by name) |
| `notices` | `list` `notices` of `notice:N`: a host or repo that failed, in words, `alarm`, → settings |
| `open`, `closed` | `list`s "Open" and "Closed in the last 30 days" of `item:KEY`, newest first |
| `item:KEY` | `row`: kicker `PATH #12` (`!12` for an MR), title, spans (kind word, Draft, state when not open, CI, review, author, age), `project`, `muted` when not open, facets `project`, `kind`, `state`, `mine`, `label`, search title/path/reference/author, `{page: "item-HASH"}`, `actions` New agent, Send to agent, Copy link (the item page's `on`s below) |

CI spans: "Checks passed" `ok`, "Checks failed" `alarm`, "Checks running" faint. Review:
"Approved" `ok`, "Changes requested" `alarm`, "Review required" `ask`.

Page `item-HASH` (built on request, at most 32): `header` (title; "PR #12 in me/app ·
Open"), a caption (author, assignees, labels, CI, review), a row of buttons, then the detail:

| Key | Does |
|---|---|
| `new` | "New agent", primary: `{navigate: {new_agent: {project?, draft}}}` |
| `forward` | "Send to agent": `{navigate: {forward: {draft}}}` |
| `copy` | "Copy link": `{copy: URL}` |
| `open` | "Open": `{url: URL}` |

| Key | Node |
|---|---|
| `detail` | until read, caption "Loading the description and comments…"; after a failure, the same with `alarm` and why |
| `body` | `section` "Description": `body:N` `text`s, one a line (an app may draw a node's newlines as spaces), blank lines dropped, a code fence's lines `mono`, at most 80; else `body:none` "No description" |
| `comments` | `section` "Comments": `comments:more` "The latest 20 of 45" when cut, or `comments:none` "No comments"; `c:N` a `stack` of `c:N:by` (`row`: author, an age span) and its `c:N:M` lines (at most 30) |

`draft` is `Issue #12 in me/app: TITLE\nURL\n\n`: the owner types the ask after it.

## Per surface

New in [plugin UI](plugin-ui.md) for this page; every client also draws the page itself with
what it has.

- **iOS** (reference): `{copy}` (UIPasteboard, a "Copied" toast); `new_agent.draft` in the New
  agent sheet's first message, project preselected; `forward`: a sheet of live agents (the
  chat list's, searchable), the chosen chat opens with `draft` in its composer after any draft.
  Item pages draw as documents (buttons in a row, wrapping on a phone).
- **Web**: the same, `navigator.clipboard`; `forward` as a dialog of live chats. A row's
  `actions`: a trailing ⋯ menu, also on right-click.
- **Chooser**: `{copy}` through OSC 52 plus a status line; `new_agent.draft` prefills the
  first prompt of its new-agent flow; `forward`: its agent picker, then a prompt line
  prefilled with `draft`, sent with `send_message` on Enter. Add `forward` to `ROUTES`. A focused row's
  `actions`: its actions menu (`a`, Menu, Shift+F10, or right-click), the hint naming it.

## Validation

`cargo test -p vendetta-forge -p vendetta-forges` (in the workspace run). `tests/forges.py`:
an owned worker, the real plugin, and a loopback stand-in per forge's API (`FORGES`, one
`StandIn` subclass each): items on the page with their project, the token and User-Agent
sent, item pages' drafts and links, each forge's item detail (GitLab's system notes left out),
open pulls' CI and review spans and `review` in `mine`
(GraphQL stand-ins for GitHub and GitLab, Forgejo's statuses and reviews), the Label facet,
`304` reuse on Refresh (Forgejo's finished CI and unmoved reviews not asked again), a `429`
noticed and backed off, no token in the log, and a restart with the stand-ins down and the
plugin killed showing every item, CI and review included, from the cache (no token,
description, or comment in it). Mapped to `plugins/forges/**`, `crates/forge/**`, `plugins/github/**`;
the surfaces' own: `tests/tmux_pages.py`, web `bun run test`/`e2e`, `ios/scripts/kit-test.sh`
and `isim`.

## Follow-ups

Webhooks in place of polling (CI and reviews especially); team review requests in `mine`; review comments and Markdown
drawn as such on the item page; a default filter (open only); repos of people's shared projects.
