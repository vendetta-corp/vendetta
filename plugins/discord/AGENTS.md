# Discord

Rules for `plugins/discord`. The router and the rules every platform keeps are in `crates/chat-router/AGENTS.md`.

## Files

- `plugins/discord`: the `vendetta-discord` plugin: the Discord adapter (`src/discord.rs` and `src/discord/`, the gateway, rendering, and components), its status cards and control dashboard (`src/presentation.rs`, the router's `StatusDrawing` for Discord), its `[plugins.discord]` table and `start` (`src/lib.rs`), and the offline `recovery` command for its checkpoints. `src/router_tests/` tests the router's status cards and the adapter with the crate's harness.

## Behavior to preserve

- A team member none of whose managers' topics share its project is marked "Managed by" its
  oldest manager in another project, linked to that manager's channel, on its status card and
  dashboard rows (`StatusEntry::managed_by`, set by the router). Its channel stays in its own
  project's category; Discord nests no team listings, so nothing else marks it.
