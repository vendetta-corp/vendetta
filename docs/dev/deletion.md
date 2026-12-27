# Deleting conversations

Rules for `delete_agent` and the deletion path (`agents::deletion`, `agents::lifecycle`) beyond `agents.md` and `crates/chat-router/AGENTS.md`.

## Behavior to preserve

- `delete_agent` of a conversation no listing or history entry knows (history drops one seven days after its last record, even while it runs) still deletes its chats: each by its bound process (`bound_topics` without a `process_key`), once that process is gone. A Delete never reports success while its chats stay; those in the coordinator's app follow (`coordinator-apps.md`, "Deletes"), also of one that left no entry (`deletion::forgotten`).
- `delete_agent` of another worker's agent (`worker:` key) goes to that worker (`fleet::agent_call`), which deletes it as its own; the caller's worker checks a manager's rights first, then deletes its own plugins' chats bound to the wrapped key (`lifecycle::orphaned`). Never only forgotten here: the coordinator refuses this worker dropping another's team.
- A process is a conversation of its own key only while it names none (`history::is_recorded`): once it named one, that key names nothing (`unknown_agent`), and no Delete by it is said to have deleted anything.
- A conversation that runs again after its deletion is a living one, while it runs and once it ended: the first record of a process that starts it, or goes back to it, voids its receipts (`notifications/lifecycle`) for good, before the record is written. A deletion is proved by a receipt of exactly that conversation, not void, and no record later than the receipt (`history::deleted_for_good`), never by its process, which ran others too, nor by a missing record. An older record proves no later run: a process that left the conversation by `/clear` before its deletion can still run. Only the computer that has the conversation can say it. One that ran before there was a mark gets it at the worker's start. No voided request is carried out or listed (`deletions_list`).
