---
title: Contribute
description: How to build Vendetta, find the checks a change needs, read the rules for the area you touch, and commit.
---

How to change Vendetta's own code: the build, the checks, where each area's rules live, and how changes are committed.

## Build

You need Linux or macOS and a stable Rust toolchain. The rest depends on what you build:

| For | You need |
| --- | --- |
| Building on Linux | A C toolchain, pkg-config, clang, and the ALSA and PipeWire development files |
| The web client | Bun, Rust's `wasm32-unknown-unknown` target, and `wasm-bindgen-cli` at the version `crates/kit/Cargo.toml` pins |
| The HUD and the Hyprland dictation frontend | GTK 4.20+ and gtk4-layer-shell 1.3+ |
| The terminal tests | tmux 3.3+ |

Run every build and test through `tests/slot`, which every checkout on the host shares:

```sh
tests/slot cargo check -p vendetta
tests/slot cargo build --profile itest --locked   # what the integration tests run
```

`tests/slot` waits for a free build slot (`VENDETTA_SLOTS`, 2) and runs the command in `vendetta_tests.slice`: at idle CPU priority, the lowest IO weight and at most a quarter of the cores, so a host full of tests stays usable. On macOS builds run at nice 10 and share three quarters of the cores, fewer with little memory. A free slot goes to whoever has waited longest. The repository's hooks refuse a bare `cargo build`, `test`, or `clippy` in an agent's session.

`bash install.sh` builds and installs everything into `~/.local/bin`, which replaces the Vendetta you are running. While you work on a change, run the tests instead: they start their own workers on their own state.

## The map

`AGENTS.md` at the repository's root is the map. It says what each top-level folder holds:

| Path | Holds |
| --- | --- |
| `src/` | The `vendetta` binary: worker, scheduler, and CLI, a module per area |
| `apps/tui` | The chooser, `vendetta tui` |
| `crates/` | Shared libraries: `protocol`, `harness`, `plugins`, `terminal`, `tmux`, `scheduler`, `secrets`, `chat-router`, `link`, `forge`, `http`, and others |
| `plugins/` | One binary per plugin |
| `integrations/` | The agent skills, the Master's launchers and prompts, and service units. What runs inside a provider is in its harness plugin's `integrations/`. |
| `web/`, `ios/` | The apps |
| `docs/` | User docs; `docs/dev/` holds the rules for areas of `src/` |
| `website/` | vendetta.sh and these docs |
| `tests/` | Integration tests, and `map.toml` |

Each file in `src/` starts with a `//!` line that says what it holds.

## Read before you change an area

Every area has a file with its rules, notes on its files, and its tests. A folder's `AGENTS.md`, or the `docs/dev/` file the root `AGENTS.md` names, holds them; these are the ones most changes meet:

| Touching | Read first |
| --- | --- |
| The worker, the control socket, plugin supervision, `crates/protocol` | `docs/dev/worker.md` |
| Agents, control methods, projects, schedules, webhooks | `docs/dev/agents.md` |
| The chooser | `docs/dev/chooser.md` |
| The app transport, `web/`, `ios/` | `docs/dev/apps.md` and `crates/chat-router/AGENTS.md` |
| Telegram, Discord | `crates/chat-router/AGENTS.md`, then `plugins/telegram/AGENTS.md` or `plugins/discord/AGENTS.md` |
| Terminals and keys | `crates/terminal/AGENTS.md` |
| Plugin UI | `docs/dev/plugin-ui.md` |
| Claude as a harness, and its Mod | `plugins/harness-claude/AGENTS.md` |
| Another harness plugin | That plugin's `AGENTS.md` |
| Teams and the manager relay | `docs/dev/teams.md` |
| The coordinator, hosts | `docs/dev/coordinator.md`, `docs/dev/hosts.md` |
| These sites | `website/AGENTS.md` |
| People, sharing, sandboxes, providers | `docs/dev/people.md` |

A new rule goes in its area's file, never in the root `AGENTS.md`. `tests/agents_docs.py` caps the root `AGENTS.md` below 6 KiB, each area file below 12 KiB, and all area files together; splitting a file never makes room.

## What every change keeps

The root `AGENTS.md` lists behaviour no change may break. In short:

- tmux is optional. Agents are found in the process list and identified by boot, PID, and process start time. A pane is only where an agent shows.
- A status record matches both PID and start time. Quiet output alone never makes a running agent idle.
- Status hooks only observe. Only the owner makes approval decisions.
- Vendetta's state never holds prompts, answers, messages, or tool arguments, but for the message log.
- Installing an integration preserves the provider's other hooks, extensions, and config.
- The worker, the scheduler, and every plugin exit on any panic and when a main loop stops beating, so a supervisor restarts them. Every blocking call in a watched loop has a bound below that limit.

## Find the checks a change needs

`tests/map.toml` maps files to the checks their change needs. Ask it:

```sh
python3 tests/run.py --changed main          # what the diff from main needs
python3 tests/run.py PATH...                 # what changing these files needs
python3 tests/run.py --changed main --run    # run them; a pull request runs them on GitHub
python3 tests/run.py --tier deploy --run     # integration tests, web e2e, containers, VMs: once a deploy round
python3 tests/run.py --tier nightly --run    # everything, nightly
python3 tests/run.py --check                 # the map covers every test, and its globs match files
```

`--changed` counts committed, staged, unstaged, and untracked changes. The output names what to build first, then each check and the files that call for it:

```text
Checks:
  rustfmt --check --edition 2024 plugins/dashboard/src/page.rs
      runs: 1 changed files
      for: plugins/dashboard/src/page.rs
  tests/rust-tests -p vendetta-dashboard
      runs: 1 packages: 1 changed and their direct dependents
      for: plugins/dashboard/src/page.rs
```

Each check has a tier. A change runs the gate, about a minute: rustfmt on the changed files, clippy and unit tests of the changed crates and those depending on them directly, the web app's type check and related unit tests, and the docs' size caps. Deploy runs the rest once a round: integration tests with real workers, the web end-to-end tests, containers, VMs, and the desktop. Nightly runs everything.

`--run` runs the `before` commands, then each check through `tests/slot`, and goes on past failures. It reruns each failure once, alone, and exits nonzero if one fails again; one that passes is reported as a flake.

- **While you work**, test only what you touch: `tests/slot cargo check -p CRATE`, `tests/slot cargo nextest run -p CRATE NAME`, and the integration test you change, `tests/slot --integration python3 tests/X.py`.
- **Before you merge**, the pull request's `gate` is green. The Mac jobs and the change's nightly checks run after the merge. A flake it reports is to report, no reason to rerun everything.
- **Never** run `--tier deploy`, `--tier nightly`, or the whole suite for one change.

Some checks name what the host must have, such as a provider's CLI, Chrome, or Podman. A check with no paths in the map is run by hand.

## The core checks

Rust changes run:

```sh
tests/slot cargo fmt --all --check
tests/slot tests/rust-tests       # nextest when installed; doc tests run nightly
tests/slot cargo clippy --workspace --all-targets --locked -- -D warnings
```

Changes to the omp and OpenCode extensions run:

```sh
bun install --frozen-lockfile --ignore-scripts
tests/slot bun test tests/omp.test.ts tests/opencode.test.ts
```

Web client changes run, in `web/`, `bun run check`, then `bun run test` and `bun run e2e` through `tests/slot`. iOS changes run `ios/scripts/kit-test.sh`, which tests VendettaKit on Linux.

When a wire type changes, regenerate the clients' types, fixtures, and schemas:

```sh
UPDATE_WIRE=1 tests/slot cargo test -p vendetta-app-wire wire_types
UPDATE_WIRE=1 tests/slot cargo test -p vendetta-app fixtures
UPDATE_SCHEMA=1 tests/slot cargo test -p vendetta-protocol schema
UPDATE_SCHEMA=1 tests/slot cargo test -p vendetta-app-wire schema
```

## Writing a test

- A new test gets an entry in `tests/map.toml`: `exclusive` if it holds the desktop, a fixed port, the container runtime, or timing; `dirs = "real"` if it runs rootless Podman.
- An integration test runs through `tests/slot --integration`, which gives it XDG folders of its own and fails it if it leaves files in the real runtime folder.
- A live test uses its own tmux server, state directory, sessions, and clients. `tests/owned_worker.py` starts a worker on isolated state and gives a client of its control socket.
- Never repurpose `HOME` or `CODEX_HOME` in a test.
- Wait on events and `VENDETTA_TEST_<NAME>_MS` timers, never a fixed sleep. Raw terminal output can hold partial redraws, so assert a navigation result or the rendered screen.
- Detach a test's client before removing its session.
- Keep captured transcripts and credentials out of the repository.

The terminal tests use synthetic model and Bot API endpoints on loopback, so they never touch your sessions or agents.

## Change the docs with the code

- A method or event change updates `docs/protocol.md` in the same commit. A frame change updates `docs/app-protocol.md`.
- A change to public behaviour or a default updates `docs/`, the `website/` pages, the README where it says the same thing, and `config.example.toml`.
- The docs site copies many `docs/*.md` pages. After changing one, run `bun run sync` in `website/docs` and commit what it writes; `bun run check:sync` fails until you do.
- A change to what an agent can send the owner, or how, updates the `vendetta`, `vendetta-teams`, `vendetta-pages`, and `vendetta-alerts` skills.

Docs are terse and written for the person using the thing. They carry no history of what a feature replaced.

## Commits

- Commit after every meaningful change, before starting the next independent one.
- Keep a change focused. Leave edits you didn't make alone, even when they look wrong.
- Add no compatibility shims, migrations, or dual paths for a superseded format unless asked. Vendetta makes no backward compatibility guarantee between versions.

Subjects name the area, then say what is now true:

```text
worker: a turn that ends across a restart or an unknown spell is told
tests: claude_deploy checks a deploy never unlinks a running Claude session
```

## Adding a plugin to Vendetta

[Adding one to Vendetta](/building/plugin-reference/#adding-one-to-vendetta) lists what a shipped plugin needs. [Write a plugin](/building/write-a-plugin/) covers the plugin itself, and [Design rules](/building/design-rules/) the look a change to the apps keeps.
