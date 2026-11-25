# Decisions

A plan's open decisions for the owner to settle in one go: each with its options, their
pros and cons, and your pick marked. They choose an option or write their own, add a
note, and send every choice at once. Use it whenever you would otherwise ask several
questions in a row about a plan. A new set of decisions is new state, never a new page.

## The state

`vendetta apps use` prints the state file. You write every key but `answers`; the page
writes only `answers`, onto the state it just loaded. Write a temporary file and rename
it over the state file. The open page follows the state file: what you write shows
without reopening.

```json
{
  "version": 1,
  "session": "2026-11-20-auth-plan",
  "title": "Sign-in plan",
  "note": "Three choices before I start",
  "decisions": [
    {"id": "method", "question": "How do people sign in?",
     "context": "Today it is a password; 40% of support mail is resets.",
     "options": [
       {"id": "links", "label": "Email links", "summary": "A link each time",
        "pros": ["No passwords"], "cons": ["Slow when mail is slow"]},
       {"id": "passkeys", "label": "Passkeys", "pros": ["Fast"], "cons": ["Older phones lack them"]}
     ],
     "pick": "passkeys", "why": "Most people already sign in on a phone."}
  ],
  "answers": {}
}
```

- `version`: 1. `session`: a new id for each new set; a page open on the old one
  switches to the new one when it next saves or comes back to the screen.
- `title` and `note` head the page.
- A decision: `id`, `question`; optional `context` (the facts that matter), `options`,
  `pick` (an option's `id`; omit it when you have none), `why` (one line for the pick).
- An option: `id`, `label`; optional `summary`, `pros`, `cons` (short lines). Two to
  four options read best on a phone. The page always adds "Something else".
- `answers`, the owner's: `choices` (`{DECISION_ID: {option, own, note}}`, `option` an
  option id or `"own"`), `sent_at` (epoch ms). Start a new set with `"answers": {}`.

## What the page sends

```
Sign-in plan: 2 of 3 decided

[method] How do people sign in?
→ Email links [links] (not your pick: Passkeys)
Note: our users are mostly on desktop

[storage] Where do sessions live?
→ something else: in the database we already have

[expiry] How long does a session last?
→ not decided
```

Each block is `[ID] QUESTION`, then `→ LABEL [OPTION_ID]` with `(your pick)` or
`(not your pick: LABEL)`, or `→ something else: TEXT`, or `→ not decided`, then the
owner's `Note:` if any.

## When it arrives

Take each choice as decided and go ahead. A `something else` answer or a note may change
the plan: say how in a line. Ask again only about what is still not decided, with a new
`session` if you rewrite the decisions.
