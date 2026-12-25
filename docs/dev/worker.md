# Worker, plugins, and services

The worker (`src/worker/`), its control socket (`src/control/server.rs`), plugin supervision, commands, and services (`crates/plugins`; the worker's side is `src/plugins.rs`), alerts, and the plugins with no rules of their own (ntfy, desktop alerts, Personal Hub).

## Where things live

- `vendetta_protocol::timer`: product timers an owned test shortens with `VENDETTA_TEST_<NAME>_MS`. Only tests set them; unit tests keep the real durations.
- `crates/plugins/src/ui.rs`: plugin UI (docs/dev/plugin-ui.md). `services.rs`: services (docs/protocol.md, "Services"). Plugins' own schedules go through `vendetta-scheduler`'s `plugin_upsert`/`plugin_remove`.

## Rules

- Turn ends come from listed states: an unknown state keeps the last known one. `running.json` lets a worker restarted within five minutes report a turn that ended meanwhile or whose end was not told yet (alert or team update). Of a held turn whose next one runs by then only the count is kept, for that turn's update. One turn's end is told once, known by its record's `updated_ms`: a harness keeps that while the work the turn left comes and goes.
- Owner check: rule 1, no agent of this worker's among the caller and its ancestors; rule 2, its controlling terminal shows to a person (over ssh, the client's host); a tmux client as its own terminal does. No setting grants owner to terminal-less callers: supervision and a sandbox's link are owners by how they started; the schedule worker may only `record_prompt`.
- `secret_run` (`src/control/owner_run.rs`): an agent's ask to run an owner-only method puts a card showing the method and every argument (refused when one is too long or holds hidden characters); the owner's allow runs it once, as the owner. `owner_run::askable` decides what can be asked: methods that take no handle and run as the owner, minus `delegated::never_asked` (approvals, `secret_*`, `credential_*`, `sharing_*`). A new method is placed in `every_method_is_placed_deliberately`.
- Secrets: a plugin is never the owner; it approves secrets only by its live manifest (`approves_secrets`, shipped binary alone). The owner passes by the terminal gate alone (`Control::terminal_owner_check`). Values pass only in a call's answer, never a file, event, log, or error. `crates/secrets` reaches the worker only through what is passed to `Secrets::new`.
- A plugin's manifest (`SHIPPED` for Vendetta's own, the table's otherwise) decides what it is: roles (`exposes`, `proxies`, `serves_apps`, `harness`, `approves_secrets`), `host_only`, `on_demand`, `live_keys`. The core names a plugin nowhere else. `crates/plugins` takes the `[plugins]` tables, never the worker's `Config`.
- On macOS, launchd keeps no output, so `keep_log` (`crates/protocol-rt/src/kept_log.rs`) gives each service its log: a new launchd service needs it.
- State and runtime record folders stay 0700 (`keep_state_private`, `records_directory`).
- A new socket exchange ends by one deadline through `vendetta_protocol_rt::bounded` (`Within`, `connect`, `CutOff`): a socket timeout alone restarts on every byte a trickling peer sends.
- A program with a time limit that may start others runs through `vendetta_protocol_rt::child`: `OwnedChild` ends with this process, `LastingChild` goes on, as a write must. Only `crates/harness/src/probe.rs`, which also stops a scope, ends its group itself.
- The core and clients name no task plugin; they find the `tasks` service in `services {}`.
- Control connections wait for requests parked in one poller (`crates/base/src/park.rs`, shared with the coordinator) and hold a `control-connection` pool thread only while answered; the pool grows, so a long call blocks no other connection. Events go out from one `control-subscriber` thread that never waits on a reader (`crates/base/src/conduit.rs`): write a connection's frames only through its `Conduit`. A coordinator link reads its channels' streams on one `link channels` thread and copies and joins its pipes on one `link pipes` thread (`crates/link/src/pipes.rs`), which outlives its last pipe by `PIPES_LINGER` (10 s) and ends with its link; mirrored proxy sockets, their connections waiting for the coordinator and those being refused share one `proxy accept` thread (`src/worker/proxies.rs`), which never waits on a client.
- Personal Hub: each adapter call starts the hub's program, so `gate.rs` skips passes while what it reads is unchanged (a minute at most).

## Config reload

Settings the worker holds are applied by `reload` in `src/worker/notifications.rs`; everything
else reads the config where it is used. A new setting the worker reads once at startup
needs a line there, or a `Plan::new` reason to restart the worker. Fallible steps come
before any change, so a failed reload leaves the running config whole. Plugins read
`[master]` and `icons` besides their own table (`SHARED` in `config_reload.rs`); a plugin that reads another
section must add it there.

`vendetta config` and `vendetta plugin` write only through `config_edit::set`. A key changed
day to day gets a row in `EVERYDAY`.

## Validation

Tests per area are in `tests/map.toml`. Not obvious from it:

- A test run with no terminal, as by an agent, gets a pty from `owned_worker`, so its own calls are the owner's. One that acts as the owner from a chooser or shell in a window attaches a client first (`owned_worker.attach`).
- Worker or messaging performance changes compare `python3 tests/server_bench.py` before and after, under `tests/slot --integration`.
