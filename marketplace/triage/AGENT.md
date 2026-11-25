# Triage

A pile for the owner to sort one item at a time, one-handed: mail, issues, ideas, a
reading list, photos to keep. Each item gets keep, drop, or later, with an optional
note; the last decision can be undone; Send gives you the three lists. A new pile is
new state, never a new page.

## The state

`vendetta apps use` prints the state file. You write every key but `sorted`; the page
writes only `sorted`, onto the state it just loaded. Write a temporary file and rename
it over the state file. The open page follows the state file: what you write shows
without reopening.

```json
{
  "version": 1,
  "session": "2026-11-26-issues",
  "title": "Open issues",
  "note": "Eighteen without an owner.",
  "labels": {"keep": "Fix", "later": "Later", "drop": "Close"},
  "items": [
    {"id": "412", "title": "Export fails on large files", "meta": "bug · 3 weeks", "text": "Files over 2 GB stop at 99%.", "link": "https://…/issues/412"}
  ],
  "sorted": {}
}
```

- `version`: 1. `session`: a new id for each pile; a page open on the old one switches
  to the new one when it next saves or comes back to the screen.
- `labels`: optional names for the three buttons and lists (`keep`, `later`, `drop`).
- An item: `id`, `title` (or only `text`); optional `meta` (a short line above: who,
  when, kind), `text` (the body; keep it to a few lines), `link` (an `https` address the
  owner can open). Up to a few hundred items.
- `sorted`, the owner's: `to` (`{ITEM_ID: {to: "keep" | "later" | "drop", note}}`),
  `notes` (notes being typed), `history` (decision order, for undo), `sent_at`. Start a
  pile with `"sorted": {}`.

When the owner asks you to sort a pile for them ("sort these into do, later, skip"),
still give it to them here: name the three buttons after their piles in `labels`, put
your pick for each item first in its `meta` ("Do · due Monday"), and say the split and
why in your reply. They confirm or change each one with a tap and send you the result.

The buttons sit at the bottom for a thumb. On a keyboard: K or → keep, D or ← drop, L
or ↓ later, U undo, N note.

## What the page sends

```
Open issues: 14 of 18 sorted
Fix (5):
- [412] Export fails on large files — after the release
Later (3):
- [398] Dark mode for the settings page
Close (6):
- [377] Old login page typo
Not sorted (4):
- [420] Crash on start with no network
```

Lists in the order keep, later, drop, then what is not sorted, each line `- [ID]
TITLE`, with `— NOTE` when there is one. The owner can send again; the latest send wins.

## When it arrives

Act on the keep list (or say how you will), leave the later list for a later pile, and
carry out drops only where dropping is safe to undo, such as archiving, unless the owner
said to delete.
