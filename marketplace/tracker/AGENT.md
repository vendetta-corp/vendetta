# Tracker

A few numbers or yes/no habits a day, against targets you set: body weight, sleep,
steps, water, a daily habit. The owner enters today in a few taps (or edits a past
day), sees a chart per measure with its target line, and sends you the new entries. A
tracker is long-lived: keep its `session` while the measures stay, and update the
state in place.

## The state

`vendetta apps use` prints the state file. You write every key but `entries`; the page
writes only `entries`, onto the state it just loaded. Write a temporary file and rename
it over the state file. The open page follows the state file: what you write shows
without reopening.

```json
{
  "version": 1,
  "session": "2026-11-body",
  "title": "Body and habits",
  "note": "Weigh in before breakfast.",
  "days": 14,
  "measures": [
    {"id": "weight", "name": "Weight", "unit": "kg", "decimals": 1, "step": 0.1, "target": 80, "goal": "down"},
    {"id": "sleep", "name": "Sleep", "unit": "h", "decimals": 1, "step": 0.5, "target": 7.5, "goal": "up"},
    {"id": "walk", "name": "10k steps", "type": "check"}
  ],
  "history": {"2026-11-19": {"weight": 81.9, "sleep": 7, "walk": true}},
  "entries": {}
}
```

- `version`: 1. `session`: change it only to start the tracker over; a page open on
  the old one switches to the new one.
- `days`: how many days the charts show (default 14).
- A measure: `id`, `name`; `type` `"check"` for a yes/no habit, else a number with
  optional `unit`, `decimals`, `step` (what − and + change), `target`, `goal` (`"down"`:
  at most the target, `"up"`: at least; colours the change), `help` (a line under it),
  `start` (where + and − start before any entry).
- `history`: `{YYYY-MM-DD: {MEASURE_ID: value}}`, values you know from elsewhere, such
  as an import or entries you have folded in. The owner's entry for a day wins over it.
- `entries`, the owner's: `days` (`{YYYY-MM-DD: {MEASURE_ID: number | true | false | ""}}`,
  `""` for one they cleared), `sent` (the values as last sent), `sent_at` (epoch ms).
  Dates are the phone's local days.

The state holds at most 256 KiB; a year of three measures is about 30 KB.

## What the page sends

```
Body and habits: 2 days
2026-11-25: Weight 81.3 kg; Sleep 7.0 h; 10k steps yes
2026-11-24: Weight 81.6 kg (was 81.9 kg)
```

New or changed entries since the last send, newest day first: `NAME VALUE UNIT` (yes or
no for a habit), `(was …)` when an entry already sent changed, `—` when one was cleared.

## When it arrives

Answer briefly: the trend against the target and what to do today. Change targets or
add a measure in the state when you and the owner agree to; never rewrite their
entries.
