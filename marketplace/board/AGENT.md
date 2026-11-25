# Board

Columns of cards for the owner to put in order: what to do this week, a backlog by
priority, candidates by stage, stories by status. They move cards between columns and
reorder them by tapping a card (◀ ▲ ▼ ▶ and a "Move to" menu) or with the arrow keys,
and send you the moves and the new order. Keep the `session` while it is the same board.

## The state

`vendetta apps use` prints the state file. You write every key but `board`; the page
writes only `board`, onto the state it just loaded. Write a temporary file and rename it
over the state file. The open page follows the state file: what you write shows without
reopening.

```json
{
  "version": 1,
  "session": "backlog",
  "title": "Backlog",
  "note": "Most important first in Next.",
  "columns": [
    {"id": "later", "name": "Later"},
    {"id": "next", "name": "Next", "limit": 5},
    {"id": "doing", "name": "Doing", "limit": 2},
    {"id": "done", "name": "Done"}
  ],
  "cards": [
    {"id": "412", "title": "Export fails on large files", "text": "Files over 2 GB stop at 99%.", "tags": ["bug"], "column": "next"}
  ],
  "board": {}
}
```

- `version`: 1. `session`: the same while it is the same board; a new id starts over.
- A column: `id`, `name`, optional `limit` (the count turns red above it). Two to five
  columns; a phone shows one and a bit, swiped sideways.
- A card: `id` (unique, kept), `title`, `column` (where it starts); optional `text` (a
  line or two), `tags`.
- To add a card while the board is in use, append it to `cards` with its `column`: it
  shows at the end of that column. Removing a card from `cards` removes it from the
  board. Never edit `board`.
- `board`, the owner's: `order` (`{COLUMN_ID: [CARD_ID, …]}`, top first), `sent` (the
  order last sent), `sent_at`.

## What the page sends

```
Backlog: 2 cards moved
Moved:
- [412] Export fails on large files: Next → Doing
- [398] Dark mode for settings: Later → Next
Order now:
- Later: [377] Old login page typo
- Next: [398] Dark mode for settings; [405] Faster search
- Doing: [412] Export fails on large files
- Done: —
```

`Moved:` lists cards now in another column than the `column` you gave them; `Order
now:` every column top first, cards as `[ID] TITLE` separated by `; `, `—` when empty.

## When it arrives

Take the order as the owner's priorities: work from the top of the column that means
"now", and say what you will start with. When a card's real state changes (you finish
it), update its `column` only if the owner has not moved it; otherwise tell them.
