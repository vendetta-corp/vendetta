# Coordinator: releases, updates, and rollouts

A release of an install, applying one on a worker with its restarts and rollback, and
the coordinator's rollout of one to every worker. The coordinator itself and its link:
`coordinator.md`, read first. The contract is docs/protocol.md, "Rollouts"; the owner's
side is docs/install.md, "Releases", and docs/coordinator.md, "Update every host".

## Behavior to preserve

These rules are the owner's (2026-11-28): change them only when asked.

- Updates: a worker installs only a release signed by a key the owner approved, with
  every digest matching. A rollout updates the coordinator, then every enrolled worker
  together, and rolls every one back if any fails its health check: there is one link
  protocol, never a release of skew. Updates default to `notify`. Sandboxes are the
  worker's `update-all` job's: an update starts it once healthy and records what it did
  apart from the update, which a sandbox's failure never rolls back; meanwhile a sandbox
  on the old image reads `outdated`.
- `integrations/binaries.txt` is the one list of what an install holds: install.sh
  installs from it and a release packs it. An update never runs a release's code
  before its signature and every digest check, places each unit by temp and rename,
  and restarts only what ran before. Sandboxes follow a healthy update through
  `vendetta sandbox update-all` alone, never through code of the update's.

## Files

- `update::sandboxes`: the sandboxes' step after a healthy update: the worker's
  `sandboxes_update_all` started (it takes any caller no agent runs, as the worker starts it
  itself), followed to its end in a rollout, and kept in `last.json` (`sandboxes`).
- `update`: `layout.rs` (the install, `VENDETTA_INSTALL_PREFIX`, and
  `integrations/binaries.txt` as units), `publish.rs`, `apply.rs` (check, unpack, place,
  snapshot, rollback, `releases/last.json`), `restart.rs` (the scheduler then the worker,
  and health), and `sandboxes.rs` (the sandboxes' entry point after a healthy update).
- `coordinator::rollout`: uploaded releases (`releases/`, the newest two per
  platform) and the rollout (`rollout.json`): the coordinator's own update and restart,
  then every worker's together, and every one rolled back, the coordinator first,
  when any is not healthy.
- `src/worker/coordinator.rs`: uploads and fetches releases and reports updates, each on
  a connection of its own, and runs what the coordinator's `update` and `rollback` ask
  apart from the worker (`coordinator/update.log`), in a transient unit when a user
  service manager runs.
- `install.sh`: `binaries.txt`'s `unit` lines, services it places and never enables or
  starts (the worker's and the coordinator's; on macOS the coordinator's and the omp Master's auth broker's launchd agents,
  disabled), never over an existing one, which keeps its PATH. A release carries none;
  `coordinator setup` places the coordinator's when missing and turns it on.

## Validation

The gate runs only fast Rust and unit tests; the integration tests below run at Deploy, and by hand (`tests/slot --integration python3 tests/X.py`) when you change what one checks.

`python3 tests/update.py`: owned installs (`VENDETTA_INSTALL_PREFIX`) and an owned worker and
scheduler: publish, refusals, apply with restarts, and a release that never becomes healthy
rolled back. `install.sh` or `binaries.txt` changes also run `python3 tests/install_binary.py`.
`python3 tests/rollout.py`: an owned coordinator and two owned workers on their own
installs: a rollout to a good release, and one a worker fails, which rolls all back.
