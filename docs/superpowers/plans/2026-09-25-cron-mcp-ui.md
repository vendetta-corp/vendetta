# Cron MCP and TUI Implementation Plan

**Goal:** Expose native scheduling through MCP and the project-oriented chooser, with complete keyboard management and run history.

**Architecture:** Refactor the existing scheduler to a shared non-printing request API and lock-free atomic snapshot reads. MCP tools and asynchronous TUI actions consume this same API. Cron rows are separate from agent rows and cannot become pane navigation/input/termination targets.

**Tech Stack:** Rust, clap, serde JSON, existing MCP stdio protocol, ratatui/crossterm, isolated tmux/Python smoke fixtures.

## Constraints

- Preserve exact durable conversation identity, explicit fresh-agent mode, separate named tmux placement, UTC and no-catchup semantics.
- Preserve claims, run history and recovery blocks across edits; no implicit retry or acknowledgement.
- UI commands use configurable keys, preserve jump hints/project navigation, and remain usable in compact terminals.
- No provider approvals, prompts to user agents, or permanent smoke schedules.
- All scheduling actions use one backend. Blocking worker management and dispatch run off the TUI thread.

## Shared interface

`request(socket: &Path, command: scheduling::Command) -> Result<serde_json::Value>` returns data without printing. CLI remains a wrapper. `snapshot(socket: &Path) -> Result<Snapshot>` reads atomic state without waiting behind dispatch, returning public typed records and worker-running status. `Command::Update` replaces explicit editable fields while retaining existing claims/history/recovery requirements.

## MCP slice

Files: `crates/projects/src/scheduling.rs`, `crates/agents/src/agents/agent_cli.rs`, `crates/agents/src/agents/agent_cli.rs`, new `tests/tmux_schedule_mcp.py`.

- [x] Refactor shared scheduler API and add safe update semantics.
- [x] Add strict tools and allowlist entries for list/create/update/delete/enable/disable/run/history plus worker status/start/stop.
- [x] Explain durable identity, literal prompts, recovery acknowledgement, uncertain effects and worker lifetime in the MCP contract.
- [x] Cover isolated MCP CRUD, recovery, history, and worker lifecycle.

## TUI slice

Files: `apps/tui/src/ui.rs`, `apps/tui/src/keys.rs`, optional `apps/tui/src/scheduling_ui.rs`, module wiring in `src/main.rs`, new `tests/tmux_schedule_ui.py`.

- [x] Show independent cron rows beneath their configured projects, including cron-only projects.
- [x] Preserve filtering, stable selection, relative hints and next-project navigation; never use cron rows as live pane targets.
- [x] Add keyboard create/edit form, existing/new target choice, retained validation errors and cancellation.
- [x] Add details/history, pause/enable/recovery acknowledgement, confirmed run/delete, and worker controls.
- [x] Keep mutations asynchronous and compact form focus visible.
- [x] Exercise real rendered screens on isolated tmux servers.

## Integration and delivery

- [x] Update README and example shortcut configuration.
- [x] Run formatting, locked Rust tests, Clippy with warnings denied, and release build after all edits settle.
- [x] Run MCP scheduling, rendered scheduling UI, real-OMP cron/submission, chooser navigation and history smokes.
- [x] Commit coherent implementation and install tested binary; verify installed MCP contract and command surface without changing user schedules or agent processes.
