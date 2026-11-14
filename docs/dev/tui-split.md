# TUI split: design

Goal (owner): the TUI is a separate app, like iOS and web. It depends on a client
library and wire types, never on the worker's code.

Status: design only. Nothing has moved yet.

## Where it stands

The chooser is about 32,600 lines (about 9,000 of them tests) compiled into the
`muxscope` binary alongside the worker. That covers `src/ui.rs`, `src/ui/`, every
`src/*_ui.rs`, `dialog`, `chooser_layout`, `keys`, `preview`, `graphics`, `screen`,
`navigation`, `visibility`, and `server`. The bare `muxscope` command runs it, and
`muxscope popup` runs it too.

### Already through the worker

`src/server.rs` is a control-socket client. It uses `muxscope_protocol::Client` under the
`chooser` identity. The chooser reads `list_agents`, `list_history`, `project_files`,
`services`, `service_call` (tasks), the typed `ScheduleSnapshot`, `overview`, and `canvas`.
It subscribes to the topics `Agents`, `History`, `ProjectFiles`, `Tasks`, `Services`, and
`Resync`. Every action is a worker method:
- agents: `create_agent`, `rename_agent`, `close_agent`, `interrupt_agent`, `send_message`;
- `ResumeAgent`;
- teams: `Assign`, `Release`, `Mute`, `KeepAgents`;
- `PlanHistoryDeletion`;
- project files: `trust_project`, `approve_project_item`, `start_declared`;
- canvas: `canvas_move`, `canvas_tidy`, `canvas_color`;
- `focus_machine_agent`, and `screen` for machine agents.

`desktop::focus_window` also goes through the worker.

### Through the host protocol (local, direct)

Through `crate::host::Hosts`, the chooser talks straight to the host plugins' sockets:
`muxscope_host::rpc::Remote::discover`, the contract in `docs/hosts.md`. It uses them for:
- the pane tree: `panes`, `sessions`, `server_key`;
- `screen` and `fit` for preview;
- pinned `input`;
- `rename`, `close`, `create_session`;
- `open`/`show`, `popup`, `native_chooser`;
- `current_viewport`, `current_pane`, `graphics_pass`, `innermost`.

This API already exists, is documented, and is local only. The TUI keeps it.

### Coupling to cut (chooser → core, in-process)

| What | Where | Replace with |
|---|---|---|
| `codex::Agent`, `codex::State`, `codex::project`, `codex::process_start` | ui.rs, ui/keys.rs, navigation, launch_ui | `muxscope_protocol::AgentInfo` / `State` / `process`; project from the listing |
| `history::Entry`, `Activity`, `live_entries`, `same_server`, `server_namespace` | ui.rs (19 uses), rebuild, draw, keys, navigation | a protocol `HistoryEntry`; live entries built from `list_agents` |
| `scheduling::{Record, Run, Schedule, Snapshot, local_zone}` | ui.rs, screen.rs, event_loop | `rpc::schedules` types plus `kit::schedules` |
| `lifecycle::{conversation, Place, TopicRef}`, `deletion::*`, `launch::ResumeAgent` | ui.rs, draw | protocol types (`ResumeAgent` already has an rpc twin) |
| `project_file::Listing` | project_file_ui | protocol type |
| `names::key`, `titles::claude`, `providers::{LAUNCHABLE, recover_metadata}` | ui.rs, overview, navigation, scheduling_ui | protocol / `kit::names`; `recover_metadata` stays in the worker |
| `harnesses::{models, efforts, team, default_provider}`, `terminal::configured` | launch_ui, ui/keys.rs | the worker's existing `launch_options` (the apps use it) |
| `config::Config`, the whole worker config, plus `master_start`/`harnesses`/`terminal::configure` in `main` | main.rs → `ui::run` | the TUI parses only its own settings |
| `host::{Hosts, Host, Pane = Pane<codex::Agent>}` (core launch rules included) | everywhere | a host-protocol client in `crates/host` with `Pane<AgentInfo>` |
| `codex::Monitor` (a /proc scan in-process), `ranked_agents` | navigation.rs (`popup`, `master-focus`, `last-agent`, `agent-focus`) | `list_agents` / `focus_agent` through the worker |

### Coupling the other way (core → chooser modules)

These must be cut first, or the core can't compile without the chooser:

- `config.rs` → `chooser_layout::Layout` and `keys::{Keys, Action}`;
- `scheduling.rs` → `scheduling_ui::describe_cron`, and `overview.rs` → `scheduling_ui::finished`;
- `mcp_control/canvas.rs` → `tasks_ui::TaskList`;
- `mcp_control/agents.rs` → `screen::runs`;
- `control_server.rs` and `mcp_control/desktop.rs` → `visibility::runtime_file`;
- `shortcut.rs` → `visibility::forward_master` and `navigation::popup`.

### State and identity

- `chooser.json` (hide-exited, file-open) is the client's own state, so it moves with the TUI.
- Chooser registration (`ui-common::visibility`) is checked by pid and start time. The worker
  doesn't care which binary that pid runs, so a new binary keeps owner rights.
- `Server::connect` refuses a worker whose `welcome().tmux_socket` differs from the
  chooser's. That's a tmux assumption in the handshake. Keep it for now; it goes when the
  chooser stops needing one tmux server.

### Tests that depend on the coupling

- Unit tests:
  - `src/ui/tests.rs` (4,126 lines) and the tests for `canvas_ui`, `overview_ui`,
    `launch_ui`, `scheduling_ui`, and `keys` build core types directly (`codex::Agent`,
    `history::Entry`, `scheduling::Record`) and use `crate::test_support`;
  - `host.rs`'s `#[cfg(test)] local_tmux` gives unit tests an in-process tmux.
- Integration tests:
  - about 25 `tests/tmux_*.py` and `kitty_*.py` scripts, plus `machines.py`, `sharing.py`,
    `auto_delete.py`, `hostless_control.py`, and `shortcuts.py`, run
    `target/release/muxscope` with no subcommand, or `popup`, against an owned worker;
  - the `host-tmux` key bindings (`plugins/host-tmux/src/main.rs`) and the Kitty kitten
    launch the chooser through the `program` argv the worker hands them.
- `tests/map.toml` paths name `src/ui*` and `src/*_ui.rs`.

## Target

```
apps/tui/          crate muxscope-tui, binary `muxscope-tui`
  depends on: muxscope-protocol (wire types + Client), muxscope-host (host-protocol client),
              muxscope-ui-common, muxscope-kit, muxscope-app-wire, ratatui, crossterm, tui-term
  never on:   the `muxscope` crate (a binary; the crate graph enforces it)
```

- `muxscope-tui` is the app. The `popup`, `--overview`, `--focus`, and `--client` flags
  move to it.
- With no subcommand, `muxscope` execs `muxscope-tui` with the same arguments. Habits and
  tmux bindings keep working, and the worker binary drops ratatui, tui-term, png, and
  ab_glyph.
- Host bindings and `shortcut` name `muxscope-tui` directly.
- `install.sh` installs both binaries.

### Transport: the control socket, plus the host protocol

Recommendation: the worker's control socket, through a typed client in `crates/protocol`,
plus the host protocol for terminals. Not the app transport. Reasons:

- The app transport belongs to the messaging plugin. It is optional, built for paired
  remote devices, and chat-shaped. The TUI needs the pane tree, pinned input, preview, and
  popups, which only exist locally and which the app transport doesn't carry. Routing them
  through messaging would add a hop and make the TUI depend on an optional plugin.
- The control socket already authorises the chooser by `SO_PEERCRED` (the owner's chooser
  identity). The app transport would need pairing for a local process.
- Phase 3 already started typed worker RPC in `crates/protocol`. The TUI split finishes it:
  one typed request per method the TUI uses.
- "Like iOS and web" is a statement about the boundary, not the wire: a client crate, wire
  types, and the shared kit. Where the worker and app transport return the same shape
  (`overview` is passed through as-is), the TUI decodes into `app-wire` types and calls the
  same `kit` functions as the apps.
- The two transports carry the same core methods, so a shared client layer over both gives
  little now. A remote TUI already works over SSH. If one is ever wanted without SSH, add it
  then as a second `Transport` behind the same typed client.

### What only the TUI needs

These stay local and need no new API:

- **Pane tree, navigation, preview, pinned input, popups, rename/close/new session:** the
  host protocol (`docs/hosts.md`). The client half of `Hosts` (discovery, the `Backend`
  over `rpc::Remote`, viewport nesting from ancestry) moves into `crates/host` as
  `HostClient`. Launch rules (`Host for Hosts`, `place`, `Receipt`, `Guard`) stay in the
  worker.
- **Placing agents on panes** (`place_agents`): stays in the client. It joins
  `list_agents` (which already carries each pane's placements) with the host's panes.
- **Alt keys and global keys:** the host plugins bind them already, and they run the TUI's
  argv. `muxscope shortcut` stays in the worker; it decides where a key acts and floats
  `muxscope-tui`.
- **Navigation commands** (`master-focus`, `last-agent`, `agent-focus`, `agents-focus`,
  `agents-layout`, `open`): today they scan /proc in-process. They become worker methods
  (`focus_agent` exists; add `focus_master` and `focus_previous`), called by thin `muxscope`
  subcommands. They aren't the TUI.
- **Kitty graphics and font lookup** (`graphics.rs`, `fc-match`): TUI only.
- **Chooser settings:** `view`, `focus`, `expand`, jumps, `icons`, `refresh_ms`, `sort`,
  `preview`, `[layout]`, `[keys]`, `[history]`, and `[compact]`. The TUI parses them;
  the worker stops parsing them (see the decisions).

### Shared kit reuse

The TUI uses `crates/kit` where the apps already agree:

- `kit::schedules`: run labels, targets, and schedule/run parsing. Replaces parts of
  `scheduling_ui`, and core's `describe_cron` moves to the kit too.
- `kit::tasks`: status and priority labels, and order (replaces `tasks_ui` ordering).
- `kit::dashboard`: lanes and filters for the overview's side panel. Only until plugin-ui
  moves them into the dashboard plugin.
- `kit::names`, `kit::providers`, `kit::team`, and `kit::text` (search folding):
  validation, connector lines, and team labels.

What the TUI doesn't share:

- `kit::tree` and the chat engine. They model chats and topics; the TUI's tree is panes and
  tabs.
- `ui-common::rank` against `kit::tree::priority`: compare during step 4, and keep one.

## Overlap with plugin-ui

Plugin-ui moves the dashboard lanes and filters out of core and the kit into
`plugins/dashboard`. The plugin publishes declarative pages (layouts and elements) for
slots. The TUI's overview (`overview_ui.rs`: canvas plus the side list) overlaps in two ways:

- The overview side list is the same lanes. Once the dashboard plugin owns them, the TUI
  either renders the plugin's page or keeps its own list. Until then, nothing changes, and
  the TUI split doesn't touch overview logic beyond types.
- The canvas board (`canvas.rs` in the worker, `canvas_ui.rs` in the TUI) isn't part of
  plugin-ui and stays.

Later, the TUI gets a plugin-page renderer in ratatui: lanes/columns, list, stack, tabs,
agent row, chips, badge, text, button, empty state. It renders inside a TUI slot (a screen
key, like `w` today). Plugin-ui's schema should mark elements that have no terminal form
(images, colour-only cues), so the TUI can skip them as it skips unknown kinds.

## Phases

Main builds, passes `cargo test --workspace`, and keeps the TUI working after each phase.
Each phase is one branch and one merge.

1. **Cut the reverse dependencies.** No behaviour change. Move these:
   - `Layout`, `Keys`, and `Action` into a `chooser_config` module that the worker doesn't use;
   - `describe_cron` and `finished` into `kit::schedules`;
   - `TaskList` into protocol or the kit;
   - `screen::runs` into `crates/host`;
   - `runtime_file` into `ui-common`.

   Then the worker builds with no `*_ui` module in scope.
2. **Wire types.** Add protocol types and typed requests for everything in the table above.
   Switch the chooser to `AgentInfo`, `HistoryEntry`, schedule, deletion, lifecycle, and
   project-file wire types, and to `launch_options`. Delete the chooser's uses of
   `codex::`, `history::`, `harnesses::`, `scheduling::`, `lifecycle::`, and `names::`.
   This is the largest step, mostly in `ui/tests.rs` fixtures. Update `docs/protocol.md`.
3. **Host client.** Extract `HostClient` into `crates/host`; the worker's `Hosts` wraps it.
   The chooser uses `HostClient` alone. Unit tests get a fake `Backend` in place of
   `local_tmux`.
4. **Navigation through the worker.** Add `focus_master` and `focus_previous`. Turn
   `navigation.rs` into calls, so no /proc scans remain outside the worker. Run
   `tmux_master_focus.py`, `tmux_smoke.py`, and `kitty_host.py`.
5. **Move.** `git mv` the chooser files into `apps/tui`. Then:
   - add the `muxscope-tui` binary, and make bare `muxscope` exec it;
   - switch the host-tmux bindings, the kitten, and `shortcut` to `muxscope-tui`;
   - update `install.sh`, Python tests (`BINARY`), `tests/map.toml`, and
     `docs/dev/chooser.md`, which becomes `apps/tui/AGENTS.md` with a row in the root table;
   - drop ratatui, tui-term, png, and ab_glyph from the worker.

   Run the whole tmux/kitty suite.
6. **Kit reuse.** Swap duplicated labels and orderings for kit calls, with fixtures in
   `fixtures/kit` where the TUI's wording differs from the apps'.
7. **Later, after plugin-ui:** the ratatui renderer for plugin pages, and the overview side
   list from the dashboard plugin.

Steps 1, 3, and 4 are independent and can run in parallel. Step 2 waits for step 1, and
step 5 waits for steps 2 to 4.

## Risks

- **Merge pain.** Step 5 moves about 32k lines while TUI branches are open
  (`filesection-tui`, `machines-tui`, `sharing-tui`, `teamtags-tui` exist). Do it as a pure
  `git mv` in its own commit, when no TUI branch is in flight, so rebases follow renames.
- **Type drift.** `codex::Agent` and `history::Entry` carry fields the wire types don't, such
  as `exited`, and machine fields that `machines_ui::assign` adds. Missing ones must be
  added to the wire, not recomputed in the client. Step 2 needs rendered-screen checks, not
  only unit tests.
- **Owner rights.** Registration is by pid, but the "no agent among its ancestors" check
  and the popup path must still hold once `muxscope` execs `muxscope-tui`. Exec, not spawn,
  keeps the pid.
- **Two binaries out of step after install.** The worker and the TUI version separately, and
  the TUI must accept a worker that lacks a method, as the apps do. The welcome carries a
  version; show it in the header on mismatch.
- **Performance.** No new hops: the same socket calls, and panes still come straight from
  the hosts. Measure frame and scan time before and after step 2 (chooser bench, per the
  perf baseline).
- **Plugin-ui timing.** If the dashboard plugin lands first, the overview's side list
  changes owner mid-split. Step 6 waits for it.

## Owner decisions

1. **Binary and launch.** I recommend `apps/tui` with binary `muxscope-tui`, and bare
   `muxscope` execs it, so your keys and habit stay. The alternative is that bare
   `muxscope` prints help and you run `muxscope-tui` yourself.
2. **Transport.** I recommend the control socket plus the host protocol, not the app
   transport (reasons above). A remote TUI without SSH isn't planned.
3. **Config.** I recommend moving the chooser settings (`view`, `focus`, `[layout]`,
   `[keys]`, `[history]`, `[compact]`, and so on) under a `[tui]` table in `config.toml`.
   That's a one-time edit of your config, with no compatibility code. The alternative is
   leaving them at the top level, read only by the TUI.
4. **Navigation commands.** `master-focus`, `last-agent`, `agent-focus`, and the rest stay
   `muxscope` subcommands backed by new worker methods (recommended). The alternative is
   moving them into `muxscope-tui`.
5. **Overview after plugin-ui.** Does the TUI render the dashboard plugin's page (one
   dashboard everywhere), or keep its native side list?
