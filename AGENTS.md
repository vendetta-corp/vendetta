# Working on Vendetta

Vendetta is a Linux Rust TUI for navigating terminal sessions, tabs, and panes
with live Codex, omp, and Claude Code status. The chooser is a client of the
user's worker: agent, schedule, task, and history actions go through its control
socket, the same core methods the app and messaging use. Terminals stay local
for the pane tree and navigation. No credentials or network are required; optional
messaging is explicitly configured.

## Map

- `src/`: the `vendetta` binary: worker, scheduler, and CLI; lower areas are layer crates, `crates/{base,agents,people,projects,coordinator}`. Rows name modules (`agents::relay`). Each file starts with a `//!` line saying what it holds.
- `apps/tui`: the chooser, binary `vendetta-tui`, run as `vendetta tui`: a client of the worker's and terminals' sockets, as the apps are.
- `crates/`: `protocol` (wire types, client; `docs/protocol.md` is its contract, updated with any method or event change), `harness` (what the worker calls on a harness, the socket a harness plugin serves it on, and `Plugin`, the SDK each harness implements), `terminal`, `tmux`, `schedule` (schedules and their timing), `ui-common`, `hyprland-ui`, `dictation`, `transcription`, `voice`, `media`, `credentials`, `forge` (issues and PRs across forges), `secrets`, `secret-exec` (what `secret exec` and `save --from` run, output redacted), `http` (the strict client for writes), `chat-router`, `link` (a link's channels and pipes).
- `plugins/`: one binary each, supervised by the worker: `app`, `telegram`, `discord`, `terminal-{tmux,kitty}`, `hud`, `hud-kitty`, `dictation`, `dictation-hyprland`, `dictation-macos` (Swift), `shortcuts`, `speech`, `{claude,git}-proxy`, `tools`, `tailscale`, `github`, `ntfy`, `personal-hub`, `webhooks`, `dashboard`, `apps`, `proton-pass`, `forges`, `harness-{agy,opencode,codex,omp,claude}` (`-claude` also the Mod's helper). `docs/plugins.md` says how to write one.
- `integrations/`: the `vendetta` skills (`skills/`), the Master's launchers and prompts, and units. What runs inside a harness is in its plugin's `integrations/`: the Claude Mod, omp's extension, OpenCode's plugin.
- `web/` and `ios/`: the apps, clients of the app plugin's transport. `website/`: vendetta.sh and docs.vendetta.sh.
- `docs/`: user docs; `docs/dev/`: area rules for `src/`. `tests/`: integration tests, and `map.toml`, which checks each change needs.

## Read before you change an area

Each area's file holds its rules, file notes, and tests.

| Touching | Read first |
|---|---|
| timers, loops, `/proc` scans, caches, UI redraws | `PERFORMANCE.md` |
| `crates/chat-router`: routing, checkpoints, the `Transport` trait | `crates/chat-router/AGENTS.md` |
| `plugins/telegram` | `plugins/telegram/AGENTS.md` and `crates/chat-router/AGENTS.md` |
| `plugins/discord` | `plugins/discord/AGENTS.md` and `crates/chat-router/AGENTS.md` |
| `plugins/app` (the app transport, media, marks), `web/`, `ios/` | `docs/dev/apps.md` (beside it: `web-impact.md` e2e map, `apps-ios-checks.md`, `apps-command.md`, `apps-ios-build.md`) and `crates/chat-router/AGENTS.md` |
| `plugins/harness-claude` (the Mod in its `integrations/`), native bridges (`agents::native`, `crates/harness/src/native.rs`) | `plugins/harness-claude/AGENTS.md` |
| terminals and keys: `crates/terminal`, `crates/tmux`, `terminals`, `plugins/terminal-*`, `plugins/shortcuts` | `crates/terminal/AGENTS.md` |
| `plugins/hud`, `crates/hyprland-ui` | `plugins/hud/AGENTS.md` |
| `plugins/hud-kitty` | `plugins/hud-kitty/AGENTS.md` |
| dictation and speech: `plugins/{dictation*,speech,voice-*}`, `crates/{dictation,transcription,voice}` | `plugins/dictation/AGENTS.md` |
| `plugins/claude-proxy`, `claude_proxy` | `plugins/claude-proxy/AGENTS.md` |
| `plugins/tools`, `tools` | `plugins/tools/AGENTS.md` |
| `plugins/git-proxy`, `git_proxy`, `crates/git-proxy` | `plugins/git-proxy/AGENTS.md` |
| `plugins/tailscale`, `people::tailnet` | `plugins/tailscale/AGENTS.md` |
| `plugins/proton-pass` | `plugins/proton-pass/AGENTS.md` |
| `plugins/{harness-{agy,opencode,codex,omp},scopes}` | that plugin's `AGENTS.md` |
| the chooser: `apps/tui`, `chooser` | `docs/dev/chooser.md`, `docs/dev/chooser-start.md` |
| the chooser's secret requests and Settings tab: `apps/tui/src/secrets_ui.rs`, `apps/tui/src/plugin_page/controls.rs` | `docs/dev/chooser.md` and `docs/dev/chooser-secrets.md` |
| agents: `agents`, `control::methods`, `projects`, schedules (`crates/scheduler`, `scheduling`), webhooks | `docs/dev/agents.md` |
| teams, mutes, the manager relay: `agents::{teams,mutes,relay}`, `workflows/default/` | `docs/dev/teams.md` and `docs/dev/agents.md` |
| people, sharing, sandboxes, providers: `people`, `plugins/github` | `docs/dev/people.md` |
| worker: `worker`, `control::server`, `crates/secrets`, `crates/plugins`, `plugins` (supervision, commands, services), `crates/protocol`, `crates/ui-common`, alerts, ntfy, Personal Hub | `docs/dev/worker.md` |
| plugin UI: slots, plugin pages, `plugins/dashboard`, `crates/plugins/src/ui.rs`, the apps' renderers | `docs/dev/plugin-ui.md`; the iOS and chooser renderers also `docs/dev/plugin-ui-clients.md`; `plugins/dashboard` also `docs/dev/plugin-ui-dashboard.md`; providers, `people::connections`, the Claude proxy's picker also `docs/dev/plugin-ui-providers.md`; settings pages also `docs/dev/plugin-ui-settings.md`, and `crates/secrets/src/page.rs` `docs/dev/plugin-ui-secrets.md` |
| diff elements, page marks, `plugins/diff` | `docs/dev/plugin-ui-diffs.md` and `docs/dev/plugin-ui.md` |
| forges: `crates/forge`, `plugins/forges` | `docs/dev/forges.md`, `docs/dev/forges-pages.md`, and `docs/dev/plugin-ui.md` |
| `plugins/apps`, `marketplace/` | `plugins/apps/AGENTS.md` |
| `coordinator` | `docs/dev/coordinator*.md` |
| `hosts` | `docs/dev/hosts.md` |
| `workflows` | `docs/dev/workflows.md` |
| `website/` | `website/AGENTS.md` |
| `.claude/`, `.omp/`, `.githooks/`, `scripts/dev-hooks/` | `docs/dev/dev-hooks.md` |

## Behavior every change preserves

- tmux is optional. Agents are discovered from `/proc` and identified by boot,
  PID, and process start time; a tmux pane is only where an agent is shown.
  Process keys use the boot, conversation keys the provider session; neither
  names a tmux socket. Agents outside every tmux server are listed under their
  git project, controlled through native channels and signals, and never targeted
  by tmux commands; agents inside another tmux server stay unlisted, as do those
  outside whose environment names another state directory, such as an owned
  test's fixtures. One worker and scheduler serve each user. tmux is the
  `terminal-tmux` plugin the worker supervises, like any terminal; its `socket` picks
  the one tmux server, and a process naming another tmux server uses no tmux.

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
  `cargo nextest run -p CRATE NAME`, and the integration test you change, through
  `tests/slot --integration python3 tests/X.py`.
- **Before you report or merge:** `python3 tests/run.py --changed main --run`, once: the gate,
  about a minute and light: rustfmt on changed files, clippy and nextest on the changed packages
  and their direct dependents, web tsc and related unit tests, doc caps
  ([numbers](docs/dev/gate.md)). A failure that passes on its one rerun alone is a flake to report.
- Deploy runs `--tier deploy` once a round: every integration test, the web e2e, the whole
  workspace's Rust checks; nightly `--tier nightly`. Never for one change.

Extension changes:
`bun install --frozen-lockfile --ignore-scripts`, then `bun test tests/omp.test.ts tests/opencode.test.ts`.

Run every build and test through `tests/slot` (shared, low-priority, capped slots); an integration test
there gets its own XDG folders and fails if it leaves files in the real runtime folder. A new test gets a map entry and `tier` (anything that builds `itest`, spawns a worker, browser, container, or VM is `deploy` or `nightly`), marked
`exclusive` if it holds the desktop, a fixed port, the container runtime, or timing, `dirs = "real"` if it runs rootless Podman, and
waits on events and `VENDETTA_TEST_<NAME>_MS` timers, never fixed sleeps.

Live tests must use their own sessions and clients, preserve user sessions, and
detach their client before removing their session. Raw terminal output can hold partial redraws;
assert navigation results or rendered screen state. Keep captured transcripts and
credentials out of the repo. Never repurpose `HOME` or `CODEX_HOME` in tests.

## Changes and commits

Keep changes focused; keep unrelated user edits. Update `docs/`, the `website/` pages, the README where
it says the same thing, and the example config when public behavior or defaults change. Update the
`vendetta*` skills (`integrations/skills/`) when what agents send the owner, or how, changes. No compatibility shims or migrations unless requested.
`git worktree remove` a merged branch's worktree.
New rules go in the area's file, never here; a new area gets its own file and a row.
