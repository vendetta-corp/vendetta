# Dashboard

A report you refresh for the owner to read: number tiles with their change against the
previous period, small line and bar charts, short lists, and when it was as of. For a
daily search report, ads, sales, a server's week. The owner can point at tiles, charts,
or lists and ask you a question about them. Refresh it by rewriting the state; keep the
`session` while it is the same report.

## The state

`vendetta apps use` prints the state file. You write every key but `ask`; the page
writes only `ask`, onto the state it just loaded. Write a temporary file and rename it
over the state file. The open page follows the state file: what you write shows
without reopening.

```json
{
  "version": 1,
  "session": "search-daily",
  "title": "Search, daily",
  "note": "Clicks are up on the guides; the shop pages still slip.",
  "as_of": "Thu 26 Nov, 08:00",
  "period": "vs the 7 days before",
  "tiles": [
    {"id": "clicks", "label": "Clicks", "value": 1240, "previous": 1105, "better": "up"},
    {"id": "ctr", "label": "CTR", "value": 2.57, "previous": 2.17, "unit": "%", "decimals": 1, "change": "diff", "better": "up"}
  ],
  "charts": [
    {"id": "daily", "title": "Clicks a day", "kind": "line", "zero": true,
     "labels": ["13 Nov", "14", "…", "26 Nov"],
     "series": [{"name": "Clicks", "values": [150, 162, 141, 215]}, {"name": "A year ago", "values": [98, 110, 104, 138]}]},
    {"id": "sections", "title": "Clicks by section", "kind": "bar",
     "labels": ["Guides", "Shop"], "series": [{"name": "Clicks", "values": [612, 301]}]}
  ],
  "lists": [
    {"id": "queries", "title": "Top queries", "items": [
      {"text": "how to fix a leaking tap", "value": "212", "change": "+34", "better": "up", "note": "new page since the 20th"}
    ]}
  ],
  "ask": {}
}
```

- `version`: 1. `session`: the same id while it is the same report; a new id only for a
  different one. `note` is your one-line reading of it; `as_of` and `period` are shown
  as written.
- A tile: `id`, `label`, `value` (a number, or text shown as is); optional `previous`,
  `better` (`"up"` or `"down"`: colours the change), `change` (`"diff"` for the
  difference, as for rates and positions; else a percentage), `unit`, `prefix` (`€`),
  `decimals`, `hint` (a line under it). Two tiles fit a phone's row; four to six read
  best.
- A chart: `id`, `title`, `kind` (`"line"` or `"bar"`), `labels`, `series`
  (`[{name, values}]`). A line chart draws up to three series, the first solid, the
  others dashed, with a legend; `zero` starts its scale at 0. A bar chart draws the
  first series as horizontal bars, one per label (up to about ten); `unit`, `prefix`,
  `decimals` format its values. Up to about 60 points read well on a phone.
- A list: `id`, `title`, `items` (`[{text, value, change, better, note}]`, all but
  `text` optional; `value` and `change` shown as written). Five to eight items.
- Numbers show in the phone's locale.
- `ask`, the owner's: `note` (the question being typed), `about` (`{"tile:ID" |
  "chart:ID" | "list:ID": true}`), `asked` (their last questions with times).

## What the page sends

```
Question about "Search, daily" (as of Thu 26 Nov, 08:00):
Why are the shop pages slipping?
About:
- Clicks: 1,240 (+12% from 1,105)
- the list "Worth a look"
```

The question, then what the owner pointed at: a tile with its value, change, and
previous value; a chart or list by its title.

## When it arrives

Answer from the data behind the report, not only what the page shows. If the answer
changes the report (a new tile, a list of the pages that dropped), update the state and
say so.
