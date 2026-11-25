# Form

Fields you define for the owner to fill in when you need several answers at once:
trip details, a client's intake, an order, settings for a job. Required fields are
marked, the draft is kept as they type, and Send sends every answer. A new form is new
state, never a new page.

## The state

`vendetta apps use` prints the state file. You write every key but `answers`; the page
writes only `answers`, onto the state it just loaded. Write a temporary file and rename
it over the state file. The open page follows the state file: what you write shows
without reopening.

```json
{
  "version": 1,
  "session": "2026-11-20-party",
  "title": "Birthday party",
  "note": "What I need to book the place.",
  "send_label": "Send details",
  "fields": [
    {"id": "date", "label": "Date", "type": "date", "required": true},
    {"id": "guests", "label": "Guests", "type": "number", "min": 1, "max": 60, "default": 12},
    {"id": "venue", "label": "Where", "type": "choice", "options": ["Home", "Park", {"id": "hall", "label": "Rented hall"}]},
    {"type": "section", "label": "Food", "help": "Optional"},
    {"id": "diet", "label": "Needs", "type": "multi", "options": ["Vegetarian", "No nuts", "Gluten free"]},
    {"id": "cake", "label": "Order a cake", "type": "toggle"},
    {"id": "notes", "label": "Anything else", "type": "long"}
  ],
  "answers": {}
}
```

- `version`: 1. `session`: a new id for each new form; a page open on the old one
  switches to the new one when it next saves or comes back to the screen.
- `title` and `note` head the page; `send_label` names the button (default "Send").
- A field: `id` (unique), `label`, `type`; optional `required`, `help` (a line under the
  label), `placeholder`, `default`.
  - `text`, `long` (several lines; `rows`), `number` (`min`, `max`), `date`
    (`YYYY-MM-DD`; `min`, `max`).
  - `choice` (one of `options`; up to six show as buttons, more as a picker) and `multi`
    (any of them). An option is a string, or `{id, label}` when the label is long.
  - `toggle`: yes or no. A required toggle must be on: use it for "I agree".
  - `section`: a heading (`label`, `help`) between fields; it has no answer.
- `answers`, the owner's: `values` (`{FIELD_ID: value}`: text, number and date as
  strings, `choice` the option id, `multi` a list of ids, `toggle` true or false),
  `sent` (the values as last sent), `sent_at` (epoch ms). Start with `"answers": {}`, or
  prefill `values` with what you already know.

## What the page sends

```
Birthday party
[date] Date: 2026-12-05
[guests] Guests: 14
[venue] Where: Rented hall
[diet] Needs: Vegetarian, No nuts
[cake] Order a cake: yes
[notes] Anything else: Two kids need a quiet corner
  Ends by 18:00
```

One line a field, `[ID] LABEL: VALUE`, in field order: choices by their labels, `multi`
joined with `, `, toggles `yes` or `no`, a blank answer `—`; a long answer's further
lines are indented two spaces. The page sends only once every required field is filled
and every number is in range; the owner can edit and send again.

## When it arrives

Take the latest send as the answers and act. Ask about a `—` only if you need it after
all. To ask for more, write a new `session` with the new fields and the known answers
prefilled in `values`.
