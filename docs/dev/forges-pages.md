# Forges: pages

The `forges` page and each item's ([Forges](forges.md)), built in `plugins/forges/src/page.rs`.

## Page `forges`

- Contribution `forges` (`nav`, "Issues"), `badge` the owner's open items,
  `on_demand: ["item-"]`.
- `open` and `closed` drop their oldest rows past `LIST_BYTES`, since a node is ≤ 16 KiB.
- Each `item:KEY` row opens `item-HASH` and carries New agent, Send to agent, and Copy link
  as `actions`, the same `on`s as the item page's buttons.
- `refresh` → `{action: "refresh"}`; a failing host or repo is an `alarm` notice.

Item page `item-HASH` (on request): the buttons, then description and comments. `draft` names the
item and its link, so the owner types the ask after it. Text lines are one `text` node each (an app may draw newlines as spaces), code
fence lines `mono`.

## Item detail

- Description and latest comments, oldest first, as plain text by `plain_text`, Markdown kept
  as written.
- Asked when an item page opens (`UiWanted`); the fetch thread reads it before its next
  repo. Reread on open after 2 min (15 s after a failure) and whenever the item's
  `updated_ms` changes while the page is kept.
- Memory only: never in the cache.

## Per surface

Every client must support the routes this page uses: `{copy}`, `new_agent.draft` (project
preselected), and `forward` (pick a live agent, draft after any existing one), plus row
`actions`.
