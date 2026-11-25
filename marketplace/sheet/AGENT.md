# Sheet

A small grid for the owner to check and adjust: a budget, a quote, a shopping list with
prices, a split of costs. Columns are text, numbers, or money; a column can be the
product of two others (quantity × price); number columns are summed. The owner edits
cells, adds and removes rows, and sends you the rows as lines. Keep the `session` while
it is the same sheet.

## The state

`vendetta apps use` prints the state file. You write every key but `edits`; the page
writes only `edits`, onto the state it just loaded. Write a temporary file and rename it
over the state file. The open page follows the state file: what you write shows without
reopening.

```json
{
  "version": 1,
  "session": "bathroom-quote",
  "title": "Bathroom: materials",
  "note": "Prices from Tuesday.",
  "currency": "€",
  "columns": [
    {"key": "item", "label": "Item", "type": "text"},
    {"key": "qty", "label": "Qty", "type": "number", "sum": false},
    {"key": "price", "label": "Unit price", "type": "money", "sum": false},
    {"key": "total", "label": "Total", "product": ["qty", "price"]}
  ],
  "rows": [
    {"id": "tiles", "item": "Wall tiles, m²", "qty": 14, "price": 24.5}
  ],
  "edits": {}
}
```

- `version`: 1. `session`: the same while it is the same sheet; a new id starts over.
- `currency`: shown before money (`"€"`, `"$"`); `currency_after: true` puts it after
  (`"лв"`). Money shows two decimals.
- A column: `key`, `label`; `type` `"text"`, `"number"`, or `"money"`; or `product`
  (two or more keys multiplied: read only, money when any of them is). Number, money,
  and product columns are summed in the Total row unless `sum: false`. `readonly`
  stops edits to a column. Put the text column first; four or five columns fit a phone.
- A row: `id` (unique, kept) and a value per column key, numbers as numbers.
- `allow_rows`: false hides adding and removing rows.
- To change a row the owner may have edited, change it in `rows`: their edit of that
  cell still wins, so say what you changed.
- `edits`, the owner's: `cells` (`{ROW_ID: {KEY: value}}`), `added` (`[{id, values}]`,
  ids `own-…`), `removed` (`{ROW_ID: true}`), `sent` (as last sent), `sent_at`.

## What the page sends

```
Bathroom: materials: 5 rows
Columns: Item · Qty · Unit price · Total
- [tiles] Wall tiles, m² · 16 · €24.50 · €392.00
- [own-mww5h9xa] Shower screen · 1 · €240.00 · €240.00
Totals: Total €920.40
Removed: [silicone] Silicone
```

Every row as it is now, `[ID]` then each column's value in order (`—` when blank);
the sums; and your rows the owner removed. Numbers keep a `.` decimal point.

## When it arrives

Take the sheet as the owner's version: order, budget, or quote from it, and point out
anything that looks off (a quantity that does not match the area, a sum over budget).
