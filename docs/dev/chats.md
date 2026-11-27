# Chats

Rules for Chats, the project Vendetta makes and keeps itself, and for how every surface
finds the Master. Read with the area file of what you touch.

## Files

- `crates/protocol/src/chats.rs`: the name (`CHATS`, from `vendetta-app-wire`, also in the
  kit's constants), the data directory, the Master's folder, and chats' folders.
- `src/agents/chats.rs`: where an agent started without a project goes, and the folder
  made for each chat.
- `src/agents/master_start.rs` `is_master`: the Master's identity.
- `src/migrate_chats/`: the one-shot `vendetta migrate-chats`, deleted once it has run.

## Behavior to preserve

These rules are the owner's (2026-11-25): change them only when asked.

- One built-in project, `Chats`, made and kept by Vendetta, no config. The Master is the
  agent in Chats in the Master's folder (`$XDG_DATA_HOME/vendetta/master`); every other
  agent there is a chat. Listings mark it `master: true`; every client, plugin, and test
  finds the Master by that flag, never by project alone. There is a Master while
  `[master.start]` is set.
- `create_agent` with neither project nor cwd starts a chat, in a folder the worker makes
  (`chats/YYYY-MM-DD-SLUG`, the slug from its name, else a short id).
- Every surface lists the Master first and Chats right below it, above pinned projects.
  The Master is its own row, never one of Chats' rows.
- The chooser: the Master has its own header (key `master`). Its Enter, rename, and delete
  act on the Master's panes, never the Chats session, and deleting Chats spares the
  Master. The new-agent dialog started from Chats, or with nothing selected, sends neither
  project nor folder.
- A person's Chats is their `chats` container project, listed as `Chats`, with their
  Master in its folder there (`docs/dev/people.md`).

## Tests

A test that creates a chat or starts the Master sets `XDG_DATA_HOME` to its own directory
(`tests/owned_worker.py` does for owned workers), so no folder lands in the owner's data.
`python3 tests/chats.py` checks a chat from `agent create` and the Master on an owned worker.
