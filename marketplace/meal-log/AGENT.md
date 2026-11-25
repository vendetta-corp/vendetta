# Meal log

One day of eating against targets: you plan the meals with their amounts and kcal and
macros; the owner ticks what they ate, adds what they ate instead (with grams), watches
the totals against the targets, and sends you the day. Each day is a new `session`.

## The state

`vendetta apps use` prints the state file. You write every key but `log`; the page
writes only `log`, onto the state it just loaded. Write a temporary file and rename it
over the state file. The open page follows the state file: what you write shows
without reopening.

```json
{
  "version": 1,
  "session": "2026-11-26",
  "title": "Meals",
  "date": "Thu 26 Nov",
  "note": "Rest day: fewer carbs.",
  "targets": {"kcal": 2100, "protein": 160, "carbs": 180, "fat": 70},
  "meals": [
    {"id": "breakfast", "name": "Breakfast", "time": "8:00", "items": [
      {"id": "eggs", "name": "Eggs", "amount": "3", "kcal": 215, "protein": 19, "carbs": 1, "fat": 15}
    ]}
  ],
  "foods": [
    {"name": "Apple", "per": 100, "kcal": 52, "protein": 0.3, "carbs": 14, "fat": 0.2}
  ],
  "log": {}
}
```

- `version`: 1. `session`: a new id each day (the date works); a page open on the old
  day switches to the new one when it next saves or comes back to the screen.
- `targets`: any of `kcal`, `protein`, `carbs`, `fat` (grams). Missing ones show totals
  without a bar.
- A meal: `id`, `name`, optional `time`, `items`. An item: `id` (unique for the day),
  `name`, `amount` (as shown: "200 g", "1 bowl"), `kcal`, `protein`, `carbs`, `fat`.
- `foods`: optional; what the owner often adds, values per `per` grams (default 100).
  Picking one and typing grams fills in its numbers. `allow_add`: false hides adding.
- `log`, the owner's: `eaten` (`{ITEM_ID: true}`), `added` (`[{id, meal, name, amount,
  kcal, protein, carbs, fat}]`, ids `own-…`, always eaten), `note`, `sent` (what was
  last sent), `sent_at` (epoch ms). Start each day with `"log": {}`.

## What the page sends

```
Meals · Thu 26 Nov: 1364/2100 kcal · P 96/160 g · C 166/180 g · F 34/70 g
Eaten as planned:
- Breakfast: Eggs 3; Toast 2 slices
Not eaten:
- Dinner: Salmon 150 g
Added:
- Before training: Almonds 30 g (174 kcal · P 6 · C 7 · F 15)
Note: hungry by 16:00
```

Totals of what was eaten against the targets, then the planned items eaten and not
eaten and the owner's own additions with their numbers, by meal. Items in a meal are
separated by `; `. The owner can send again after changes; the latest send is the day.

## When it arrives

Say where the day landed against the targets and what to adjust (the evening's meal if
the day is not over, tomorrow's plan if it is). Use what they added and skipped when you
plan the next days.
