# Gym log

A session log for the owner's training: the plan you write (exercises, sets, target kg
and reps, rest), which they work through at the gym ticking sets, editing kg and reps,
and sending what they did to you. Use it whenever you plan or coach their training.
The page draws only what the state holds: each session is a new state, never a new page.

## The state

`vendetta apps use` prints the state file. You write every key but `log` and `glance`;
the page writes only those: `glance` is the line a Home Screen pin shows ("Arms + Core ·
9/22 sets"), which you may set for a new session. Write a temporary file and rename it over the state file. The
open page follows the state file: what you write shows without reopening.

```json
{
  "version": 1,
  "session": "2026-11-14-arms-core",
  "title": "Arms + Core",
  "date": "Sat 2026-11-14",
  "note": "~60 min · last set of each exercise to 1 rep short",
  "minutes": 60,
  "trainer": "coach",
  "send_each_set": false,
  "warmup": ["Arm circles", "Band pull-aparts"],
  "exercises": [
    {"id": "ez", "label": "2a", "name": "EZ-bar curl", "short": "EZ curl",
     "group": "Superset 2 · go straight to 2b", "next": "Overhead extension",
     "sets": 3, "reps": "8–12", "kg": 35, "target": 10, "rest": 0,
     "last": "32.5 × 12, all 3 sets (11-06)", "today": "35 kg × 10",
     "cues": ["Elbows pinned"], "link": "https://…"}
  ],
  "log": {}
}
```

- `version`: 1. `session`: a new unique id for each session; a page open on the old
  one switches to the new one when it next saves or comes back to the screen.
- `title`, `date`, `note` head the page; `minutes` is the planned length; `trainer`
  names you on the Send button ("Send 3 sets to coach").
- `send_each_set`: true sends each set the moment it is ticked, so you can start rest
  timers that ring on a locked phone. Turn it on when the owner wants that.
- An exercise: `id` (unique, `[a-z0-9-]`), `name`, `sets`; optional `label` ("1",
  "2a"), `short` (in what is sent), `group` (a superset line), `next` (shown after a
  set with no rest), `reps` (the range shown), `kg` (prefilled; `null` hides kg for
  bodyweight), `target` (reps prefilled when left empty), `unit` (`"s"` for timed
  sets), `rest` (seconds), `last`, `today`, `cues`, `link` (an `https` form video).
- `log`, the owner's: `sets` keyed `ID-N` (N from 0), each `{kg, reps, done, sent,
  at}` (strings, `at` in epoch ms); `warm` (ticked warm-up chips, `w0`…), `start`
  and `rest_end` (epoch ms), `note`, `note_sent`. Start a session with `"log": {}`.

## What the page sends

Each Send carries the sets ticked since the last one, after the page line Vendetta
adds:

```
Arms + Core · Sat 2026-11-14 · 9/22 sets · 23 min
EZ curl: 35x10, 35x10
Overhead ext: 45x15
Note: left elbow sore on the last set
Session complete.
```

`KGxREPS` per set; a bodyweight set is its reps alone, a timed one `40 s`. `Note:`
comes when the owner wrote one; `Session complete.` when every set is ticked.

## When sets arrive

- Mid-session: read the state for detail if needed, answer in a line or two (pace,
  the next weight), and when the last set sent has rest left, start it with the
  `vendetta-alerts` skill: `vendetta timer 90s "Start set 3: EZ curl 35 kg x 10"`.
- `Session complete.`: compare with `last` and the plan, say what went up, and write
  the next session's state when you plan it: new `session`, `last` from today's
  `log`, an empty `log`. Keep past sessions in your own notes, not in this state.
