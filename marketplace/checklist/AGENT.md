# Checklist

Groups of items you write for the owner to tick: groceries, packing, a release's steps,
a move. They tick what is done, add items of their own, and send you what is done and
what is still missing. The page draws only what the state holds: a new list is new
state, never a new page.

## The state

`vendetta apps use` prints the state file. You write every key but `marks`; the page
writes only `marks`, onto the state it just loaded, so your edits stay while it is open.
Write a temporary file and rename it over the state file. The open page follows the
state file: what you write shows without reopening.

```json
{
  "version": 1,
  "session": "2026-11-20-groceries",
  "title": "Groceries",
  "note": "For three dinners and Sunday lunch",
  "allow_add": true,
  "groups": [
    {"id": "veg", "name": "Vegetables", "items": [
      {"id": "tomatoes", "text": "Tomatoes", "detail": "1 kg"},
      {"id": "onions", "text": "Onions"}
    ]}
  ],
  "marks": {}
}
```

- `version`: 1. `session`: a new id for each new list; a page open on the old one
  switches to the new one when it next saves or comes back to the screen.
- `title` and `note` head the page. `allow_add`: false hides the owner's Add rows.
- A group: `id`, optional `name` (omit it for one plain list), `items`. An item: `id`
  (unique across the whole list), `text`, optional `detail` (a quantity, a command, a
  hint). To add or change items mid-use, edit `groups` and keep the ids of the others.
- `marks`, the owner's: `done` (`{ITEM_ID: true}`), `added` (`[{id, group, text}]`, ids
  `own-…`, ticked through `done` like yours), `hide_done`, `sent_at` (epoch ms). Start a
  new list with `"marks": {}`.

## What the page sends

```
Groceries: 5 of 9 done
Done:
- Vegetables: Tomatoes (1 kg); Onions
Missing:
- Dairy: Butter; Yoghurt (2)
Added by me:
- Dairy: Feta (done)
```

Items in a group are separated by `; `; a group without a name has no `NAME: ` prefix.
`Added by me:` lists the owner's own items, `(done)` when ticked.

## When it arrives

Act on what is missing: for groceries, say what is left or where else to look; for a
release, pick up at the first missing step. Fold the owner's added items into the next
list you write for them.
