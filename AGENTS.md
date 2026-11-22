# Working on Vendetta

Vendetta is a Linux Rust TUI for navigating terminal sessions, tabs, and panes
with live Codex, omp, and Claude Code status. The chooser is a client of the
user's worker: agent, schedule, task, and history actions go through its control
socket, the same core methods the app and messaging use. Terminal hosts stay local
for the pane tree and navigation. No credentials or network are required; optional
messaging is explicitly configured.

## Map

- `src/`: the `vendetta` binary: worker, scheduler, and CLI, a module per area (the table below). Each file starts with a `//!` line saying what it holds.
- `apps/tui`: the chooser, binary `vendetta-tui`, run as `vendetta tui`: a client of the worker's control socket and the hosts' sockets, like the apps of the app transport.
- `crates/`: `protocol` (wire types, client; `docs/protocol.md` is its contract, updated with any method or event change), `harness` (what the worker calls on a harness, the socket a harness plugin serves it on, and `Plugin`, the SDK each harness implements), `host` and `tmux` (terminal hosts), `schedule` (schedules and their timing), `ui-common`, `hyprland-ui`, `dictation`, `transcription`, `voice`, `media`, `credentials`, `forge` (issues and pull requests across forges), `secret-exec` (what `vendetta secret exec` and `save --from` run: values in a command's environment, stdin, or private files, redacted from its output), `http` (the strict client for requests that change something), `chat-router` (the router the chat platforms share).
- `plugins/`: one binary each, supervised by the worker: `app`, `telegram`, `discord`, `host-tmux`, `host-kitty`, `hud`, `hud-kitty`, `dictation`, `dictation-hyprland`, `dictation-macos` (Swift), `shortcuts`, `speech`, `claude-proxy`, `git-proxy`, `tailscale`, `github`, `ntfy`, `personal-hub`, `webhooks`, `dashboard`, `proton-pass`, `forges`, `harness-gemini`, `harness-aider`, `harness-opencode`, `harness-codex`, `harness-omp`, `harness-claude` (the Claude Mod, its helper and installer; not yet run by the worker). `docs/plugins.md` says how to write one.
- `integrations/`: the `vendetta` skills (`skills/`), the Master's launchers and prompts, and units. What runs inside a harness is in its plugin's `integrations/`: the Claude Mod, omp's extension, OpenCode's plugin.
- `web/` and `ios/`: the apps, clients of the app plugin's transport.
- `website/`: vendetta.sh and docs.vendetta.sh (Astro, Cloudflare Pages), their films and captures; the docs site copies pages from `docs/`; media lives in R2, never git.
- `docs/`: user docs; `docs/dev/`: area rules for `src/`. `tests/`: integration tests, and `map.toml`, which checks each change needs.

## Read before you change an area

Each area file holds that area's rules, file notes, and tests. Read it before editing there.

| Touching | Read first |
|---|---|
| `crates/chat-router`: routing, checkpoints, the `Transport` trait | `crates/chat-router/AGENTS.md` |
| `plugins/telegram` | `plugins/telegram/AGENTS.md` and `crates/chat-router/AGENTS.md` |
| `plugins/discord` | `plugins/discord/AGENTS.md` and `crates/chat-router/AGENTS.md` |
| `plugins/app` (the app transport, media, marks), `web/`, `ios/` | `docs/dev/apps.md` (e2e map: `docs/dev/web-impact.md`; iOS checks: `docs/dev/apps-ios-checks.md`) and `crates/chat-router/AGENTS.md` |
| `plugins/harness-claude` (the Mod in its `integrations/`), native bridges (`src/agents/native.rs`, `crates/harness/src/native.rs`) | `plugins/harness-claude/AGENTS.md` |
| hosts and keys: `crates/host`, `crates/tmux`, `src/hosts/`, `plugins/host-*`, `plugins/shortcuts` | `crates/host/AGENTS.md` |
| `plugins/hud`, `crates/hyprland-ui` | `plugins/hud/AGENTS.md` |
| `plugins/hud-kitty` | `plugins/hud-kitty/AGENTS.md` |
| dictation and speech: `plugins/dictation*`, `plugins/speech`, `crates/{dictation,transcription,voice}` | `plugins/dictation/AGENTS.md` |
| `plugins/claude-proxy`, `src/claude_proxy.rs` and `src/claude_proxy/`, shared skills and MCP servers | `plugins/claude-proxy/AGENTS.md` |
| `plugins/git-proxy`, `src/git_proxy.rs`, `crates/git-proxy` | `plugins/git-proxy/AGENTS.md` |
| `plugins/tailscale`, `src/plugins/tailnet.rs` | `plugins/tailscale/AGENTS.md` |
| `plugins/proton-pass` | `plugins/proton-pass/AGENTS.md` |
| `plugins/harness-gemini` | `plugins/harness-gemini/AGENTS.md` |
| `plugins/harness-aider` | `plugins/harness-aider/AGENTS.md` |
| `plugins/harness-opencode` | `plugins/harness-opencode/AGENTS.md` |
| `plugins/harness-codex` | `plugins/harness-codex/AGENTS.md` |
| `plugins/harness-omp` | `plugins/harness-omp/AGENTS.md` |
| the chooser: `apps/tui`, `src/chooser/` | `docs/dev/chooser.md` |
| the chooser's secret requests and Settings tab: `apps/tui/src/secrets_ui.rs`, `apps/tui/src/plugin_page/controls.rs` | `docs/dev/chooser.md` and `docs/dev/chooser-secrets.md` |
| agents: `src/agents/`, `src/control/methods*`, `src/projects/`, schedules (`src/scheduling*`), webhooks | `docs/dev/agents.md` |
| teams, mutes, the manager relay: `src/agents/{teams,mutes,relay}.rs`, `integrations/manager-prompt.md` | `docs/dev/teams.md` and `docs/dev/agents.md` |
| people, instances, sharing, machines, providers: `src/people/`, `plugins/github` | `docs/dev/people.md` |
| worker: `src/worker/`, `src/control/server*`, `src/plugins.rs` and `src/plugins/` (supervision, commands, services), `crates/protocol`, `crates/ui-common`, alerts, ntfy, Personal Hub | `docs/dev/worker.md` |
| plugin UI: slots, plugin pages, `plugins/dashboard`, `src/plugins/ui.rs`, the apps' renderers | `docs/dev/plugin-ui.md`; the iOS and chooser renderers also `docs/dev/plugin-ui-clients.md`; `plugins/dashboard` also `docs/dev/plugin-ui-dashboard.md`; providers, `src/people/connections.rs`, the Claude proxy's picker also `docs/dev/plugin-ui-providers.md`; settings pages also `docs/dev/plugin-ui-settings.md`, and `src/secrets/page.rs` `docs/dev/plugin-ui-secrets.md` |
| diff elements, page marks, `plugins/diff` | `docs/dev/plugin-ui-diffs.md` and `docs/dev/plugin-ui.md` |
| forges: `crates/forge`, `plugins/forges` | `docs/dev/forges.md`, `docs/dev/forges-pages.md`, and `docs/dev/plugin-ui.md` |
| `website/`, or a public behaviour or default the sites or `docs/` describe | `website/AGENTS.md` |

## Behavior every change preserves

- tmux is optional. Agents are discovered from `/proc` and identified by boot,
  PID, and process start time; a tmux pane is only where an agent is shown.
  Process keys use the boot, conversation keys the provider session; neither
  names a tmux socket. Agents outside every tmux server are listed under their
  git project, controlled through native channels and signals, and never targeted
  by tmux commands; agents inside another tmux server stay unlisted, as do those
  outside whose environment names another state directory, such as an owned
  test's fixtures. One worker and scheduler serve each user. tmux is the
  `host-tmux` plugin the worker supervises, like any host; its `socket` picks
  the one tmux server, and a process naming another tmux server uses no tmux host.

- Agents learn what reaches the owner from the `vendetta` skill
  (`integrations/skills/vendetta`), which Claude reads from its Mod's folder; the
  Mod and the omp extension add one line pointing at it to each root session's
  system prompt, never a teammate's or task agent's.
- Match status records to both PID and Linux process start time. Quiet output
  alone must not make a running agent idle.
- Status hooks only observe events. The OMP/OpenCode native bridge may answer
  ordinary questions and deliver images through guarded provider APIs; only the owner
  makes approval decisions. Integration errors must not break the local provider UI;
  never persist prompts, answers, messages, or tool arguments in Vendetta state
  (notes between people aside: `docs/dev/people.md`; the owner's voice recordings
  in the app's media store aside: `crates/chat-router/AGENTS.md`).
- Preserve other hooks, extensions, and existing config when installing.
- The worker, scheduler, and plugins exit on any panic, including in background
  threads, and when a main loop's heartbeat stays quiet past its limit, so their
  supervisor restarts them; never leave a half-dead or hung process running.
  Keep every blocking operation in a watched loop bounded below that limit.


## Validation

- **While working:** test only what you touch: `cargo check -p CRATE`,
  `cargo nextest run -p CRATE NAME`, and the integration test you are changing, through
  `tests/slot --integration python3 tests/X.py`.
- **Before you report or merge:** `python3 tests/run.py --changed main --run`, once: every
  check the diff needs, from `tests/map.toml`. Rerun a failure alone; one that then passes
  is a flake to report, no reason to rerun all. Team members skip it; their
  manager runs it after merging.
- **Never** run `--all` or the whole suite for one change; a manager runs it once per batch.

Rust changes need `cargo fmt --all --check`, `tests/rust-tests`, and
`cargo clippy --workspace --all-targets --locked -- -D warnings`. Extension changes use
`bun install --frozen-lockfile --ignore-scripts`, then `bun test tests/omp.test.ts tests/opencode.test.ts`.

Run every build and test through `tests/slot` (shared slots, a low-priority capped slice). A new test gets a map entry, marked
`exclusive` if it holds the desktop, a fixed port, the container runtime, or timing, and
waits on events and `VENDETTA_TEST_<NAME>_MS` timers, never fixed sleeps.

Live tests must use their own sessions and clients, preserve user sessions, and
detach their client before removing the owned session. Wait for rendered state
instead of assuming a fixed delay. Raw terminal output can contain partial redraws;
assert navigation results or rendered screen state. Keep captured transcripts and
credentials out of the repository. Never repurpose `HOME` or `CODEX_HOME` in tests.

## Changes and commits

Keep changes focused and preserve unrelated user edits. Commit each meaningful
change before starting the next independent change. Update `docs/`, the README where
it says the same thing, and the example config when public behavior or defaults change. Update the `vendetta`,
`vendetta-pages`, and `vendetta-alerts` skills when what an agent can send the owner,
or how it reaches them, changes. Do not add compatibility shims or migrations unless
requested.
New rules go in the area's file (the table above), never here; a new area gets its own file and a row.
