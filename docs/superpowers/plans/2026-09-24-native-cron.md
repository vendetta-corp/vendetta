# Native Cron Scheduling Implementation Plan

> **For agentic workers:** Execute the assigned disjoint slices, then the integration owner runs all verification and commits the feature.

**Goal:** Schedule literal prompts against exact existing agent conversations or explicitly fresh agents using a Vendetta-owned worker.

**Architecture:** A private durable per-socket schedule store claims occurrences before dispatch. Dispatch discovers exact live conversations or launches a provider-supported resume/new process in the selected tmux session, then uses existing guarded prompt submission. CLI management and foreground/detached worker commands require neither systemd nor external scheduling.

**Tech Stack:** Rust, clap, serde JSON, chrono, Linux file locks, tmux argument-vector commands, existing Control APIs.

## Global Constraints

- Existing targets are provider plus durable conversation ID, never transient handles.
- Already-live agents retain placement and supported running-agent submission behavior.
- Resume failure aborts; fresh creation requires explicit new mode.
- Reuse named tmux sessions and recreate missing ones without replacing unrelated panes.
- UTC numeric five-field cron; skip downtime backlog; persist claims before mutations and never replay uncertain submissions.
- Approval, trust, structured question, exact process, and ambiguous pane guards remain authoritative.
- Only owned isolated test agents and synthetic loopback model traffic.

## Task 1: Durable scheduling and CLI

Files: new `crates/projects/src/scheduling.rs`; integration in `src/main.rs`.

- [x] Implement private per-socket atomic schedule state, serialized management and occurrence claims, singleton worker lifecycle.
- [x] Implement explicit existing/new add modes; list, remove, enable, disable, run, start, stop, status, tick, run-now commands.
- [x] Implement UTC cron ranges, lists, steps, Sunday aliases, and DOM/DOW semantics; no catchup.
- [x] Cover parser boundaries, claims, restarts, and failures in regression tests.
- [x] Persist bounded occurrence history and expose `schedule history [--id NAME]`, including successful, failed, and uncertain runs with timing and exact conversation receipts.

## Task 2: Exact conversation dispatch

Files: new `crates/projects/src/scheduling/dispatch.rs`; minimal helpers in `crates/tmux/src/lib.rs` and `crates/agents/src/agents/agent_cli.rs` as necessary.

Interface: `dispatch(&Tmux, &scheduling::Schedule) -> anyhow::Result<serde_json::Value>`.
Schedule fields: id, cron, enabled, provider, optional session_id/session_file, cwd, tmux_session, prompt.

- [x] Discover and deduplicate exact live provider/session identity; preserve placement.
- [x] Validate exact persisted resume metadata before launching; fail unavailable resumption.
- [x] Launch direct argv into a fresh window of the chosen tmux session or recreate that session.
- [x] Wait boundedly for exact identity and readiness, then call guarded `send_message` with running support.

## Task 3: Integration and evidence

Files: new `tests/tmux_schedule.py`; `README.md` usage.

- [x] Exercise real OMP using an isolated model configuration and loopback model traffic.
- [x] Verify live and busy submission, exact stopped resume, unavailable resume failure without replacement, fresh identities, tmux reuse/recreation, and an actual cron occurrence.
- [x] Run `cargo fmt --check`, `cargo test --locked`, `cargo clippy --all-targets --locked -- -D warnings`, and `cargo build --release --locked` after integration.
- [x] Run `python3 tests/tmux_schedule.py`, `python3 tests/tmux_omp_submit.py`, `python3 tests/tmux_smoke.py`, and `python3 tests/tmux_history.py`.
- [x] Document commands, timezone, missed triggers, failure/uncertainty behavior, support, and worker lifetime; commit focused feature.

## Verification

- Coordinated Rust gates: formatting and Clippy passed; 481 tests passed, 2 ignored; release build passed.
- Native cron smoke passed with real OMP and synthetic loopback model traffic, including full server restart with a stale socket, actual UTC minute dispatch, duplicate suppression, and durable history.
- Real OMP submission, chooser/navigation, and historical restore smokes passed.
- Shared MCP/exact-launch prerequisite and documentation committed separately as `155ac64`; MCP smoke passed.
- Native trust/question dialogs were not triggered by the cron fixture. Existing MCP regression scenarios cover rejection by the shared approval/question guards.
- Initial cron smoke fixture failures were corrected: OMP's optional title header and automatic tmux exit after closing all direct-exec agents. No production changes were required after the consolidated release build.
