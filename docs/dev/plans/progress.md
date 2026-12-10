# Progress

An agent's todo list, shown to the owner as **Progress**: a strip above the composer
while the agent has a plan, one card in the chat when a plan is created, and a short
update in the chat for each change. Items link to the agents and replies doing them
and to the changes holding their work; the owner replies to an item as to a message.

"Progress" is the only name the owner sees: apps, chooser, Telegram, Discord, docs,
skills, CLI help. Wire and Rust names (`TodoSnapshot`, `set_agent_plan`, `vendetta
agent plan`) stay.

This note is the contract for the server (the chat router after the messaging split:
`crates/chat-router`, `plugins/{app,telegram,discord}`) and the apps. `docs/protocol.md`
holds the worker's part: `crates/protocol/src/plan.rs`. The app wire is in
`docs/app-protocol.md` (Progress); the server is `crates/chat-router/src/progress.rs`.

## Items and links (done: worker)

`TodoItem {text, status, link?, change?}`, status `pending`, `in_progress`, `done`,
`blocked`, `abandoned`:

- `link`: who does it. A reference link exactly as `reference::link` writes it:
  `vendetta://conversation/HASH` (an agent's chat) or `…/HASH/reply/ANCHOR` (one reply).
- `change`: the change holding its work, `vendetta://page/diff/change-ID` (8 lowercase
  hex digits). Any status may carry one; the apps show it on done items at least.

Both are optional, omitted when absent, and checked by `TodoSnapshot::validate` (with
the 256-item and 64 KiB limits). Unknown fields are still refused.

`vendetta agent plan set` takes them as trailing words of an item, copied as printed:

```sh
vendetta agent plan set \
  "done:Fix login vendetta://conversation/4f1c…/reply/9a2e… vendetta://page/diff/change-ab12cd34" \
  "in_progress:Review the fix vendetta://conversation/b07d…" \
  "Ship it"
```

Only trailing `vendetta://` words are links, at most one of each kind; a link inside
the text stays text. A chat link in either case is lowercased. `-` reads JSON:
`[{text, status, link?, change?}]` or `{phases:[{name, items:[…]}]}`.

Harness lists (Claude Code's TodoWrite and TaskCreate/TaskUpdate through the Mod, OMP's
`todo` through its extension) carry no links: their tools have no such field, and the
readers send `{text, status}` only. Codex's `update_plan` is not read; a Codex agent
keeps Progress with `vendetta agent plan`. Whichever of the harness and `plan set`
wrote last shows (`crates/agents/src/agents/plans.rs`, unchanged).

## Derived by the server

`crates/protocol/src/plan.rs` derives, for the server to put on the wire:

- `TodoSnapshot::summary()`: counts per status, `total` (every item but abandoned
  ones), `now` (the first item in progress, list order across phases), `next` (the first
  pending item after `now`, else the first pending one), `last_done` (the last done item
  in list order).
- `compare(old, new)`: `Created`, `Replaced`, `Changed(changes)`, `Same`, or `Cleared`.
- `TodoSnapshot::matches(old)`: which old item each new item continues.

### Matching items

Harness lists have no item ids, so items match by text: trimmed, inner whitespace
collapsed, case folded. Each new item takes the first unmatched old item with that key,
so duplicates pair in order. Phase and position do not matter: a moved or regrouped
item is the same item. An item whose text changed is a removal and an addition.

The server gives each item an `id` (`1`, `2`, … within its plan, never reused), carried
to the item it continues in the next list; a new item gets the next number.

### Created, changed, replaced, cleared

The server compares each list the agent shows (`read_agent_todos`'s answer, as now)
with the last one it showed for that conversation and process:

| Comparison | When | Strip | Chat |
|---|---|---|---|
| Created | No list before (none yet, cleared, or a new conversation or process), one now | The new plan | The full card |
| Replaced | Both have items and fewer than half of the larger list's items match (`2 × matched < max(old, new)`) | The new plan, new `id` | The full card |
| Changed | Otherwise, an item added, removed, or of another status | Updated | A short update |
| Same | Same items and statuses: reordered, regrouped, renamed phases, links changed | Updated | Nothing |
| Cleared | A list before, none now | Gone | Nothing |

A plan has a server `id`, new on Created and Replaced, and a `rev` that grows with every
change the strip shows, across server restarts too. A new conversation or process of the
chat drops the plan as Cleared, then follows the rules above.

## App wire (done)

In `docs/app-protocol.md`, Progress: the types, the strip, the card and updates, and
replying to an item.

## Telegram and Discord

They have no strip. The same rules, their way:

- The card: its own message, `Progress 0/7` in bold, then each phase's name in bold and
  its items, one `mark text` line each, a linked item's text a link (Discord: the chat's
  channel or the reply's message; Telegram: the web link when `public_url` is set, else
  plain), a change as a trailing `changes` link when the web link exists
  (`<web base>#/p/diff/change-ID`, as the web client opens it). Sent silently.
- An update: one silent message, the plain update line; the newest update is edited in
  place as in the app.
- The running turn's progress message no longer holds the list (no todo footer).
- `/progress` (was `/todo`) in an agent's topic sends the full current list as the card
  shows it, `Progress 3/7`; in the Master's topic, the personal tasks as now. With no
  plan: "No Progress yet." With a harness that has no todo tool and no `plan set`: "This
  agent keeps no Progress." The app's `/progress` does the same.
- Replying to an item exists in the apps only.

## Fixtures (done)

`fixtures/app/progress-plan.json`, which the app plugin's fixture test builds by
playing the router over the hub: the frames, each step's strip, an item reply's prompt,
and the plan the CLI sets. The kit, web, and iOS tests, the web mock, and the protocol
and CLI tests read it.

## Open

- Whether an item's `link` may name several agents. One per item now.
