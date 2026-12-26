# Chats

Rules for Chats, the project Vendetta makes and keeps itself, and how every surface finds the Master. Names: `vendetta_protocol::CHATS`; folders: `crates/protocol-rt/src/chats.rs`; identity: `agents::master_start` `is_master`.

## Behavior to preserve

These rules are the owner's: change them only when asked.

- One built-in project, `Chats`, no config. The Master is the agent in Chats in the Master's folder; every other agent there is a chat. There is a Master while `[master.start]` is set.
- Every client, plugin, and test finds the Master by `master: true`, never by project alone.
- `create_agent` with neither project nor cwd starts a chat in a folder the worker makes.
- Every surface lists the Master first, Chats right below, above pinned projects and the configured order. The Master is its own row, never one of Chats'.
- Chooser: the Master has its own header (key `master`); its Enter, rename, and delete act on the Master's panes, never the Chats session, and deleting Chats spares the Master. A new agent from Chats, or with nothing selected, sends neither project nor folder.
- A person's Chats: `people.md`.

## Tests

A test that creates a chat or starts the Master sets `XDG_DATA_HOME` to its own directory (`tests/owned_worker.py` does), so nothing lands in the owner's data.
