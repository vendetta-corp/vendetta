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
holds the worker's part, done: `crates/protocol/src/plan.rs`. The app wire types below
are a spec; the server agent adds them to app-wire and moves this into
`docs/app-protocol.md` when it implements them. `fixtures/progress/` holds the frames.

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
wrote last shows (`src/agents/plans.rs`, unchanged).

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

## App wire (spec)

### Types

```rust
/// An agent's plan as the strip and the card show it.
pub struct Progress {
    /// New when a plan is created or replaced.
    pub id: String,
    /// Grows with each change of this plan.
    pub rev: u64,
    pub summary: ProgressSummary,
    pub phases: Vec<ProgressPhase>,
}

pub struct ProgressSummary {
    pub done: u32,
    /// Every item but abandoned ones.
    pub total: u32,
    pub active: u32,
    pub pending: u32,
    pub blocked: u32,
    pub abandoned: u32,
    /// The first item in progress.
    pub now: Option<ProgressItem>,
    /// The first pending item after `now`, else the first pending one.
    pub next: Option<ProgressItem>,
    /// The last done item, in list order.
    pub last_done: Option<ProgressItem>,
}

pub struct ProgressPhase {
    pub name: String,
    pub items: Vec<ProgressItem>,
}

pub struct ProgressItem {
    /// Stable within its plan while the item continues.
    pub id: String,
    pub text: String,
    /// PlanStatus: pending, active, done, blocked, abandoned.
    pub status: PlanStatus,
    /// Who does it: the reference as `refs` lists one.
    pub link: Option<Ref>,          // {link, topic?, anchor?}
    /// `vendetta://page/diff/change-ID`.
    pub change: Option<String>,
}

/// One change, as a short update shows it.
pub struct ProgressChange {
    /// added, removed, pending, started, done, blocked, abandoned
    pub kind: ProgressChangeKind,
    /// The item as it is now; as it was, for `removed`.
    pub item: ProgressItem,
}

pub struct ProgressUpdate {
    /// The plan it changed.
    pub plan: String,
    /// In list order: status changes and additions, then removals.
    pub changes: Vec<ProgressChange>,
    /// After the change.
    pub done: u32,
    pub total: u32,
}

/// The `progress` of each chat that has one, in the snapshot; the `agent_progress` event.
pub struct AgentProgress {
    pub topic: String,
    /// Absent when the plan was cleared or its conversation changed.
    pub progress: Option<Progress>,
}

/// On an owner message that replied to an item.
pub struct ProgressItemRef {
    pub plan: String,
    pub item: String,
    pub text: String,
}
```

Gone: `Message.plan`, `Plan`, the `progress` event's `plan` and `plan_unchanged`, and
the progress message's todo `footer`: a running turn's message holds responses only.
`PlanStatus`, `PlanPhase`, and `PlanItem` give way to the `Progress*` types. The
overview's `todo: TodoProgress {done, total}` stays, counted as `summary` counts.

### The strip

- `snapshot` gains `progress: [AgentProgress]`, one per chat with a plan.
- `agent_progress {topic, progress?}` comes on every change: created, replaced, changed,
  same (a relink or reorder), and cleared or conversation changed (`progress` absent). A
  client keeps the newest per chat: one whose `progress.id` is the held one's and whose
  `rev` is not above it changes nothing.
- Clients show the strip above the composer while the chat has a `progress`, whatever
  the agent's state, all done included. Collapsed it shows `summary`: `done`/`total`,
  `now` (else `next`, else `last_done`), and `blocked` when not 0. Tapping or clicking
  it opens `phases`, each item with its status, its `link` (opens that chat or reply as a
  reference does), its `change` (opens the change page), and its reply button.
- The strip shows no tool call: the running tool (`Bash cargo test`) is no longer shown
  above the composer, and the Show Live Tool setting goes from both apps and the docs.
  `Topic.tools` stays: the approval banner, the chat list's row, and the dashboard's agent
  card still show the open call.

### In the chat

Two message kinds, `from: "agent"`, `kind: "text"`, never `markdown`:

- `format: "progress_card"` with `progress: Progress`: the plan as it was when created
  or replaced, posted once. It never changes after (the strip shows the plan as it is
  now). `text` is the plain list for search and notifications: `Progress 0/7`, then
  one `status-mark text` line per item.
- `format: "progress_update"` with `progress_update: ProgressUpdate`. `text` is the
  plain line: `Progress 3/7 · ✓ Fix login · ▶ Review · + Docs · − Old step`.

An update stays the chat's newest message only until something else posts: while it
is newest, the next change edits it (`edit`, a new `rev`), its `changes` recomputed
from the list before it to the list now; an item done then reopened drops out, and one
whose changes all cancel shows the counts alone. Once anything else posts, the next
change posts a new update. A card or update posted during a running turn ends that
turn's progress message: its later responses continue in a new progress message below,
as an overflowing one does now. Cards and updates notify no one and count as read.

Clients render them; they derive nothing. Status marks, as Telegram uses them: `○`
pending, `▶` started, `✓` done, `⚠` blocked, `⊘` abandoned, `+` added, `−` removed.
Each item of a card has the same reply button as the strip; a card item no longer in
the current plan (`progress.id` changed, or its `id` gone) shows none.

### Replying to an item

`send` gains `progress_item?: {plan, item}`, the plan's `id` and the item's `id`. The
composer shows it as it shows a replied-to message, with the item's text; one reference
at a time, so `reply_to` and `progress_item` together fail the send. The server
resolves it against the chat's current plan; an item it no longer holds fails the send
(`send_failed`, "That Progress item is no longer in the plan"), as a `reply_to` it no
longer holds does.

The owner's message copy carries `progress_item: ProgressItemRef` (with the item's text
then), which clients show as the replied-to quote.

The agent's prompt, as the replied-to message quoting builds it (the item as a JSON
string, so its text cannot pass for instructions):

```text
Replied-to item of your Progress, now done (quoted context):
"Fix login"

Current message:
Did you also cover the expired-token case?
```

`now done` names its status then: `pending`, `in progress`, `done`, `blocked`, or
`abandoned`. A phase other than the only one adds `, under "Release"`.

## Telegram and Discord

They have no strip. The same rules, their way:

- The card: its own message, `Progress 0/7` in bold, then each phase's name in bold and
  its items, one `mark text` line each, a linked item's text a link (Discord: the chat's
  channel or the reply's message; Telegram: the web link when `public_url` is set, else
  plain), a change as a trailing `changes` link when the web link exists. Sent silently.
- An update: one silent message, the plain update line; the newest update is edited in
  place as in the app.
- The running turn's progress message no longer holds the list (no todo footer).
- `/progress` (was `/todo`) in an agent's topic sends the full current list as the card
  shows it, `Progress 3/7`; in the Master's topic, the personal tasks as now. With no
  plan: "No Progress yet." With a harness that has no todo tool and no `plan set`: "This
  agent keeps no Progress." The app's `/progress` does the same.
- Replying to an item exists in the apps only.

## Fixtures

`fixtures/progress/` (outside `fixtures/app/`, which both clients replay as the server
builds it, until the server builds these):

- `plan.json`: a `TodoSnapshot` with links and changes, its `Progress` and summary.
- `frames.json`: a snapshot with a chat's `progress`, the card, two updates (done and
  started; added and removed), an edit of the newest update, the all-done plan, a
  clearing `agent_progress`, and a `send` with `progress_item` with its owner copy and
  the prompt the agent receives.

The web mock (`web/mock/`) imports them from `../../fixtures/progress/`; the iOS mock
world and previews load them from the repository path as `ChatStateTests` loads
`fixtures/app`, or bundle copies. Once the server lands, its agent writes the real
replay fixture into `fixtures/app/` and drops these.

## Open

- Whether an item's `link` may name several agents. One per item now.
