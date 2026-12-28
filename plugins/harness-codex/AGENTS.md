# Codex harness

Hooks: `$CODEX_HOME/hooks.json`; titles: `session_index.jsonl` beside `sessions/`.

## Behavior to preserve

The owner's rules: change only when asked; add new ones here.

- A hook records no prompt, answer, tool name, or tool argument, and never reports another
  thread's event. Sub-agents are read from their rollouts, never written.
- A terminal of the shared `codex app-server` shows the conversation its title names among
  those the server lists; its port tells a nameless one, its footer another's.
  Unsure is none. Never start, stop or configure the server.
- Installing keeps every hook it did not write and replaces Vendetta's.
- install.sh points the hooks at this binary before it replaces `vendetta`: a hook must never
  fail, since a PreToolUse hook that exits 2 blocks the call.
- Only an empty composer with the keys is typed into, by its cells and cursor
  (`composer.rs`); all else is refused, and a card (`view.rs`).
  Enter picks only the option its cursor is seen on, and submits only their words.
- The message log ties a sent message to its record by `client_id` alone, never by its words: one
  typed in a terminal has none, or the terminal's own. A picture is taken from the record before its prompt, never
  from the path its event names: the rollout may be a sandbox's.
- A compressed rollout (`.jsonl.zst`, off by default in Codex) is no transcript here: its chat keeps
  the rows it has and gets no new ones.
- A question that does not wait (`questions.rs`) is the agent's message.

## Validation

Nightly: `tests/codex_unblock.py`, `tests/codex_server.py`.
