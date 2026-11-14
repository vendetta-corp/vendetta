---
name: muxscope-alerts
description: Sound an alert or start a countdown timer on the owner's phone and Muxscope web app with `muxscope alert` and `muxscope timer`, and show a Live Activity on their iPhone's lock screen with `muxscope live` — gym rest and set timers, a training's current set and progress ("start the next set in 90 seconds"), pomodoros, "back to work in 25 minutes", "ping me in 20 minutes", "remind me at 14:30", "tell me when the build finishes", or whenever the owner needs to hear from you while their notifications are muted.
---

# Alerts and timers for Muxscope

`muxscope alert` sends the owner a short message that plays a sound in the
Muxscope app, even with notifications muted. `muxscope timer` starts a
countdown the chat shows at once and rings when it ends. Both arrive in your
own chat (the root chat when run outside an agent).

Only the Muxscope app and web client show them. Telegram and Discord show
neither, and the command still succeeds. If the owner follows you there, say
it in your reply too.

```sh
muxscope timer 90s "Start set 3: incline curl 14 kg x 12" --sound bell
muxscope timer 25m "Pomodoro done: take 5"
muxscope alert "Standup in 5 minutes" --at 09:55 --sound chime
muxscope alert "Build finished: all 512 tests pass"
muxscope alert --cancel 1793400457188000
```

- `muxscope timer DURATION [TEXT]`: `90s`, `25m`, `1h30m`, at most a day.
  Without text it says "Time's up". It is an alert set DURATION ahead.
- `muxscope alert TEXT [--in DURATION | --at TIME]`: `--at` takes `HH:MM`
  local time (today, or tomorrow once that has passed) or an RFC 3339 instant.
  Neither: now. At most a day ahead.
- One set ten seconds or more ahead shows in the chat as a countdown, which the
  owner can cancel there.
- `--sound`: `ping` (default), `chime`, `bell`, or `alarm`. Keep `alarm` for
  what the owner asked to be interrupted for.
- The text is one line of at most 300 characters. Say what to do next, not
  just "timer done".
- Each prints its ID and when it fires. `muxscope alert --cancel ID` cancels
  one that has not sounded, such as a rest timer the owner no longer needs.
- Pending alerts live in the Muxscope worker's memory; a worker restart drops
  them.

## Live Activities on the iPhone

`muxscope live` shows what you are doing on the owner's lock screen and in the
Dynamic Island while it matters: a training, a long deploy's stage, a countdown.
One per agent; starting again replaces it; it ends when you end it or exit.
Muxscope already shows a status activity of all agents, so use this only for
something the owner follows minute by minute.

```sh
muxscope live start "Squats" --subtitle "Set 3 of 5 · 100 kg" --progress 3/5 \
  --icon figure.strengthtraining.traditional --counter Reps=8 --counter "Weight=100 kg"
muxscope live update --status Rest --status-tone accent --countdown 90s
muxscope timer 90s "Start set 4: squats 100 kg x 8" --sound bell
muxscope live update --subtitle "Set 4 of 5 · 100 kg" --progress 4/5 --clear status,timer
muxscope live end --after 5m
```

- Title at most 40 characters, `--subtitle` 60, `--status` (a badge) 20; up to
  three `--counter LABEL=VALUE` (label 12, value 8); `--progress VALUE/TOTAL`.
- `--countdown DURATION` or `--count-up`: the phone runs the clock, so no
  updates are needed while it ticks. The countdown does not sound: pair it with
  `muxscope timer` when the owner needs to hear the end.
- `--icon` is an SF Symbol name (`figure.run`, `hammer`, `timer`); `--tone` and
  `--status-tone` are `ask`, `alarm`, `ok`, `accent`, or `muted`.
- `update` changes only what you pass; `--clear subtitle,status,progress,timer,counters,icon,tone` removes fields.
- `end --after 5m` keeps the final state on the lock screen that long (at most 4h).
- Update when something changes (a set logged), not on a schedule: iOS limits
  how often an activity updates. It lasts at most 8 hours.
- Only the iPhone app shows it; the command still succeeds elsewhere.

## When

- Gym rest: when the owner logs a set, as from a page, start a timer for the
  rest before the next one. If they log the next set early, cancel it. Keep a
  Live Activity with the exercise, set, and rest countdown through the training.
- Focus blocks: a pomodoro, "back to work in 25 minutes", a break's end.
- The owner asks to be pinged, reminded, or told about something later.
- Long work: when a build, test run, or deploy you started finishes, alert right
  after it completes, never on a guessed delay.
- Not for ordinary replies: the chat already notifies. Alert when timing
  matters or the owner asked.
