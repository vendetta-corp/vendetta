# Worker, plugins, and services

The worker (`src/worker/`), its control socket (`src/control/server.rs`), plugin supervision, commands, and services (`crates/plugins`, and the worker's side in `src/plugins.rs`), alerts, and the plugins with no rules of their own (ntfy, desktop alerts, Personal Hub).

## Files

- `src/worker/notifications.rs`: existing resident worker, what each alert pushes, plugin lifetime and status. Turn ends come from listed states: an unknown state keeps the last known one, and the processes whose turn runs are kept in `running.json` (rewritten each minute), so a worker that restarts within five minutes tells of a turn that ended meanwhile.
- `src/worker/activity.rs`: the activity feed's ring. `Router::route` adds an entry for every event it decides, alerting or not, with the route it took; the Hub keeps entries only while a connection subscribes to `activity`, in memory, numbered from 1 per worker.
- `src/worker/mod.rs`'s `timer`: product timers an owned test worker shortens with `VENDETTA_TEST_<NAME>_MS` (`RELAY_WINDOW`, `COMMAND_URGENT`, `COMMAND_BATCH`, `ALERT_REPEAT`, `ALERT_HOLD`, `AUTO_DELETE_FIRST`, `AUTO_DELETE_CHECK`, `LINK_SILENCE`, `LINK_REFRESH`, `PROJECT_READ`, `PROJECT_STARTUP`, `PEER_RELOAD`, `CLOSE_EXIT`, and `AGENT_SCAN`, which the server bench lengthens to compare scan cadences); only tests set them, and unit tests keep the real durations.
- `src/worker/config_reload.rs`: config reload: watches `config.toml` (inotify on its directory, compared at least every 5 s, applied once quiet for 1 s), reads it whole, and plans what changed; `notifications::run` applies the plan (dispatcher, `master_start`/`harnesses`/`terminal` settings, `Supervisor::apply`) or, for a tmux socket or `[person]` change, re-executes the worker in place. An invalid file changes nothing and alerts the owner once per error. `vendetta config check`/`reload`.
- `src/control/server.rs`: the worker's private control socket, change events (lifecycle: `plugins/scopes/AGENTS.md`) (agents are scanned every 2 s, and at once when a status record, name, team, or project file changes), and who may call: supervised plugins by pid and start time, the owner by `src/control/owner.rs`.
- `src/control/owner.rs`: who the owner is (docs/protocol.md, "Who may call"): rule 1, no agent of this worker's among the caller and its ancestors; rule 2, its controlling terminal shows to a person (a host's pane in a shown tab, a popup of a server an owner's viewport shows, or a terminal no agent holds; over ssh, `process::ssh_client`: another computer's, or this one's `ssh` passing the rules). A connection's `Gate` checks at its first owner call and keeps a grant; a refusal (`Refusal`) says why and what to do. `Control::owner_check` is the owner tier, `not_agent_check` rule 1 alone; `require_owner_or_worker` lets the worker's own in-process controls through. No setting grants it to terminal-less callers: supervision and a machine's link are owners by how they started, and the schedule worker of this state directory, by its own record, may only `record_prompt`.
- `src/chooser/choosers.rs`: the full choosers that said they show (`chooser_shown`), until their connection ends, for `window_viewports` and the Master key (`chooser_focus_master`, then `focus_master` to the chooser).
- `crates/ui-common`: what the worker, chooser, and plugins draw alike, tied to no terminal library: glyphs, ranking, team tags (worded by the kit), Hyprland access, runtime files, and the plugin feed.
- `crates/plugins/src/commands.rs`: the `vendetta` commands plugins register (`vendetta tui`, `vendetta app`, `vendetta telegram`, `vendetta discord`, a table's `[[plugins.NAME.commands]]`), resolved from the config on disk, built-ins first, clashes reported and never registered; exec'd in place.
- `crates/plugins` (`vendetta-plugins`): `[plugins.*]` configuration and supervision (spawn, trust by pid and start time in `supervision.rs`, restart backoff, shutdown), and each plugin's manifest (`host_only`, `delivers_alerts`, `live_keys`, which keeps a change to its `keys` table alone from restarting it, `harness`, which lets it call `set_harness` (docs/dev/agents.md), the `vendetta` commands it registers, and the roles `exposes` and `proxies`, which gate `expose_*` and `proxy_*`, and `serves_apps`, whose table's `listen` and `public_url` hold a person's endpoint and whose command pairs their devices): `SHIPPED` for Vendetta's own, the table's for any other; the core names a plugin nowhere else to decide what it is. It takes the `[plugins]` tables (`Plugins`), not the worker's `Config`, and hears of harness plugins starting and ending through `HarnessHooks`. `src/plugins.rs` is the worker's side: `supervision()` with those hooks to the harness registry, a harness's `install`, and the tailnet plugin's endpoints (`src/plugins/tailnet.rs`).
- `crates/protocol`: wire types, blocking client, and data shared by the core, plugins, and the chooser (providers, questions, keys, process identity, state directory, the pane tree, pane agents, history entries, deletion plans, project file listings).
- `crates/schedule`: schedules as the scheduler keeps them, and their timing (cron, one-time instants, next runs, cron in words), for the scheduler and the chooser.
- `docs/protocol.md`: the plugin-facing socket contract; update it with any method or event change.
- `crates/protocol/src/schema.rs`: the control socket's OpenRPC document (`vendetta api schema`): each method's arguments and answer from its wire types in `rpc` (by group: `plugins`, `ui`, `people`, `control`, …) or `secrets`, the coordinator link's left out (`LINK_ONLY`). The worker reads each method's arguments into its type and builds its answer from one; a new method gets both, is registered there, and is named in `docs/protocol.md`; `every_method_is_typed` fails on a method whose arguments or answer is left open. `crates/app-wire/src/schema.rs` is the app protocol's. Both are written to `docs/schema/` (`UPDATE_SCHEMA=1 cargo test -p vendetta-protocol -p vendetta-app-wire schema`), which the docs site copies; one schema or method per line keeps each under `tests/large_files.mjs`'s 500 KiB.
- `docs/plugins.md`: what plugins are, the ones that ship, and how to write one; `tests/plugin_supervision.py` runs its Python example.
- `crates/credentials`: command/env token sources, and `{ secret }` ones read through the worker's `secret_config` (`worker.rs`).
- `crates/secrets`: secrets (docs/dev/plans/secrets.md): policy, grants, approval requests, the audit, the `secret_*` methods and who may call each (`methods.rs`), the Secrets page, and `vendetta secret`. It reaches the worker only through what the worker gives `Secrets::new`: its `Providers` (the plugins serving `secrets-SCHEME`, the admin's over a person's link, and what the sharing store gives an agent), the config's path, and the closures `start` and `page::start` take. `src/secrets/` is the worker's side: the one `Secrets` it runs (`worker()`), those providers (`providers.rs` routes to `secrets-SCHEME`), and decision notices. Callers come from the kernel's peer: a plugin by its live manifest (`approves_secrets`, the shipped binary's alone), never as the owner; the owner by the terminal gate alone (`Control::terminal_owner_check`). Values pass only in a call's answer, never a file, event, log, or error.
- `crates/plugins/src/ui.rs`: plugin UI (docs/dev/plugin-ui.md): contributions and pages plugins publish, checked and bounded, each page's patches by revision (`vendetta-kit`'s `ui` diffs), and actions to the publishing plugin with its own arguments; `crates/plugins/src/calls.rs` is the call registry it shares with providers' calls.
- `plugins/dashboard`: the `vendetta-dashboard` plugin: the apps' Overview page from `overview` and `teams` (`page.rs`).
- `crates/plugins/src/services.rs`: services (docs/protocol.md, "Services"): methods supervised plugins serve (`set_services`)
  and the worker, plugins, the chooser, and agents call (`service_call` → `service_take`/`service_reply`), who may
  call each checked in the core, deadlines and bounds, and cancellation; plugins' own schedules are
  `vendetta-scheduler`'s `plugin_upsert`/`plugin_remove`.
- `plugins/ntfy`: the `vendetta-ntfy` plugin: posts each due alert from the worker's `notifications` to `[plugins.ntfy] url` with its token from `vendetta-credentials`, and reports each delivery (`notification_delivered`) so `vendetta notify test` fails with it.
- `plugins/desktop-alerts`: the `vendetta-desktop-alerts` plugin: shows each due alert with `notify-send` (Linux) or `osascript` (macOS), 3 s per attempt, its child killed with it (`PR_SET_PDEATHSIG`), and reports each delivery as ntfy does.
- `plugins/personal-hub`: the `vendetta-personal-hub` plugin: the Personal Hub as the `tasks` service (the
  hub's snapshot normalized to `vendetta-protocol`'s `tasks` contract) and the `personal-hub` service
  (`adapter.rs` runs the hub's executable; `mutation.rs` checks an owner's task edit), its reminders and
  captures as Master schedules with a `guard` (`hub.rs`: binding, reconciliation, delivery, acknowledgement,
  and `run_status`/`run_receipt` by schedule id), and `tasks` raised when the vault changes; `gate.rs` skips a pass, and reuses the projection, while what the hub
  reads is unchanged, for at most a minute, since each adapter call starts the hub's program. The core's part is
  `src/scheduling/dispatch.rs`'s `master`/`guard` and its `[vendetta-schedule ID]` run marker. The core and clients
  name no task plugin: they find the `tasks` service in `services {}`.
- `install.sh`: binary, config, integrations. `src/plugins/install/`: plugin-install.md.

## Config reload

Settings the worker holds are applied by `reload` in `src/worker/notifications.rs`; everything
else reads the config where it is used. A new setting the worker reads once at startup
needs a line there, or a reason in `Plan::new` to restart the worker. Fallible steps come
before any change, so a failed reload leaves the running config whole. Plugins read
`[master]` and `icons` besides their own table (`SHARED`); a plugin that reads another
section must add it there.

## Validation

Config reload changes also run `python3 tests/config_reload.py`, which edits the config of
an owned worker running two scripted plugins: off and on, one table changed, an invalid
edit, a burst of edits, `vendetta config reload`, and a socket change restarting the worker.

Services, `raise_event`, or plugin schedule changes also run `python3 tests/services.py`, which has an
owned worker supervise two scripted plugins: one serving a service and keeping schedules, one calling it,
checking callers, a 16 MiB payload, timeouts and cancellation never resent, the raised event, and the
plugin's end.

ntfy or alert delivery changes also run `python3 tests/ntfy.py`, which has an owned worker supervise
the real plugin against a loopback stand-in ntfy server: a post arrives with its token, a failing
server fails `vendetta notify test`, and no token in any log. Desktop alert changes run
`python3 tests/desktop_alerts.py`: a stand-in `notify-send` on PATH that succeeds, fails, or hangs.
Personal Hub changes also run `python3 tests/tmux_hub.py`, which has an owned worker supervise the real
plugin on a stand-in hub executable and checks only the configured Master's descendants reach its
service, `python3 tests/hub_poll.py`, which checks quiet passes leave the hub unread while a scheduled
reminder still runs on its second, and `cargo test -p vendetta-personal-hub` for its reminders' reconciliation.

Plugin UI or dashboard plugin changes also run `python3 tests/plugin_ui.py`, which has an owned
worker run the real messaging and dashboard plugins and a scripted one, and a paired device follow a
fixture agent's card between lanes by patch, run a chat menu action, and see a plugin's end close its page.

Owner check changes also run `python3 tests/owner_check.py`, which has an owned worker on an
owned tmux server refuse a probe in a detached window, under `run-shell -b`, and double-forked,
with why, and grant one in a shown window, a popup over an attached client, and a hidden one once
shown; and `python3 tests/project_file.py`. A test run with no terminal, as by an agent, gets
one from `owned_worker` (a pty it holds), so its own calls are the owner's; one that acts as the
owner from a chooser or shell in a window attaches a client to its session first
(`owned_worker.attach`).

Method changes, and edits to `docs/protocol.md` or `docs/app-protocol.md`, run the schema checks
(`tests/map.toml`): `src/control/methods/schema_tests.rs` fails while a method the worker serves
(its tables, the server's arms, the people and machine routes) is missing from the schema, or one
listed is no longer served; the crates' `schema` tests while one is missing from its page or
`docs/schema/` is stale.

Plugin or control-socket changes also run `python3 tests/plugin_supervision.py`, which
supervises the real `vendetta-app` and `vendetta-telegram` binaries and the example in
`docs/plugins.md` on owned state without credentials.

Performance changes to the worker or messaging compare `python3 tests/server_bench.py` before and
after, under `tests/slot --integration`: control methods, transcription through the speech service,
the app's pairing, snapshot and reconnects, and the worker tree's CPU, memory and launches while
idle and while agents run, on owned state.
