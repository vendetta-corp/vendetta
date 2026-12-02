# Deleting conversations

Rules for `delete_agent` and the deletion path (`src/agents/deletion.rs`, `src/agents/lifecycle.rs`) beyond `agents.md` and `crates/chat-router/AGENTS.md`.

## Behavior to preserve

- `delete_agent` of a conversation no listing or history entry knows (the history drops one
  seven days after its last record, even while its agent runs) still deletes its chats: each
  by the process it is bound to (`bound_topics` without a `process_key`), once that process is
  gone, as an exited conversation's. A Delete never reports success while its chats stay.

## Validation

Auto-delete or keep changes also run `python3 tests/auto_delete.py`; ephemeral changes
`python3 tests/ephemeral.py` (owned workers and fixture conversations).
`delete_agent` or `bound_topics` changes also run `python3 tests/orphan_chat_delete.py`: an
owned worker and the real app plugin delete chats whose history entries aged out, live and exited.
