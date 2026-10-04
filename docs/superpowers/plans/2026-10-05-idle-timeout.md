# Managed Agent Inactivity Implementation Plan

**Goal:** Reclaim safely idle managed agent processes after six hours and resume the same conversation on the next Telegram prompt.

**Architecture:** The existing serialized Telegram router owns observation, timeout intent, and notification receipts. Internal control operations independently validate managed provenance, restorable identity, real activity, safe state, and process lifetime before sending SIGTERM through a pidfd. Existing topic restoration and prompt submission remain the only resume path.

**Tech Stack:** Rust, existing private JSON checkpoints, tmux, isolated OMP/Telegram loopback fixtures.

## Constraints

- Enabled by default; `messaging.idle_timeout.timeout_secs = 21600` and `enabled = false` disables reclamation.
- Scope: Telegram-bound managed conversations with verifiable resume metadata. Manual, unsupported, unbound, Master, controller/ancestor, running, unknown, question and approval targets are excluded with reasons.
- First observation starts a full grace period. No process-age or heartbeat-based expiration. No live worker restart or installation during development.
- Confirm actual exit before notification. Never delete transcripts/topics, kill process groups, or replay uncertain operations.
- Preserve exact conversation, project, launch profile, topic and ordered prompt delivery. Provider approvals stay local.

## Implementation

1. Control: add internal `idle_agent_status {id}` returning eligibility/reason/activity key, and `close_idle_agent {id,activity_key}` using repeated preflight and pidfd exit confirmation. Validate saved restoration metadata before signaling. Inspect concurrent restore claims across router/scheduler/TUI.
2. Router: add validated defaults and durable timeout provenance, observe real activity, expire after incoming updates, checkpoint before signaling, and reuse notification uncertainty handling and exact `prompt_target` restore. Add behavior/race regression coverage.
3. Runtime: use owned OMP with synthetic model traffic and Telegram Bot API to demonstrate actual exit, timeout notice, same-conversation restore and original prompt once. Exercise restart, disabled/reset/protected states and unchanged project tabs.
4. Verify existing rendered `n` form and preview/return with `tests/tmux_managed_ui.py`; extend inspection proof for exact terminal opening if needed.
5. Run Rust formatting, locked tests, strict clippy, release build, and relevant isolated lifecycle/navigation smokes. Update README/example configuration with observed scope, exclusions, activation and uncertainty behavior. Commit the coherent change; do not deploy or restart workers.
