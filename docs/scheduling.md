# Scheduling

![The web app's schedules: a schedule's timing, agent, prompt, and run history](images/web-schedules.png)

Vendetta can send a prompt on a cron schedule, once at a set time, or on demand, when
you run it or a [webhook](webhooks.md) does, without crontab or systemd timers. Each occurrence starts **a new agent**, goes to **the
same agent** each time, or targets **an existing conversation**. A project's
[`vendetta.toml`](project-file.md) can declare schedules too; those follow the file.

```sh
# Weekdays 09:30 Berlin time, new Claude agent each time.
vendetta schedule add --id review --cron '30 9 * * 1-5' \
  --timezone Europe/Berlin --new --provider claude \
  --cwd /abs/project --tmux-session project \
  --prompt 'Review this project without changing files.'

# One agent for every run: started by the first, prompted again by each later one.
vendetta schedule add --id standup --cron '0 9 * * 1-5' \
  --timezone Europe/Berlin --reuse --provider claude \
  --cwd /abs/project --tmux-session project \
  --prompt 'Summarize what changed since your last summary.'

# Resume this exact conversation (`vendetta snapshot` lists those in tmux) every day at 09:00 UTC.
vendetta schedule add --id daily --cron '0 9 * * *' \
  --provider omp --session-id CONVERSATION-ID \
  --cwd /abs/project --tmux-session project --prompt 'Report the next useful step.'

# Once.
vendetta schedule add --id nudge --at '2027-01-15T09:00:00+02:00' \
  --provider omp --session-id CONVERSATION-ID \
  --cwd /abs/project --tmux-session project --prompt 'Remind me to review my todos.'

# From an agent, naming no conversation: that agent's own, in its folder and project.
vendetta schedule add --id deploy-check --at 'tomorrow 09:00' \
  --prompt 'Check whether the deploy finished.'

# In a project's checkout, wherever it is: here, or in its sandbox (the id is `git:` and its origin without the scheme).
vendetta schedule add --id nightly --cron '0 2 * * *' --new --provider claude \
  --project git:git.example.dev/team/api --place lab --subdir services/api \
  --prompt 'Run the slow test suite and report failures.'

vendetta schedule start    # detached worker
vendetta schedule status
vendetta schedule list
vendetta schedule history review   # every schedule's without an ID
vendetta schedule run-now review   # a real run, not a dry run
vendetta schedule disable review   # also: enable, remove
# `schedule update` takes the same options as `add`.
```

`status`, `list`, and `history` print a table in a terminal, and JSON to a pipe or with
`--json`.

**Timing**

- Cron has five numeric fields (minute, hour, day, month, weekday) with lists,
  ranges, and steps. Sunday is 0 or 7. When both day fields are restricted, either
  one matching is enough.
- `--timezone` takes an IANA zone; without it, schedules use UTC. A new schedule in
  the chooser starts in this host's zone. A zoned schedule follows local clock
  time through daylight saving:
  - a local time that repeats when clocks go back runs once;
  - a time skipped when clocks go forward runs right after the jump.
- `--at` takes an RFC 3339 time with whole seconds and an explicit offset, or a
  plain time read in the local zone of whoever runs the command (`TZ`, else
  `/etc/localtime`): `in 20 minutes`, `in 2 hours`, `17:30`, `today 17:30`,
  `tomorrow 9am`, `friday 18:00` (the next Friday; today's weekday is refused),
  `2026-12-03 14:30`. A time already past, or one a clock change skips or repeats,
  is refused. A one-time job missed while the worker was down runs once when it
  returns. Cron minutes missed while the scheduler was down or the computer slept
  are not caught up. Those that pass while it is busy with another run are run after
  it, once for each schedule however many it missed.
- `--on-demand` gives a schedule no time of its own: it runs with `run-now`, or when
  a [webhook](webhooks.md) calls it.

**Targets**

- An agent's `schedule add` naming none of `--new`, `--reuse`, `--reuse-from`, and
  `--session-id` targets its own conversation, with its provider, and, unless it names
  `--cwd`, `--tmux-session`, or `--project`, its folder and project.

- An existing conversation receives the prompt in place if it is running.
  Otherwise its exact conversation is resumed (omp, Codex, and Claude Code), in the folder it
  lives in, also when that was [changed](agents.md#a-folder-that-moved) since.
- `--new` starts a fresh agent (Codex, omp, Claude Code, or OpenCode) in
  the Agents tab of `--tmux-session`. Pass `--headless` to start it headless (without a
  terminal, for a harness that supports it) or `--regular` to start it regular (in a
  terminal), overriding `[harnesses.PROVIDER] headless`. Schedules for existing or reused
  headless chats work as for regular ones, resuming them headless when stopped.
- `--project ID` instead of `--cwd` and `--tmux-session` runs in that project's checkout
  on `--place` (`host`, a sandbox, or with a coordinator `WORKER` or `WORKER/SANDBOX`; its default place when you give none), in
  `--subdir`, under the project's name; `--host` names the SSH host its own sandbox is
  made on when a run makes it. Each run finds the checkout as it starts. With
  none there yet, the run clones one first, as a job, and waits up to four minutes; a
  clone still going leaves the run to the next one. A project it cannot place fails
  the run before anything starts, with the same reasons a launch gives.
- `--reuse` (omp, Codex, or Claude Code) starts a new agent the first time and
  remembers its conversation, which `schedule list` shows as `conversation`. Later
  runs prompt it in place while it runs, resume it once it exited, and start (and
  remember) a new one only after it was deleted from the history, or its provider
  no longer has it; that run's receipt names the one it `replaced`. Changing the
  provider or folder, or choosing `--new` or `--session-id`, forgets it.
- Switching a schedule to `--reuse` (in the editor too) takes the newest agent its own
  earlier runs started, while that conversation is still there and ran in the
  schedule's folder, instead of starting another. `--reuse-from KEY` reuses the
  conversation of that key instead (`vendetta agent list` and `history` show keys),
  from the same provider and folder; its provider is the schedule's when you give
  none. Both answer with the `conversation` they took.
- A resume that can't be verified, or a startup that hits a dialog or question,
  fails visibly. It never falls back to a new agent.
- What may pass by itself, such as the conversation's agent just starting or a second agent
  in its pane, or an agent program that Vendetta doesn't reach yet just after an update, is
  waited for, up to a minute, before the run fails. Other
  conversations' agents never hold a run up.

**Failures never repeat.** Each occurrence is recorded before dispatch. A failed
or uncertain run disables that schedule until you check `schedule history` and the
agent, then run:

```sh
vendetta schedule enable ID --acknowledge-uncertain
```

Other schedules for the same conversation keep running meanwhile.

History keeps the latest 1,000 runs. A successful run means the prompt was
submitted, not that the task is done: one for a busy Claude Code chat waits there, in
order with your own messages. A run due while the worker restarts waits up to a
minute for it.

**With a [coordinator](coordinator.md#schedules):** every worker lists every worker's
schedules, and each runs on one worker. A project schedule's `--place` may name
another worker, `WORKER` or `WORKER/SANDBOX`; `host` or a sandbox is this worker's, and
with none the Master's worker runs it on the project's default place. One by folder
(`--cwd`) runs on the worker you made it on, where that folder is.
Changes need the coordinator. While it is down, each schedule still runs where it
runs.

**Worker:**

- `install.sh` runs it at login: through
  `vendetta-schedule.service`
  on Linux with a systemd user manager, and through launchd on macOS. Those restart it,
  so stop it with `systemctl --user` or `launchctl`; `schedule stop` and the screen's
  **w** only last a few seconds.
- Without a service, `schedule start` runs it as its own systemd transient unit, or a
  detached process, so closing the pane that started it doesn't stop it.
- `schedule tick` processes the current minute once; `schedule run` runs in the
  foreground.

**In the chooser:**

- **`s`** starts a new schedule for the selection; **Esc** from the editor shows
  every schedule.
- Schedules appear as `cron` or `once` rows under their project; **Enter** or
  **`s`** on one opens the schedules screen with it selected. It groups schedules
  by needs-your-check, active, paused, and finished, and shows timing in words,
  the next run, recent runs, and the prompt. **Enter** lists the actions that
  apply; their letters work directly: **e** edit, **r** run now, **p** pause or
  enable, **a** acknowledge a run that needs your check, **d** delete, **n** new,
  **w** start or stop the worker; **?** lists the keys. Personal hub reminders only accept acknowledgement.
- Completed one-time schedules, and paused ones past their time, fold under a
  **Past schedules** row; **Enter** or **Right** expands it, **Enter** or **Left**
  folds it again (Left works from any schedule inside), and search opens it.
  The scheduler keeps the newest `[schedules] keep_finished` completed ones
  (default 20) and removes older ones; their history stays.
- The editor's **When** field takes `0 9 * * * Europe/Berlin`,
  `at 2027-01-15T09:00:00+02:00`, or `on demand`, and shows how it reads and when it
  next runs.
  **Left/Right** change the provider and whether each run starts a new agent, goes
  to the same agent each time, or resumes one exact conversation.
