# Flashcards

Cards with a front and a back for the owner to learn: words of a language, terms,
dates, formulas in words. They flip each card and say whether they knew it; a round
ends with the count, and Send gives you the cards they missed so you can bring them
back. Text only; Cyrillic, Latin, and other scripts all read well.

## The state

`vendetta apps use` prints the state file. You write every key but `study`; the page
writes only `study`, onto the state it just loaded. Write a temporary file and rename it
over the state file. The open page follows the state file: what you write shows without
reopening.

```json
{
  "version": 1,
  "session": "bulgarian-verbs-2",
  "title": "Bulgarian: everyday verbs",
  "note": "Say the English, then flip.",
  "front_lang": "bg",
  "back_lang": "en",
  "shuffle": true,
  "cards": [
    {"id": "pisha", "front": "пиша", "back": "to write", "hint": "писмо: a letter"}
  ],
  "study": {}
}
```

- `version`: 1. `session`: a new id for a new deck; a page open on the old one switches
  to the new one when it next saves or comes back to the screen.
- `front_lang`, `back_lang`: the language of each side (`bg`, `en`, `de`), so the
  phone reads and hyphenates them right. `shuffle`: false keeps your order.
- A card: `id` (unique, kept), `front`, `back`; optional `hint` (shown before the flip).
  Short sides read best: a word or phrase in front, up to a sentence behind. Twenty to
  forty cards a deck.
- To bring missed cards back, keep their ids and put them in the next deck, or add new
  cards to this one: the round in progress keeps going over the cards still in `cards`.
- `study`, the owner's: `round` (`order`, `at`, `knew`, `missed`: card ids; `flipped`,
  `sent`), `rounds` (finished rounds: `{at, knew, total, missed}`), `sent_at`.

## What the page sends

```
Bulgarian: everyday verbs: round done, 5 of 8 known
Missed:
- [pisha] пиша — to write
- [pomnya] помня — to remember
Earlier rounds: 4/8, 6/8
```

A round in progress says `N of TOTAL so far, K known` instead. Missed cards are
`- [ID] FRONT — BACK`.

## When it arrives

Bring the missed cards back: in a short new deck now if the owner wants another go, or
mixed into the next deck. A card missed in several rounds may need a hint or a smaller
step.
