# Deleting conversations

Rules for `delete_agent` and the deletion path (`agents::deletion`, `agents::lifecycle`) beyond `agents.md` and `crates/chat-router/AGENTS.md`.

## Behavior to preserve

- `delete_agent` of a conversation no listing or history entry knows (history drops one seven days after its last record, even while it runs) still deletes its chats: each by its bound process (`bound_topics` without a `process_key`), once that process is gone. A Delete never reports success while its chats stay; those in the coordinator's app follow (`coordinator-apps.md`, "Deletes"), also of one that left no entry (`deletion::forgotten`).
- `delete_agent` of another worker's agent (`worker:` key) goes to that worker (`fleet::agent_call`), which deletes it as its own; the caller's worker checks a manager's rights first, then deletes its own plugins' chats bound to the wrapped key (`lifecycle::orphaned`). Never only forgotten here: the coordinator refuses this worker dropping another's team. Its answer names a conversation of that worker or is refused: this worker deletes the chats of the one named.
- `delete_agent {exited: true}` is the owner's `delete_history` by key, for a conversation another worker may have: the same one goes, kept or leading a team. The other worker hears the owner ask, so a plugin that does not relay the owner is refused a kept one here, before it is asked.
