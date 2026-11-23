# Forges: pages

The `forges` page and each item's, and how each client draws them. The plugin, its
forges, and its refresh: [Forges](forges.md).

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
| `open`, `closed` | `list`s "Open" and "Closed in the last 30 days" of `item:KEY`, newest first; each names at most 15 KiB of keys, so a long one drops its oldest rows (a node is at most 16 KiB) |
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

## Per surface

New in [plugin UI](plugin-ui.md) for this page; every client also draws the page itself with
what it has.

- **iOS** (reference): `{copy}` (UIPasteboard, a "Copied" toast); `new_agent.draft` in the New
  agent sheet's first message, project preselected; `forward`: a sheet of live agents (the
  chat list's, searchable), the chosen chat opens with `draft` in its composer after any draft.
  Item pages draw as documents (buttons in a row, wrapping on a phone).
  A list row's actions: a trailing `⋯` menu, the same menu on a long press.
- **Web**: the same, `navigator.clipboard`; `forward` as a dialog of live chats. A row's
  `actions`: a trailing ⋯ menu, also on right-click.
- **Chooser**: `{copy}` through OSC 52 plus a status line; `new_agent.draft` prefills the
  first prompt of its new-agent flow; `forward`: its agent picker, then a prompt line
  prefilled with `draft`, sent with `send_message` on Enter. Add `forward` to `ROUTES`. A focused row's
  `actions`: its actions menu (`a`, Menu, Shift+F10, or right-click), the hint naming it.
