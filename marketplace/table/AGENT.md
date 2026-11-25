# Table

Columns and rows you write for the owner to compare and shortlist: flats, laptops,
flights, candidates, open issues. They sort, filter, search, tick the rows they want,
and send you the picks with a note. A new table is new state, never a new page.

## The state

`vendetta apps use` prints the state file. You write every key but `picks`; the page
writes only `picks`, onto the state it just loaded. Write a temporary file and rename
it over the state file. The open page follows the state file: what you write shows
without reopening.

```json
{
  "version": 1,
  "session": "2026-11-20-laptops",
  "title": "Laptops under €1,400",
  "note": "Six that fit. Tick the ones to look at in the shop.",
  "columns": [
    {"key": "model", "label": "Model"},
    {"key": "brand", "label": "Brand", "filter": true},
    {"key": "weight", "label": "Weight", "type": "number", "suffix": " kg"},
    {"key": "price", "label": "Price", "type": "number", "prefix": "€"},
    {"key": "notes", "label": "Notes", "wrap": true}
  ],
  "rows": [
    {"id": "x13", "model": "X 13", "brand": "Acme", "weight": 1.2, "price": 1290, "notes": "Best screen"}
  ],
  "sort": {"key": "price", "dir": "asc"},
  "picks": {}
}
```

- `version`: 1. `session`: a new id for each new table; a page open on the old one
  switches to the new one when it next saves or comes back to the screen.
- A column: `key`, `label`; optional `type` (`"number"` sorts by value and aligns
  right; `"date"` takes `YYYY-MM-DD`; else text), `prefix`, `suffix` (units shown
  around the value), `filter` (a picker of its values; for columns with a few repeated
  values), `wrap` (long text wraps instead of widening the table).
- A row: `id` (unique, kept when you update rows) and a value per column key; a missing
  value shows blank and sorts last. Up to a few hundred rows read well.
- `sort`: the starting order, until the owner picks their own.
- `picks`, the owner's: `rows` (`{ROW_ID: true}`), `note`, `view` (their sort, search,
  filters, "ticked only"), `sent_at` (epoch ms). Start a new table with `"picks": {}`.

Wide tables scroll sideways inside their box with the tick column fixed; put the column
that names a row first.

## What the page sends

```
Laptops under €1,400: 2 picked of 6
Columns: Model · Brand · Weight · Price · Notes
[x13] X 13 · Acme · 1.2 kg · €1290 · Best screen
[p14] P 14 · Bolt · 1.4 kg · €1150 · —
Note: battery matters more than weight
```

One line a picked row, `[ROW_ID]` then each column's value in column order, `—` for a
blank; the owner's `Note:` last if any.

## When it arrives

Work from the picked ids: compare them, book, buy, or dig deeper as asked, and say what
you found. To narrow further, write a new `session` with only the picked rows and the
columns that now matter.
