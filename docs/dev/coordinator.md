# Coordinator

Rules for the coordinator (Forgejo #39) and a worker's side of it:
`crates/protocol/src/rpc/coordinator.rs` (the wire types), `worker_key` in
`crates/protocol/src/keys.rs`, `src/control/methods/coordinator.rs` (what a worker
answers), the `workers` of `crates/app-wire`, and releases and updates in
`src/update/`: `layout.rs` (the install, `VENDETTA_INSTALL_PREFIX`, and
`integrations/binaries.txt` as units), `publish.rs`, `apply.rs` (check, unpack, place, snapshot,
rollback, `releases/last.json`), `restart.rs` (the scheduler then the worker, and health),
and `machines.rs` (the machines' entry point after a healthy update). The contract is docs/protocol.md,
"Coordinator", and docs/app-protocol.md, "Workers". Read with `worker.md`, `agents.md`,
`projects.md`, and, for machines and people, `people.md`.

## Behavior to preserve

These rules are the owner's (2026-11-28): change them only when asked.

- A worker with no `[coordinator]` table works exactly as one did before coordinators:
  no link, no lease, no merged view. `coordinator_status` reads `off`, and a
  coordinator's methods are refused `not_coordinator:`.
- One binary: `vendetta coordinator run` is a mode, self-hostable, with its own config
  and state. A coordinator holds metadata and routes; prompts, answers, and messages are
  never stored there. Live traffic through it is TLS and not end-to-end encrypted this
  round (a hosted coordinator is a trusted provider; self-hosting is the private
  option); routing never depends on reading a payload a later E2E round would seal.
- A worker joins with a single-use code and keeps an Ed25519 identity key and an X25519
  sealing key from join; the coordinator keeps public keys and token digests only.
- When the coordinator is down, agents keep running on their workers, apps reach the
  workers directly with the same token, and changes that need it (teams, mutes,
  project settings) are refused `coordinator_unreachable`.
- The Master runs on one chosen worker; the coordinator only routes to it. Which one is
  decided only in `src/coordinator/master.rs`; a joined worker keeps the word, so it
  starts none of its own while the coordinator is down, and a Master left by a move is
  never stopped for the owner.
- A job that must run once (chat polling, forges, Personal Hub, a synced credential's
  refresh) runs only under its lease; every write a lease guards carries its epoch.
- People and shares stay on the admin's worker.
- Updates: a worker installs only a release signed by a key the owner approved, with
  every digest matching. A rollout updates the coordinator, then every enrolled worker
  together, and rolls every one back if any fails its health check: there is one link
  protocol, never a release of skew. Updates default to `notify`. Running machines are
  only marked `outdated`, never recreated by an update.
- Synced credentials (later) are sealed per worker; the coordinator never holds a
  plaintext credential or a key that opens one.
- `integrations/binaries.txt` is the one list of what an install holds: install.sh
  installs from it and a release packs it. An update never runs a release's code
  before its signature and every digest check, places each unit by temp and rename,
  and restarts only what ran before. Machines follow a healthy update through
  `vendetta machine update-all` alone, never through code of the update's.

## Routing rules

- Fleet routing is the outermost route (`Control::call` at depth 0, `worker/fleet.rs`):
  a call the worker makes while serving another stays its own.
- The coordinator's channels into a worker are served by `Server::fleet_hooks`: owner
  rights, `coordinator_link` (no fleet route, no people), so a worker answers with its
  own entries and machines only and never passes on what the coordinator gave it.
  The fleet's events reach only its subscribers (`Hub::deliver_event`), never the tap
  that sends its own up.
- A call is routed by its method and the keys and handles it names (`route.rs`
  `unwrap_keys`, `KEY_ARGS`); a listing's entries pass through as written, keys
  wrapped by `WRAPPING`.
- Each worker checks its caller first as for its machines' agents (`OWNER_ONLY`,
  `origin_for_machine` for prompts), since the other runs the call as its owner's.

## Files

- `src/coordinator/mod.rs`: the `vendetta coordinator` commands, `coordinator.toml`
  (`[coordinator]` and `[plugins.app|ntfy|tailscale]` only), its state and socket paths,
  and the link's own lines (`Own`: hello, join, leave, welcome, joined, left, refused,
  ping, pong) on `crates/link`'s envelope.
- `src/coordinator/serve.rs`: `coordinator run`: its control socket (`hello`,
  `subscribe`, `list_workers`, `coordinator_invite`, `coordinator_remove`) and the
  `/v1/worker` WebSocket on loopback `listen`. Owner methods take rule 1 of
  `control/owner.rs` (no agent runs the caller); a coordinator has no viewports.
- `src/coordinator/registry.rs`: `workers.json` (0600, token digests only) and which
  workers are linked; a newer link of one worker replaces the older.
- `src/coordinator/enroll.rs`: invites (one pending, 10 minutes, 5 tries, as the app's
  pairing) and the owner's commands through the control socket.
- `src/coordinator/leases.rs`: grants and `leases.json` (each job's last epoch kept, so
  epochs only rise), the restart quiet TTL, the holder's link gone a TTL before a job
  moves, the Master's worker first, `fence` for any link call carrying `lease: {job,
  epoch}`, and `serve`, the `lease_*` calls on a worker-opened channel. `serve.rs`
  pushes `leases` to each link when the grants' version rises.
- `src/worker/leases.rs`: what this worker holds and wants. The supervisor's gate
  (`src/plugins.rs`) asks it per job; asking marks the job wanted, and a job not asked
  about for 3 s is released. Held jobs run while held; strict ones until a TTL after the
  last renewal was sent, by this worker's clock. `enrolled` closes every gate before any
  plugin starts on a joined worker. Leases are in memory: a worker restarted while the
  coordinator is down holds nothing.
- `crates/plugins`: `Manifest::lease` and a table's `lease`, `Plugin::lease_job`, and the
  supervisor's `standby` while the gate is shut.
- `src/coordinator/link.rs`: one link as either end runs it: leases on channels this end
  opens, channels the other opens served by a local stream, events on channel 0, and
  `drive`, the one thread that owns the WebSocket. Everything on a live link goes
  through it: fleet calls, lease calls, `leases` grants, and `update` and `rollback`.
- `src/coordinator/route.rs`: the coordinator's sessions, `fleet_list` (the others'
  listings, wrapped), `fleet_call` (one worker's agent, its handle that worker's own
  again: `people::remote::inner_handle`), `fleet_create`, and events passed on.
- `src/coordinator/master.rs`: the Master's worker (`master_worker`, else the first
  enrolled), reread from `coordinator.toml`; `serve.rs` tells each link at its welcome
  and on change, and answers `fleet_master` by sending the call to it.
- `src/worker/fleet.rs`: a worker's fleet route: merged listings with this connection's
  handles, calls forwarded through the coordinator, and the link it holds.
- `src/worker/coordinator.rs`: the worker's `[coordinator] url`, `join` and `leave`,
  `enrollment.json`, and the link thread `notifications.rs` starts: it rereads the
  table and enrollment every `COORDINATOR_POLL`, so a join or leave needs no restart.
  It uploads and fetches releases and reports updates, each on a connection of its own,
  and runs what the coordinator's `update` and `rollback` ask apart from the worker
  (`coordinator/update.log`), in a transient unit when a user service manager runs.
  It keeps the coordinator's word on the Master's worker in `master.json`;
  `master_place` reads it (again whenever it or the enrollment changes), and
  `master_start::project` holds no Master on a worker that does not run it.
- `src/worker/identity.rs`: the worker's keys, `coordinator/identity.pk8` (Ed25519) and
  `seal.key` (X25519), 0600, made on first use: the one identity that join registers
  and releases are signed with.
- `src/coordinator/rollout.rs`: uploaded releases (`releases/`, the newest two per
  platform) and the rollout (`rollout.json`): the coordinator's own update and restart,
  then every worker's together, and every one rolled back, the coordinator first,
  when any is not healthy.

## Validation

`python3 tests/coordinator.py` (owned coordinator and workers; `VENDETTA_TEST_COORDINATOR_POLL_MS`).
`python3 tests/coordinator_leases.py` (scripted leased plugins; `VENDETTA_TEST_LEASE_TTL_MS`).
`python3 tests/update.py`: owned installs (`VENDETTA_INSTALL_PREFIX`) and an owned worker and
scheduler: publish, refusals, apply with restarts, and a release that never becomes healthy
rolled back. `install.sh` or `binaries.txt` changes also run `python3 tests/install_binary.py`.
`python3 tests/rollout.py`: an owned coordinator and two owned workers on their own
installs: a rollout to a good release, and one a worker fails, which rolls all back.
`python3 tests/coordinator_master.py`: an owned coordinator and two owned workers with tmux
servers and the fixture Master: only the master worker starts one, start_master from the
other reaches it, the other's command feed reaches it as `master_feed` (refused from any
caller but the coordinator's link), the coordinator down leaves the other with none, and
`master_worker` moves it.
