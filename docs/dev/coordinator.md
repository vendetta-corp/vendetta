# Coordinator

Rules for the coordinator (Forgejo #39) and a worker's side of it:
`crates/protocol/src/rpc/coordinator.rs` (the wire types), `worker_key` in
`crates/protocol/src/keys.rs`, and `src/control/methods/coordinator.rs` (what a worker
answers). The contract is docs/protocol.md, "Coordinator". Read with `worker.md`,
`agents.md`, `projects.md`, and, for sandboxes and people, `people.md`. Five more files
hold the rest: `coordinator-state.md` (projects, schedules, teams, mutes),
`coordinator-apps.md` (its app and ntfy, their relay, devices, pushes, the apps'
fallback), `coordinator-updates.md` (releases, updates, rollouts),
`coordinator-credentials.md` (synced credentials, sealed per worker), and
`coordinator-proxies.md` (the Claude and git proxies beside it).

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
  `join` asks again for 45 s while the coordinator does not answer; the same identity
  key may redeem its code again for 60 s until it first links (a new token, the same
  id), so an answer lost on a loaded host costs no new code (`enroll.rs`).
- When the coordinator is down, agents keep running on their workers, and changes that
  need it (teams, mutes, project settings, schedules) are refused
  `coordinator_unreachable` (`coordinator-state.md`). Apps, the relay, and pushes:
  `coordinator-apps.md`.
- The Master runs on one chosen worker; the coordinator only routes to it. Which one is
  decided only in `coordinator::master`; a joined worker keeps the word, so it
  starts none of its own while the coordinator is down, and a Master left by a move is
  never stopped for the owner.
- A job that must run once (chat polling, forges, Personal Hub, a synced credential's
  refresh) runs only under its lease; every write a lease guards carries its epoch.
- People and shares stay on the admin's worker; the coordinator's proxies ask it who
  gets what (`coordinator-proxies.md`).
- Synced credentials are sealed per worker (`coordinator-credentials.md`); the coordinator never holds a
  plaintext credential or a key that opens one.

## Routing rules

- Fleet routing is the outermost route (`Control::call` at depth 0, `worker/fleet.rs`):
  a call the worker makes while serving another stays its own.
- The coordinator's channels into a worker are served by `Server::fleet_hooks`: owner
  rights, `coordinator_link` (no fleet route, no people), so a worker answers with its
  own entries and sandboxes only and never passes on what the coordinator gave it.
  The fleet's events reach only its subscribers (`Hub::deliver_event`), never the tap
  that sends its own up.
- A call is routed by its method and the keys and handles it names (`route.rs`
  `unwrap_keys`, `KEY_ARGS`); a listing's entries pass through as written, keys
  wrapped by `WRAPPING`.
- Each worker checks its caller first as for its sandboxes' agents (`OWNER_ONLY`,
  `origin_for_sandbox` for prompts), since the other runs the call as its owner's. An
  origin relayed over the coordinator's or a sandbox's link was decided by the relay and
  is kept, for a host's sandboxes as for its own agents (`relays_decided_origins`).

## Stopping

SIGTERM, SIGINT, and SIGHUP stop the coordinator at once, with a line naming the signal
(`serve.rs` `stop_on_signals`): its main loop waits out its poll in short steps, so a
coordinator started right after, as a service restart does, never finds this one still up.

## The link's one thread

`link::drive` owns the WebSocket, and nothing it does may wait long: a link that stops
reading for the other side's write deadline is dropped, and every call in flight on it
turns uncertain (the worker then closes that control connection). So its socket gets
short read and write timeouts once the link runs (`serve::prepare`,
`worker::coordinator::prepare`); a write the peer has not read yet stays in the socket's
buffer while the loop reads on, no more lines are queued until it drains, and the link
ends only after the peer read nothing for `WRITE_DEADLINE`. Between reads it waits in
`poll` on the socket and on a wake fd every queued line writes, at most its idle step
(the worker's 50 ms, the coordinator's 500 ms): a line goes out at once, never at the next
step, and a read is tried only once the socket has bytes or right after one that took a
message. Its writes to a channel's
local stream time out after `LOCAL_WRITE`, which ends that channel, never the link.
What waits to be sent is bounded twice, by `QUEUED` lines and by `QUEUED_BYTES` (128 MiB,
a few of the largest lines): past either, the link closes, so a peer slow to read costs
this end no more memory than that.
`both_ends_sending_more_than_the_socket_holds_keep_the_link` covers both ends sending
more at once than the sockets hold.

## Files

- `crates/base/src/`: what every area reads, using no area itself: config tables (`settings/`),
  enrollment, identity, the link, the proxies' word, sealed credentials.
- `coordinator`: the `vendetta coordinator` commands, `coordinator.toml`
  (`[coordinator]` and `[plugins.app|ntfy|claude-proxy|git-proxy|tools|webhooks]` only), its state and socket paths,
  and the link's own lines (`Own`: hello, join, leave, welcome, joined, left, refused,
  ping, pong, connect, proxy_folders, and the rest) on `crates/link`'s envelope.
- `coordinator::setup`: `coordinator setup`: a minimal `coordinator.toml`, never
  over one without `--force`, then the service enabled and restarted, its file
  (`integrations/vendetta-coordinator.service`, `dev.vendetta.coordinator.plist`)
  placed when install.sh has not (`coordinator-updates.md`).
- `coordinator::status`: `coordinator status`, the worker's `coordinator_status` as text
  or JSON; its `master` is `coordinator/master.json` while enrolled.
- `coordinator::serve`: `coordinator run`: its control socket (`hello`,
  `subscribe`, `list_workers`, `coordinator_invite`, `coordinator_remove`) and the
  `/v1/worker` WebSocket on loopback `listen`. Owner methods take rule 1 of
  `control/owner.rs` (no agent runs the caller); a coordinator has no viewports.
- `coordinator::registry`: `workers.json` (0600, token digests only) and which
  workers are linked; a newer link of one worker replaces the older. A worker removed or
  gone is kept in `former` by its identity key, so joining again it gets its id and name
  back, and the apps' chats of its agents stay its own.
- `coordinator::enroll`: invites (one pending, 10 minutes, 5 tries, as the app's
  pairing) and the owner's commands through the control socket.
- `coordinator::leases`: grants and `leases.json` (each job's last epoch kept, so
  epochs only rise), the restart quiet TTL, the holder's link gone a TTL before a job
  moves, the Master's worker first, `fence` for any link call carrying `lease: {job,
  epoch}`, and `serve`, the `lease_*` calls on a worker-opened channel. `serve.rs`
  pushes `leases` to each link when the grants' version rises.
- `src/worker/leases.rs`: what this worker holds and wants. The supervisor's gate
  (`src/plugins.rs`) asks it per job; asking marks the job wanted, and a job not asked
  about for 3 s is released. Held jobs run while held; strict ones until a TTL after the
  last renewal was sent, by this worker's clock. `enrolled` closes every gate before any
  plugin starts on a joined worker. Leases are in memory: a worker restarted while the
  coordinator is down holds nothing. `fence` answers a plugin's `lease_fence` (the Personal
  Hub's reminder acks) before a write elsewhere that its lease guards.
- `crates/plugins`: `Manifest::lease` and a table's `lease`, `Plugin::lease_job`, and the
  supervisor's `standby` while the gate is shut.
- `base::link`: one link as either end runs it: leases on channels this end
  opens, channels the other opens served by a local stream, events on channel 0, pipes to
  the coordinator's proxies (`coordinator-proxies.md`), and `drive`, the one thread that
  owns the WebSocket. Everything on a live link goes
  through it: fleet calls, lease calls, `leases` grants, and `update` and `rollback`.
- `coordinator::route`: the coordinator's sessions, `fleet_list` (the others'
  listings, wrapped), `fleet_call` (one worker's agent, its handle that worker's own
  again: `people::remote::inner_handle`), `fleet_create`, and events passed on.
- `coordinator::tools`: a worker's pipe to another worker's gateway or the
  coordinator's own (`plugins/tools/AGENTS.md`), the consumer's name written first.
- `coordinator::master`: the Master's worker (`master_worker`, else the first
  enrolled), reread from `coordinator.toml`; `serve.rs` tells each link at its welcome
  and on change, and answers `fleet_master` by sending the call to it.
- `src/worker/fleet.rs`: a worker's fleet route: merged listings with this connection's
  handles, calls forwarded through the coordinator, and the link it holds. `asked` keeps
  who did not answer (a linked worker's failed call, or an enrolled one not linked, from
  `registry::fleet_places`), so every enrolled worker is a place of every project and a
  Resources host, unreachable ones refused `worker_unreachable`.
- `base::enrollment`: `enrollment.json` and the Master's place;
  `src/worker/coordinator.rs`: the worker's `[coordinator] url`, `join` and `leave`,
  and the link thread `notifications.rs` starts: it rereads the table and enrollment
  every `COORDINATOR_POLL`, so a join or leave needs no restart.
  It uploads and fetches releases and runs updates (`coordinator-updates.md`).
  It keeps the coordinator's word on the Master's worker in `master.json`;
  `master_place` reads it (again whenever it or the enrollment changes), and
  `master_start::project` holds no Master on a worker that does not run it.
- `people::identity`: the worker's keys, `coordinator/identity.pk8` (Ed25519) and
  `seal.key` (X25519), 0600, made on first use: the one identity that join registers
  and releases are signed with.

## Validation

Integration tests here run at Deploy, not in the gate; run one by hand when you change it.

In process (`src/fleet_tests`, World's coordinator and workers, Deploy's nextest): `coordinator`,
`leases`, `schedules`, `credentials`, and `hosts`, with stand-in workers on links of their own and a
relay `cut()` as the coordinator down. Workers `enroll` with no reload: set
`VENDETTA_TEST_COORDINATOR_POLL_MS`. Their Python tests run nightly.

`python3 tests/coordinator.py` (nightly; the CLI's `coordinator status` text and signals; `VENDETTA_TEST_COORDINATOR_POLL_MS`).
`python3 tests/coordinator_setup.py`: `coordinator setup` on owned config with a stand-in
`systemctl`: the config it writes runs a coordinator, the refusal without `--force`.
`python3 tests/coordinator_fleet_places.py`: an owned coordinator, A with a checkout and
`mac` with none: A offers mac (clonable), a launch there clones and starts there, and with
mac stopped A still offers it, refused `worker_unreachable`, and Resources lists it.
`python3 tests/coordinator_leases.py` (nightly; scripted leased plugins; `VENDETTA_TEST_LEASE_TTL_MS`).
`python3 tests/coordinator_master.py`: an owned coordinator and two owned workers with tmux
servers and the fixture Master: only the master worker starts one, start_master from the
other reaches it, the other's command feed reaches it as `master_feed` (refused from any
caller but the coordinator's link), the coordinator down leaves the other with none, and
`master_worker` moves it.
