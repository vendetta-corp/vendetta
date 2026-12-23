# Coordinator: releases, updates, and rollouts

Read `coordinator.md` first. Contract: docs/protocol.md, "Rollouts"; the owner's side:
docs/install.md, "Releases", and docs/coordinator.md, "Update every host". Code: `update/` and
`coordinator::rollout`.

## Behavior to preserve

These rules are the owner's: change them only when asked.

- A worker installs only a release signed by a key the owner approved, with every digest
  matching, and runs none of its code before those checks.
- A rollout updates the coordinator, then every enrolled worker together, and rolls every one
  back (the coordinator first) if any fails its health check: one link protocol, never version skew.
- A host a worker made publishes no release: its upload is refused, and its key is not among
  those the coordinator installs from (`Registry::release_keys`).
- Updates default to `notify`.
- `integrations/binaries.txt` is the one list of what an install holds: install.sh installs from
  it and a release packs it. A binary taken off it gets a `gone NAME` line, so an install removes it.
- An update places each unit by temp and rename and restarts only what ran before.
- Sandboxes follow a healthy update through `vendetta sandbox update-all` alone, never code of
  the update's. A sandbox failure never rolls the update back; a sandbox on the old image reads `outdated`.
- The worker runs the coordinator's `update` and `rollback` apart from itself
  (`coordinator/update.log`), in a transient unit when a user service manager runs.
- install.sh places services but never enables or starts them, and never writes over an existing
  one (it keeps its PATH). A release carries none; `coordinator setup` places the coordinator's when missing.

## Validation

Integration tests here run at Deploy, not in the gate; run one by hand when you change it
(`tests/map.toml`). Owned installs use `VENDETTA_INSTALL_PREFIX`. `install.sh` or `binaries.txt`
changes also run `python3 tests/install_binary.py`.
