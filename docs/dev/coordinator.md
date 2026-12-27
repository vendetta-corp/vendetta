# Coordinator

Rules for the coordinator and a worker's side of it. Wire types:
`crates/protocol/src/rpc/coordinator.rs`; what a worker answers:
`src/control/methods/coordinator.rs`; the contract: docs/protocol.md, "Coordinator". Read with
`worker.md`, `agents.md`, `projects.md`, and, for sandboxes and people, `people.md`. The rest:
`coordinator-state.md` (projects, schedules, teams, mutes, shared settings),
`coordinator-apps.md` (its app and ntfy, relay, devices, pushes),
`coordinator-updates.md` (releases, updates, rollouts),
`coordinator-credentials.md` (synced credentials), and
`coordinator-proxies.md` (the Claude and git proxies).

## Behavior to preserve

These rules are the owner's: change them only when asked.

- A worker with no `[coordinator]` table has no link, lease, or merged view.
  `coordinator_status` reads `off`; a coordinator's methods are refused `not_coordinator:`.
- `vendetta coordinator run` is a mode of the one binary, self-hostable, with its own config
  and state. A coordinator holds metadata and routes. Routing never depends on reading a payload.
- Of prompts, answers, and messages it stores the workers' message logs and session files alone
  (`message_logs.rs`), each written by its worker; the owner's app alone reads the logs, no call the files.
  Below 4 GB free it takes no session files, below 2 GB only deletions. A chat whose worker is off is not
  deleted: it may be at work there.
- A worker joins with a single-use code and keeps an Ed25519 identity key and an X25519
  sealing key; the coordinator keeps public keys and token digests only. The same identity
  key may redeem its code again for 60 s until it first links, so a lost answer costs no new code.
- When the coordinator is down, agents keep running, and changes that need it (teams, mutes,
  project settings, schedules) are refused `coordinator_unreachable`.
- The Master runs on one chosen worker, decided only in `coordinator::master`. A joined worker
  starts no Master of its own while the coordinator is down, and a Master left by a move is
  never stopped for the owner.
- A job that must run once (chat and telegram-group polling, forges, Personal Hub, a synced credential's
  refresh) runs only under its lease; every write a lease guards carries its epoch. Epochs only rise.
- People and shares stay on the admin's worker; the coordinator's proxies ask it who gets what.
- Synced credentials are sealed per worker; the coordinator never holds a plaintext credential
  or a key that opens one.

## Routing rules

- Fleet routing is the outermost route (`Control::call` at depth 0, `worker/fleet.rs`):
  a call the worker makes while serving another stays its own.
- The coordinator's channels into a worker (`Server::fleet_hooks`) have owner rights but
  no fleet route and no people: a worker answers with its own entries and sandboxes only and
  never passes on what the coordinator gave it. Fleet events reach only subscribers
  (`Hub::deliver_event`), never the tap that sends its own up.
- A worker's live agents reach the coordinator only as `base::link::agents` lines, and others only
  from its copies (`coordinator/agents.rs`): nothing asks a worker for them. An event that the list
  may have changed stays on its worker; only a changed copy sends `agents` on.
- Where a method runs when what it names is another worker's or a sandbox's is one table,
  `vendetta_protocol::reach`, which the fleet and sandbox routes read. A new method is placed there: `Here` only for what is this machine's or its caller's own,
  with the reason a refusal gives. What a contained worker may ask is in `coordinator::policy`
  (`hosts.md`).
- A call is routed by its method and the keys and handles it names (`route.rs`
  `unwrap_keys`, `KEY_ARGS`); listing keys are wrapped by `WRAPPING`. One about another worker's
  agent is never answered as this worker's: it goes there, or is refused with why
  (`worker_unreachable`, `worker_unsupported`).
- A call on another worker is one `fleet_call` (`worker/one_call.rs`): the coordinator reads which
  worker it is for once (`Router::named`), never per method. What it may ask by a worker's name is
  `WORKER_CALLS` and `reach`; who speaks goes in `origin`, never decided again on the way.
- A call that changes something carries a request id, scoped to the asking worker, and is asked
  again when it is cut off. A read is named in `scan::changes_nothing`, so it takes none.
  `secret_decide` is sent once: a second decision is the owner's.
- A change to what workers ask each other raises `LINK_PROTOCOL` and `CALLS_PROTOCOL` together.
- Each worker checks its caller first as for its sandboxes' agents (the table's `Asker`,
  `origin_for_sandbox` for prompts), since the other runs the call as its owner.
  An origin relayed over the coordinator's or a sandbox's link is kept (`relays_decided_origins`).
- Coordinator owner methods take rule 1 of the owner check only; a coordinator has no viewports.
- Every enrolled worker is a place of every project; an unreachable one is refused `worker_unreachable`.

## Joined lists

`joined.rs` joins the workers' agents, history, overview, projects, project files, alerts, notes, and
Live Activities in the coordinator. Only `vendetta coordinator compare` (`compare.rs`) reads them.

- A read joins copies and never asks a worker. One that is off, silent, or not read keeps its last
  rows, and `computers` says since when and why; it holds up no other's.
- A worker older than the calls between workers (`registry.current`) is asked nothing, and named as
  one that needs the update.
- The joined list decides nothing: a call about an agent goes to its worker, which refuses or takes it.
- Copies are in memory only. The coordinator keeps no second store of titles: what a worker that is
  off had before the coordinator restarted is in its message log, which follows deletions.
- One reader a worker asks one list at a time: after the worker's event for it, else every 30 s, and
  resting nine times what the last answer took. Live agents are never asked for.
- Readers run for 10 minutes after the last `compare`, then the coordinator's regular pass (`tick`)
  drops every copy. Until then a worker that joins later is read too. One that takes 3 s for an
  answer is asked nothing for a minute, or nine times what it took; so is every worker for a minute
  when the coordinator uses half a core or its host's load reaches its cores: `compare` is refused then.
  After a rest a list counts as old until it is read again.
- `compare` puts each joined list beside what the plugins' worker answers for the fleet, up to three
  times, and tells what differed each time: counts, keys, and field names, never a value. Rows of a
  worker that is behind, and of people who share with the plugins' worker, are counted apart: no
  worker tells the coordinator of a person's agents. The order of rows is not compared.
- The plugins' worker's own alerts and Live Activities have plain numbers today, and others in the
  joined list; `compare` names them. An app that changes over must still take the old ones.
- How rows are marked and places named is `joins.rs`, for a worker's own listing of the fleet too.

## Stopping

SIGTERM, SIGINT, and SIGHUP stop the coordinator at once (`serve.rs` `stop_on_signals`): its
loop waits in short steps, so a restart never finds the old one still up.

## The link's loop

`base::link::Driver` owns the WebSocket; everything on a live link goes through it, and nothing a
pass does may wait long. A worker runs it on a thread of its own (`drive`); the coordinator parks
each link (`session.rs`) and runs a pass on its link pool when the socket or the wake fd is
readable, or its tick is due. A link that stops reading for the peer's write deadline is dropped
and every call in flight turns uncertain. So:

- Short socket read and write timeouts once the link runs (`serve::prepare`, `worker::coordinator::prepare`).
- An unread write stays in the socket buffer while the loop reads on; nothing more is queued until it drains.
- A wake fd every queued line writes wakes it, so a line goes out at once.
- The coordinator holds no thread per connection: clients (`clients.rs`), links, and the channels
  workers open (`base::link::Calls`) wait in pollers (`base::park`), a link on its socket and its
  wake fd, no poller nested in another. Three pools (`serve::Pools`): links, which also read the
  channels and answer their `hello`, so a call waiting on a worker never holds up the link that
  brings its answer; clients; and the channels' calls, capped at `CALLS`, so calls stuck on one
  worker hold up no other worker nor any client.
- Links due on the clock are served together on one thread; a turn that runs past `ROUND_TURN`
  brings another thread for the rest.
- Writes to a channel's local stream time out after `LOCAL_WRITE`, ending that channel, never the link.
- Queued output is bounded by `QUEUED` lines and `QUEUED_BYTES`; past either, the link closes.

## Leases on a worker

- `src/worker/leases.rs`: the supervisor's gate asks it per job; a job not asked about for 3 s is released.
  Strict jobs run until a TTL after the last renewal sent, by this worker's clock.
- `enrolled` closes every gate before any plugin starts on a joined worker.
- Leases are in memory: a worker restarted while the coordinator is down holds nothing.
- `fence` answers a plugin's `lease_fence` before a write its lease guards.

## Where things live

- `crates/base` uses no area crate.
- `coordinator.toml` takes `[coordinator]` and `[plugins.app|ntfy|claude-proxy|git-proxy|tools|local-secrets|webhooks]` only.
- `coordinator::setup` never writes over a `coordinator.toml` without `--force`.
- `src/worker/coordinator.rs` rereads the table and enrollment every `COORDINATOR_POLL`, so join
  and leave need no restart. It keeps the Master's worker in `master.json`.
- `people::identity`: `identity.pk8` and `seal.key` are 0600.

## Validation

In-process fleet tests (`src/fleet_tests`) `enroll` with no reload: set
`VENDETTA_TEST_COORDINATOR_POLL_MS`. A relay `cut()` stands for the coordinator down, `kill()` for a worker gone.
