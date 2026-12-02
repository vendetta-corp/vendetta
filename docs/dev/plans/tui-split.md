# TUI split

The chooser is `vendetta-tui` (`apps/tui`), an app like iOS and web: it depends on
wire types and shared crates, never on the worker's code, and reaches the worker only
through methods.

## Decisions (owner, 2026-11-14)

- The chooser is `vendetta tui`, a command its plugin registers (binary
  `vendetta-tui`); bare `vendetta` prints help. The terminals' chooser, history, and
  overview keys, and the floating chooser, run `vendetta tui`; navigation keys run
  other `vendetta` commands.
- Transport: the worker's control socket for agents, history, schedules, tasks, and
  actions; the terminals' sockets (`docs/terminal-protocol.md`) for the pane tree, preview, typing,
  popups, and navigation. Not the app transport: it is an optional plugin, built for
  paired devices, and carries no panes.
- The chooser's settings live under `[tui]`; `icons` and `[master]` stay shared.
- Navigation stays in `vendetta` subcommands: the worker names the pane
  (`master_location`, `agent_location`, `previous_agent`, `open_project`) and the
  command shows it where it runs.

## Layering

| Crate | What the chooser takes from it |
|---|---|
| `vendetta-protocol` | the client, typed requests, the pane tree, pane agents, history entries, deletion plans, project file listings |
| `vendetta-schedule` | schedule records and their timing, shared with the scheduler |
| `vendetta-terminal` | `client::Terminals`, the terminals over their sockets |
| `vendetta-ui-common` | glyphs, ranking, registration, the task model, the preview's emulator |
| `vendetta-kit`, `vendetta-app-wire` | what the apps also say: search folding, task and schedule wording, launch options |

What the chooser needs from the worker is a method; one it read in process before
became one: `conversation_topics`, `launch_options` (`window`, `terminal`),
`open_project`, and the navigation methods above.

## Next

Step 7, after the owner settles the plugin UI: the chooser draws plugin pages in
ratatui, the dashboard plugin's page in place of the overview's side list. Elements
with no terminal form are skipped as unknown kinds are.
