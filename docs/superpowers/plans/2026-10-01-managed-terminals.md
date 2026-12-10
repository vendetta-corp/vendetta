# Managed Terminals Implementation Plan

> **For agentic workers:** Execute the owned slices below; the integration owner verifies and commits the complete feature.

**Goal:** Launch Vendetta agents without adding windows to users' project sessions, while retaining project grouping, native terminal interaction, and durable conversation identity.

**Architecture:** Use one explicitly owned detached storage session on each existing tmux socket. Keep physical tmux IDs separate from an explicitly recorded managed project; never infer ownership from a name, cwd, or title. All launches and restores share the existing guarded tmux launch path.

**Tech Stack:** Rust, tmux 3.7c, Ratatui/Crossterm, MCP stdio, isolated Python/tmux smoke fixtures.

## Global Constraints

- Do not move, kill, or reconfigure existing user agents or project sessions.
- Keep configured argv/env literal, immutable session profiles, exact conversation resumes, master startup fences, own-ancestor guards, and human-only approvals.
- Preserve concurrent personal-hub changes; coordinate shared contracts with that agent.
- Managed storage remains visible to native tmux session discovery. It is not a hidden/security boundary.
- No new service or tmux socket. No dispatch of real schedules during verification.

## Evidence and design

An isolated tmux probe confirmed `new-window -d` remains in `list-windows -t project`. A separate detached session leaves that list unchanged and remains discoverable through `list-panes -a`. Unlinked windows cannot provide durable independent storage; hiding status bars would hide user windows too. Separate sockets would complicate the existing exact socket routing. Use a detached owned session.

## Task 1: Shared placement and provenance

**Files:** `crates/tmux/src/lib.rs`, optional focused managed-storage module.

**Interfaces:** `Pane.session` and `Pane.session_name` remain physical; add `managed_project: Option<String>` and `Pane::project(&self) -> &str`. Existing launch destination selection resolves/validates a logical project; shared launch allocates storage instead of a project tab. `Tmux::restore` preserves saved provider/profile/session arguments but uses shared hidden placement.

- [x] Serialize owned-session creation and reject unowned collisions.
- [x] Record explicit provenance tied to the launched pane process; stale/manual replacements must not inherit ownership.
- [x] Route provider, profile, master, schedule, and history restoration through the same placement implementation.
- [x] Preserve server identity, launch uncertainty, and exact master process fences.

## Task 2: Logical project consumers and MCP contract

**Files:** `crates/agents/src/agents/history.rs`, `crates/agents/src/agents/agent_cli.rs`, `crates/agents/src/agents/agent_cli.rs`, `plugins/hud/src/`, applicable notification/ranking consumers.

- [x] Use `pane.project()` for logical labels/filtering, never for physical target construction.
- [x] Persist logical project in history, retain physical IDs for live identity, and restore saved conversations into storage.
- [x] Remove obsolete `create_agent.tmux_session` and `new_session_name` placement fields; project is now the logical association and receipt placement is managed.
- [x] Audit schedule and Telegram/master paths for project attribution and hidden placement; preserve unrelated scheduler behavior.

## Task 3: Complete TUI creation and inspection

**Files:** `apps/tui/src/ui.rs`, `apps/tui/src/keys.rs`, optional `apps/tui/src/launch_ui.rs`, module declaration and example config.

- [x] Group manual and managed agents by logical project while preserving exact target IDs.
- [x] Open project headers in an ordinary project session, not arbitrary storage.
- [x] Scope close/rename/tag actions to exact members; never broadly target shared storage.
- [x] Add configurable `new_agent` action (`n`), editable project/cwd, supported provider selection (Codex, OMP, Claude Code, OpenCode) and optional configured OMP profile. Submit through `Control::call("create_agent", ...)`.
- [x] Preserve pinned preview interaction for local inspection; exact terminal opening never links a window into a project.

## Task 4: Verification and user documentation

**Files:** existing relevant tmux smoke tests, focused managed-placement smoke test, `README.md`, `config.example.toml`.

- [x] Prove project windows unchanged through representative MCP, TUI, scheduler creation/resume.
- [x] Prove manual discovery unchanged, managed projects distinct, restart discovery/history coherent, exact terminal reads/input/focus functional, and approval rejection intact.
- [x] Run `cargo fmt --check`, `cargo test --locked`, `cargo clippy --all-targets --locked -- -D warnings`, `cargo build --release --locked`, relevant isolated tmux smoke suites and actual TUI interaction.
- [x] Document storage visibility limits, project-only launch contract, new-agent keys, inspection/return, and unchanged existing agents.
- [x] Commit the feature and perform owner-authorized installation and resident-worker restarts, preserving existing agent processes, Master prompt and unrelated configuration.
