---
name: vendetta-alerts
description: Sound an alert or start a countdown timer on the owner's phone and Vendetta web app with `vendetta alert` and `vendetta timer`, and show a Live Activity on their iPhone's lock screen with `vendetta live` — gym rest and set timers, a training's current set and progress ("start the next set in 90 seconds"), pomodoros, "back to work in 25 minutes", "ping me in 20 minutes", "remind me at 14:30", "tell me when the build finishes", or whenever the owner needs to hear from you while their notifications are muted.
---

# Alerts and timers for Vendetta

`vendetta alert` sends the owner a short message that plays a sound in the
Vendetta app, even with notifications muted. `vendetta timer` starts a
countdown the chat shows at once and rings when it ends. Both arrive in your
own chat (the root chat when run outside an agent, shown as from the script's
systemd unit or name).

Only the Vendetta app and web client show them. Telegram and Discord show
neither, and the command still succeeds. If the owner follows you there, say
it in your reply too.

```sh
vendetta timer 90s "Start set 3: incline curl 14 kg x 12" --sound bell
vendetta timer 25m "Pomodoro done: take 5"
vendetta alert "Standup in 5 minutes" --at 09:55 --sound chime
vendetta alert "Build finished: all 512 tests pass"
vendetta alert --cancel 1793400457188000
```

- `vendetta timer DURATION [TEXT]`: `90s`, `25m`, `1h30m`, at most a day.
  Without text it says "Time's up". It is an alert set DURATION ahead.
- `vendetta alert TEXT [--in DURATION | --at TIME]`: `--at` takes `HH:MM`
  local time (today, or tomorrow once that has passed) or an RFC 3339 instant.
  Neither: now. At most a day ahead.
- One set ten seconds or more ahead shows in the chat as a countdown, which the
  owner can cancel there.
- `--sound`: `ping` (default), `chime`, `bell`, or `alarm`. Keep `alarm` for
  what the owner asked to be interrupted for.
- The text is one line of at most 300 characters. Say what to do next, not
  just "timer done".
- Each prints its ID and when it fires. `vendetta alert --cancel ID` cancels
  one that has not sounded, such as a rest timer the owner no longer needs.
- Pending alerts live in the Vendetta worker's memory; a worker restart drops
  them.

## Scripts you start detached

A script you start in the background outside your process tree (`systemd-run`,
`setsid`, `nohup`, a cron job) is no longer yours: its `vendetta alert`,
`timer`, and `live` land in the root chat. Pass it your key as `VENDETTA_AGENT`
so they land in your chat and the owner can tap through to you:

```sh
systemd-run --user --unit=build-watch \
  --setenv=VENDETTA_AGENT="$(vendetta agent key)" ./watch-build.sh
VENDETTA_AGENT="$(vendetta agent key)" setsid -f ./watch-build.sh
# macOS has neither:
VENDETTA_AGENT="$(vendetta agent key)" nohup ./watch-build.sh >/dev/null 2>&1 &
```

The key keeps working after you exit: the alert still lands in your chat. A
Live Activity needs you running and ends when you exit. Without it, the owner
sees the alert in the root chat as from the unit's name (`build-watch`), else
the script's file name.

## Live Activities on the iPhone

`vendetta live` shows what you are doing on the owner's lock screen and in the
Dynamic Island while it matters: a training, a long deploy's stage, a countdown.
One per agent; starting again replaces it; it ends when you end it or exit.
Vendetta already shows a status activity of all agents, so use this only for
something the owner follows minute by minute.

```sh
vendetta live start "Squats" --subtitle "Set 3 of 5 · 100 kg" --progress 3/5 \
  --icon figure.strengthtraining.traditional --counter Reps=8 --counter "Weight=100 kg"
vendetta live update --status Rest --status-tone accent --countdown 90s
vendetta timer 90s "Start set 4: squats 100 kg x 8" --sound bell
vendetta live update --subtitle "Set 4 of 5 · 100 kg" --progress 4/5 --clear status,timer
vendetta live end --after 5m
```

- Title at most 40 characters, `--subtitle` 60, `--status` (a badge) 20; up to
  three `--counter LABEL=VALUE` (label 12, value 8); `--progress VALUE/TOTAL`.
- `--countdown DURATION` or `--count-up`: the phone runs the clock, so no
  updates are needed while it ticks. The countdown does not sound: pair it with
  `vendetta timer` when the owner needs to hear the end.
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
