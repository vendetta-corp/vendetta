# Deleting conversations

Rules for `delete_agent` and the deletion path (`agents::deletion`, `agents::lifecycle`) beyond `agents.md` and `crates/chat-router/AGENTS.md`.

## Behavior to preserve

- `delete_agent` of a conversation no listing or history entry knows (the history drops one
  seven days after its last record, even while its agent runs) still deletes its chats: each
  by the process it is bound to (`bound_topics` without a `process_key`), once that process is
  gone, as an exited conversation's. A Delete never reports success while its chats stay.
- `delete_agent` of another worker's agent (a `worker:` key) goes to that worker
  (`fleet::agent_call`), which deletes it as its own; the caller's worker checks a manager's
  rights first and then deletes its own plugins' chats bound to the wrapped key
  (`lifecycle::orphaned`, entries with `history::WORKER_SERVER`). Never
  only forgotten here: the coordinator refuses this worker dropping another's team.

## Validation

Auto-delete, keeping, and ephemeral conversations are checked in process by `world::auto_delete` and
`world::ephemeral` (`cargo nextest run -p vendetta world::`); `python3 tests/auto_delete.py` (nightly)
adds the chooser's keep key.
Another worker's agent deleted from A: `fleet_tests::coordinator` (exited and managing an empty team, and live).
`delete_agent` or `bound_topics` changes also run `python3 tests/orphan_chat_delete.py`: an
owned worker and the real app plugin delete chats whose history entries aged out, live and exited.
