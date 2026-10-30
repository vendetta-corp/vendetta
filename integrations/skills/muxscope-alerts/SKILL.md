---
name: muxscope-alerts
description: Sound an alert on the owner's phone and Muxscope web app with `muxscope alert`, now or up to a day ahead — gym rest and set timers ("start the next set in 90 seconds"), "ping me in 20 minutes", "remind me at 14:30", "tell me when the build finishes", or whenever the owner needs to hear from you while their notifications are muted.
---

# Alerts for Muxscope

`muxscope alert` sends the owner a short message that plays a sound in the
Muxscope app, even with notifications muted. It arrives in your own chat (the
root chat when run outside an agent).

```sh
muxscope alert "Start set 3: incline curl 14 kg x 12" --in 90s --sound bell
muxscope alert "Back to work" --in 20m
muxscope alert "Standup in 5 minutes" --at 09:55 --sound chime
muxscope alert "Build finished: all 512 tests pass"
```

- `--in DURATION`: `90s`, `5m`, `1h30m`. `--at TIME`: `HH:MM` local time
  (today, or tomorrow once that has passed) or an RFC 3339 instant. Neither:
  now. At most a day ahead.
- `--sound`: `ping` (default), `chime`, `bell`, or `alarm`. Keep `alarm` for
  what the owner asked to be interrupted for.
- The text is one line of at most 300 characters. Say what to do next, not
  just "timer done".
- It prints the alert's ID and when it fires. Pending alerts live in the
  Muxscope worker's memory and cannot be cancelled; a worker restart drops
  them.

The Master can use the `alert` tool of its Muxscope MCP server instead, with
the same arguments.

## When

- Rest and set timers: when the owner logs a set, as from a page, alert them
  when to start the next one.
- The owner asks to be pinged, reminded, or told about something later.
- Long work: when a build, test run, or deploy you started finishes, alert right
  after it completes, never on a guessed delay.
- Not for ordinary replies: the chat already notifies. Alert when timing
  matters or the owner asked.
