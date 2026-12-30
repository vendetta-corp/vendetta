# Working on Vendetta

Linux Rust TUI and worker for navigating terminal sessions and controlling Codex, omp, Claude Code and
other harnesses. Every client (the chooser, web, iOS, messaging) acts through the worker's control socket;
terminals stay local for panes and navigation.

## Map

- `src/`: the `vendetta` binary (worker, scheduler, CLI); layer crates in `crates/{base,agents,people,projects,coordinator}`. Each file starts with a `//!` line saying what it holds.
- `apps/tui`: the chooser (`vendetta tui`). `web/`, `ios/`: the apps, clients of `plugins/app`. `website/`: vendetta.sh and docs.
- `crates/`: shared libraries; `protocol` is the wire contract (`docs/protocol.md` changes with any method or event); `harness` is the plugin contract and `keeper` keeps a harness's session (their `AGENTS.md`).
- `plugins/`: one binary each, supervised by the worker (`docs/plugins.md`). `integrations/`: the `vendetta` skills, Master launchers, units.
- `docs/`: user docs; `docs/dev/`: area rules. `tests/`: integration tests and `map.toml`.

## Rules for an area

A folder's `AGENTS.md` holds its rules: read it before changing that folder. For `src/` and the apps read
the matching `docs/dev/` file first: `agents.md` (agents, control methods, projects, schedules), `teams.md`,
`worker.md` (worker, plugins, protocol, secrets, alerts), `chooser*.md`, `apps*.md` (`plugins/app`, `web/`,
`ios/`), `plugin-ui*.md`, `people.md`, `forges*.md`, `coordinator*.md`, `hosts.md`, `workflows.md`,
`instances.md`, `dev-hooks.md` (`.claude/`, `.githooks/`). "Behavior to preserve" there is the owner's rules: change it only when
asked, and add new ones to it. Timers, scans, caches, redraws: `PERFORMANCE.md`.
Folders ruled from elsewhere: `crates/{tmux,terminal}`, `plugins/{terminal-*,shortcuts}` →
`crates/terminal/AGENTS.md`; `crates/hyprland-ui` → `plugins/hud/`; `crates/{dictation,transcription,voice}`,
`plugins/speech` → `plugins/dictation/`; `crates/git-proxy` → `plugins/git-proxy/`; `marketplace/` →
`plugins/apps/`; `agents::native` → `plugins/harness-claude/`; `crates/telegram`,
`plugins/telegram-group` → `plugins/telegram/AGENTS.md`.

## Invariants

- tmux is optional. Agents are found in `/proc`, keyed by boot, PID and process start time; a pane is only where one is shown. Agents outside tmux are listed by git project and controlled through native channels; agents in another tmux server, or whose environment names another state directory, stay unlisted. One worker and scheduler per user.
- Match status records to PID and process start time. Quiet output alone never makes a running agent idle.
- Hooks only observe. Only the owner decides approvals. Integration errors never break the provider's UI. Never persist prompts, answers, messages or tool arguments (exceptions: `docs/dev/people.md`, `crates/chat-router/AGENTS.md`, and the message log, `crates/message-log`, alone: its words go to no log line, error or fixture; OpenCode's plugin also keeps its transcripts, `plugins/harness-opencode/AGENTS.md`, and agy's a copy of its databases, `plugins/harness-agy/AGENTS.md`).
- Root sessions get one system-prompt line pointing at the `vendetta` skill; teammates and task agents don't.
- Installing preserves other hooks, extensions and config. No credentials or network are required; messaging is opt-in.
- Worker, scheduler and plugins exit on any panic or a quiet heartbeat so the supervisor restarts them; keep every blocking call bounded below the heartbeat limit.

## Validation

- New worktree: `tests/worktree NAME` (warm target).
- Run every build and test through `tests/slot`. While working, test only what you touch: `cargo check -p CRATE`, `cargo nextest run -p CRATE NAME`, `tests/slot --integration python3 tests/X.py`.
- Before merging: only the pull request's `gate`, green on GitHub (`docs/dev/gate.md`). It replaces `tests/run.py --changed main --run` here, which is for a change with no pull request. A failure that passes on its one rerun is a flake to report.
- After merges GitHub runs their Mac and nightly checks (`docs/dev/nightly.md`). Red: fix or revert; deploy only a commit whose `after-merge` run is green. No automated test needs a login.
- A new test gets a `map.toml` entry with a `tier` (`nightly` if it builds `itest` or starts a worker, browser, container or VM), `exclusive` if it holds the desktop, a fixed port, the container runtime or timing, `dirs = "real"` for rootless Podman. Wait on events and `VENDETTA_TEST_<NAME>_MS` timers, never fixed sleeps.
- Live tests use their own sessions and clients, leave user sessions alone, and detach their client before removing their session. Assert rendered state, not raw terminal output. Never repurpose `HOME` or `CODEX_HOME`; keep transcripts and credentials out of the repo.

## Changes

Keep changes focused. When public behavior or defaults change, update `docs/`, the README and the example
config; update `integrations/skills/` when what agents send the owner changes. No compatibility shims or
migrations unless asked. Remove a merged branch's worktree. New rules go in the area's file, and only
rules the code and tests can't enforce: prefer a test over a sentence.

File every GitHub issue triaged: one type (`bug`, `enhancement`, `test`, `docs`, `debt`), one or two
`area:*` labels (a harness's issue names it: `area:harness-claude`, `area:harness-agy`, …) and a priority
(`P1` breaks daily use or loses data, `P2` has a workaround, `P3` nice to have). `issue-triage.yml` marks one
missing any of them `needs-triage`.
