# Coordinator

Rules for the coordinator (Forgejo #39) and a worker's side of it:
`crates/protocol/src/rpc/coordinator.rs` (the wire types), `worker_key` in
`crates/protocol/src/keys.rs`, `src/control/methods/coordinator.rs` (what a worker
answers), and the `workers` of `crates/app-wire`. The contract is docs/protocol.md,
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
- The Master runs on one chosen worker; the coordinator only routes to it.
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
- `src/worker/coordinator.rs`: the worker's `[coordinator] url`, `join` and `leave`, its
  keys (`coordinator/identity.pk8` Ed25519 and `seal.key` X25519, 0600) and
  `enrollment.json`, and the link thread `notifications.rs` starts: it rereads the
  table and enrollment every `COORDINATOR_POLL`, so a join or leave needs no restart.

## Validation

`python3 tests/coordinator.py` (owned coordinator and workers; `VENDETTA_TEST_COORDINATOR_POLL_MS`).
