# Agent scopes and agent lifecycle events

`plugins/scopes` (`vendetta-scopes`) and the worker's `agent_lifecycle` events it reads
(docs/plugins.md, "Acting on agent starts" and "Agent scopes").

## Rules

- Post-start only: neither the events nor the plugin change what an agent runs. Wrapping
  the launch command (`systemd-run --scope`) broke `NAME=value` launches, Kitty's tab
  titles, and team lookups.
- A plugin never holds up a launch: the events are published from the worker's scan, after
  the process runs, and a plugin's failure only leaves an agent outside a scope.
- A scope's name carries the worker's state directory's hash, so an owned test worker's
  plugin never touches the owner's scopes, nor theirs it.

## Files

- `src/control/server.rs`: `Hub::lifecycle` publishes `agent_started`/`agent_exited` on each
  changed listing, only for processes of this host whose pid and start time still match;
  one missing from a listing while it runs is not told as exited. `subscribe_events` replays
  `agent_started` for each running agent, and refuses the topic to all but supervised plugins.
- `plugins/scopes/src/main.rs`: on `agent_started` moves the agent and its descendants into
  a transient user scope (`StartTransientUnit` through `busctl`, each call bounded to 5 s) in
  the slice the agent ran in, named `vendetta-agent-HASH-PID-START.scope`; on `agent_exited`,
  and a sweep each minute for exits it missed, stops it.

## Validation

The gate runs only fast Rust and unit tests; the integration tests below run at Deploy, and by hand (`tests/slot --integration python3 tests/X.py`) when you change what one checks.

`cargo nextest run -p vendetta-scopes`, and `python3 tests/agent_scopes.py`: an owned worker
on an owned tmux server starts a fixture agent with the plugin on: the agent and its `setsid`
daemons in one scope with the limits, launched as they were, and the scope stopped with
nothing left once the agent exits. `VENDETTA_TEST_SCOPES=1` turns the plugin on in every owned
test worker (`tests/owned_worker.py`); run `tests/tmux_teams.py`, `tests/chats.py`,
`tests/claude_master_start.py`, `tests/coordinator_master.py`, and `tests/kitty_host.py` with it
on and off after a change here.
