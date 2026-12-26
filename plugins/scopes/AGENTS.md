# Agent scopes and agent lifecycle events

`plugins/scopes` (`vendetta-scopes`) and the worker's `agent_lifecycle` events it reads
(docs/plugins.md, "Acting on agent starts" and "Agent scopes"). The events are published by
`Hub::lifecycle` in `src/control/server.rs`.

## Rules

- Post-start only: neither the events nor the plugin change what an agent runs. Never wrap
  the launch command (`systemd-run --scope` broke `NAME=value` launches, Kitty's tab titles,
  and team lookups).
- A plugin never holds up a launch: events come from the worker's scan after the process
  runs, and a plugin's failure only leaves an agent outside a scope.
- Events are only for this host's processes whose pid and start time still match; one missing
  from a listing while it runs is not told as exited. Only supervised plugins may subscribe.
- A scope's name carries the worker's state directory's hash, so an owned test worker's
  plugin never touches the owner's scopes, nor theirs it.

## Validation

`cargo nextest run -p vendetta-scopes`; `tests/agent_scopes.py`. `VENDETTA_TEST_SCOPES=1` turns the plugin on in every owned test worker: after a change
here run `tests/tmux_teams.py`, `tests/chats.py`, `tests/claude_master_start.py`,
`tests/coordinator_master.py`, and `tests/kitty_terminal.py` with it on and off.
