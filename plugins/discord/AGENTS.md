# Discord

Router rules for every platform: `crates/chat-router/AGENTS.md`. Status cards and dashboard: `src/presentation.rs`.

## Behavior to preserve

- A team member none of whose managers' topics share its project is marked "Managed by" its oldest manager in another project, linked to that channel, on its card and dashboard rows (`StatusEntry::managed_by`). Its channel stays in its own project's category; nothing else marks it.
