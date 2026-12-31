# Coordinator

Wire types:
`crates/protocol/src/rpc/coordinator.rs`; what a worker answers:
`src/control/methods/coordinator.rs`; the contract: docs/protocol.md, "Coordinator". Read with
`worker.md`, `agents.md`, `projects.md`, and, for sandboxes and people, `people.md`. The rest:
`coordinator-{state,apps,updates,credentials,proxies}.md`.

## Behavior to preserve

- A worker with no `[coordinator]` table has no link, lease, or merged view.
  `coordinator_status` reads `off`; a coordinator's methods are refused `not_coordinator:`.
- `vendetta coordinator run` is a mode of the one binary, self-hostable, with its own config
  and state. A coordinator holds metadata and routes. Routing never depends on reading a payload.
- Of prompts, answers, and messages it stores the workers' message logs and session files alone
  (`message_logs.rs`), each written by its worker; the owner's app alone reads the logs (`log_sums` counts
  and hashes ids for their worker), and the owner's own workers alone get a chat's files (`giving.rs`).
  Below 4 GB free it takes no session files, below 2 GB only deletions. A chat deleted while its worker is off waits (`deletion.md`).
- Group chats are the one thing it writes and reads itself: their words stand in a message log of its own alone, and it reads them to find names and write prompts (`plans/groups.md`). `coordinator/groups.rs` is what `crates/group-host` needs of it. A person's calls (`group_for_person`) come from their own worker alone, whose name the link gives and never the call. Only the owner's workers hear of them (`is_told`); a made host is called for its own agents' groups alone. A joining worker's own come over in calls that can each be made again (`group-host`'s `taking.rs`); it keeps one only from its file on, and takes none while a list of the groups is on its way to that worker. Nothing in a link's loop waits for a group.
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
  no fleet route and no people but shared chats' (`owners_worker`): a worker answers with its own entries and sandboxes only and
  never passes on what the coordinator gave it. Fleet events reach only subscribers
  (`Hub::deliver_event`), never the tap that sends its own up.
- A worker's live agents reach the coordinator only as `base::link::agents` lines, and others only
  from its copies (`coordinator/agents.rs`): nothing asks a worker for them. Only a changed copy
  sends `agents` on, never the worker's own event.
- Where a method runs when what it names is another worker's or a sandbox's is one table,
  `vendetta_protocol::reach`. Place a new method there: `Here` only for what is this machine's or
  its caller's own, with the reason a refusal gives. What a contained worker may ask:
  `coordinator::policy` (`hosts.md`).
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
- A change to what workers ask each other raises `LINK_PROTOCOL` and `CALLS_PROTOCOL` together, but for
  a field older versions refuse (`deny_unknown_fields`).
- Each worker checks its caller first as for its sandboxes' agents (the table's `Asker`,
  `origin_for_sandbox` for prompts), since the other runs the call as its owner. One an
  agent makes in the owner's place (`agents_may`) goes with `for_agent`: nobody is the owner there.
  An origin relayed over the coordinator's or a sandbox's link is kept (`relays_decided_origins`).
- Coordinator owner methods take rule 1 of the owner check only (no viewports here), and of plugins only one that `approves_secrets`.
- Auto (`auto.rs`) picks by what workers told (`harnesses`), never by asking them. Only a refusal in
  `launch::asks_the_next` passes a launch on: one that may have run ends it. A client that checks
  first or waits for a clone goes on with the `place` answered, never with `auto` again.
- Every enrolled worker is a place of every project, except the coordinator's own while `[coordinator] agents` is off (`joins::leave_out_closed`); an unreachable one is refused `worker_unreachable`. `list_workers` keeps naming it (`no_agents`), and `fleet_places` keeps it: chats already there stay found.

## The link's loop

`base::link::Driver` owns the WebSocket; nothing a pass does may wait long. A link that stops
reading for the peer's write deadline is dropped and every call in flight turns uncertain. So:

- Short socket read and write timeouts once the link runs (`serve::prepare`, `worker::coordinator::prepare`).
- A wake fd every queued line writes wakes it, so a line goes out at once.

## Leases on a worker

- `enrolled` closes every gate before any plugin starts on a joined worker.
- Leases are in memory: a worker restarted while the coordinator is down holds nothing.
- `fence` answers a plugin's `lease_fence` before a write its lease guards.
- A leased plugin configured in `coordinator.toml` belongs on the coordinator's own computer's worker (`coordinator::local_worker`): when that worker is linked and wants it, a present holder's renewal is refused `lease_handover` without extending or dropping the grant; the holder stops its plugin first and calls `lease_release` only after the plugin process has exited (or the old grant expires), so two never run at once.

## Where things live

- `coordinator.toml` takes `[coordinator]`, `[[shared]]`, `[[placement]]`, and `[plugins.NAME]` for any plugin: the eight (`app`, `ntfy`, `claude-proxy`, `git-proxy`, `tools`, `local-secrets`, `webhooks`, `places`) run in the coordinator's process; every other plugin table is read by the worker on the coordinator's own computer (`config.toml` > `coordinator.toml` `[plugins.*]` > `shared.toml` > defaults). `places` is the owner's own program (`auto.rs`).
- `coordinator::local_worker(&registry)` alone says which enrolled worker is on the coordinator's own computer, however it joined.
- `own_worker.rs` alone brings that worker up, on its own thread: it joins it in-process (no invite code) and starts its services when they are not *enabled*, never asking whether they run: a deploy stops them while the coordinator is up. The service manager supervises them, never the coordinator.
- The coordinator asks no worker for a list it joins (`joined.rs`): each tells its own as they
  change (`base::link::lists`), whole only after a gap. A new list is a line in `LISTS`, with the
  events that may change it. The other workers read these copies, and hear of a change after.
- Harnesses are the worker's own but for who asks `harnesses {fleet: true}` (the chat router): those
  of a computer that is off, or while the coordinator is, stay as last told. A chat whose agent is
  listed with a harness not known here never ends, and what is sent there waits (`unknown_harness`).
- An action that decides by such a list waits for one on its way (`fleet.rs` `listed_to_act`,
  `Joined::wait`), and what it refuses after says whose list is missing. What only shows a list or
  a picture never waits, nor do the calls beside a waiting one on the app's connection (`app.rs` `cancel_later`).
- `src/worker/coordinator.rs` rereads the table and enrollment every `COORDINATOR_POLL`, so join
  and leave need no restart. It keeps the Master's worker in `master.json`.

## Validation

In-process fleet tests (`src/fleet_tests`) `enroll` with no reload: set
`VENDETTA_TEST_COORDINATOR_POLL_MS`. A relay `cut()` stands for the coordinator down, `kill()` for a worker gone.
