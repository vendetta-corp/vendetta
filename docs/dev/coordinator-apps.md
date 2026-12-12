# Coordinator: apps, relay, and pushes

The coordinator's own app and ntfy plugins, relayed through a linked worker, the
devices and pushes they share with the workers, and how apps fall back to a worker
when the coordinator is down. The coordinator itself, its link, routing, leases,
and the Master: `coordinator.md`, read first; teams: `coordinator-state.md`; updates:
`coordinator-updates.md`. The contract is
docs/protocol.md, "Coordinator", and docs/app-protocol.md, "Workers"; the apps'
side is `apps.md`.

## Behavior to preserve

These rules are the owner's (2026-11-28): change them only when asked.

- When the coordinator is down, apps reach the workers directly with the same token
  (the `workers` of `crates/app-wire` name their endpoints), and agents keep running.
  An empty `workers` never clears the list an app knows: the coordinator's app keeps the
  last it read, and the kit keeps a named list, since a just-restarted coordinator may name
  none and then not answer.
- The coordinator's app, ntfy, and webhooks are the shipped plugins, relayed, never
  reimplemented. Its webhooks' `trigger_schedule` runs each schedule on its target
  (`control/methods/schedules.rs` `runs_elsewhere`, `fleet_schedule`), as any worker's
  does; a hook's secret is `env` or `command`, since `secret_config` reads the relay
  worker's own config.
- One push for each alert: while a worker is linked, the coordinator's plugins push
  for the whole fleet and the worker's own push nothing.

## Files

- `coordinator::plugins`: the coordinator's plugins (`[plugins.app|ntfy]`, and
  the proxies, `coordinator-proxies.md`), their
  state under `plugins/vendetta`, started once a first worker links; `pair`; the relay
  of the app's and ntfy's control connections; the app's devices: adopting a worker's,
  copying the coordinator's out, and the revoked list (`app-devices-revoked.json`).
- `people::tailnet`: the coordinator runs no tailscale plugin; the worker's on
  the same host serves its `listen` port (target `coordinator`) and its app's
  (`coordinator-app`) from `coordinator.toml`, while `[plugins.tailscale] coordinator`
  is set.
- `src/worker/relay.rs`: a relayed plugin on the worker: `serve_as` serves a coordinator
  channel whose hello is `relay:NAME` in the worker's own process, as `coordinator-NAME`
  (the shipped manifest), so the plugin's calls carry its rights and see the fleet.
  `coordinator::app_devices`: the merge of devices both ways, and a worker's own it tells.
- `plugins/app/src/app_server/coordinator.rs`: `quiet` while the worker is linked (no
  push, no Live Activity), and `workers` for snapshots, from `list_workers`, on the
  coordinator's own app (`VENDETTA_COORDINATOR_PLUGIN`): every worker with its registry
  state, each change a `workers` event (`State::set_workers`). ntfy keeps quiet the same way.
  A chat names a worker only by the name `list_workers` gave, never its id: until the first
  poll it names none, and each chat whose worker's name arrives or changes is told again
  (`State::set_worker_names`).

## The web page's policy

`web/policy.txt`: `app_web.rs` `page_policy` puts the coordinator's workers' origins
(socket and media) where it says `{workers}`, and nothing else, so a page from the
coordinator reaches them while it is down; a page loaded before a worker joined
reaches it after a reload. The dev server serves it on `?policy=ORIGIN,…`, and
`e2e/fleet.spec.ts` falls back to a worker on another origin under it.

## Relay

The coordinator's app and ntfy are relayed, not reimplemented: each control connection
of theirs goes over a link channel to one linked worker (the Master's first, as
`master.rs` resolves it) and is
served there as that worker's plugin `coordinator-NAME`, which sees the fleet through
`fleet.rs`. Rules:
- The coordinator's own app serves the fleet's Master as though its config had
  `[master.start]` (a coordinator's never does): the Master's chat is marked, and
  starting it is the relay worker's `launch_options` `master_start` to allow. Only chats
  the relay worker lists as its own take its name; a chat it does not list names none.
- A relayed connection has the plugin's rights, never the owner's: the worker serves it
  in its own process as `coordinator-NAME`, a peer no other connection can be, one
  thread per connection. The owner gate and pairing decide what
  a device may do, as on a worker.
- Config references: the relay hello carries every `{ secret }` reference of
  `coordinator.toml` (`policy::coordinator_references`), names only, never a value.
  The relay worker confirms and reads them as its own config's, for `coordinator-NAME`
  alone; the coordinator's other plugins' `secret_config` goes there over a
  `relay:NAME` channel that serves nothing else. The coordinator never reads a vault.
- Shared settings: the relay reads the switch key a `ui_call` of its app flips
  (`settings::edit::expected_flip`; the value too for a "Turn on" ask). The relay worker
  answers `{shared_set: {key, value}}` and applies nothing; the relay writes the key it
  read, with the answer's boolean, to `coordinator.toml`'s untargeted `[[shared]]` only
  when the answer is for that key (`apply_flip`). A worker approves; it never names the key.
- Fleet installs: the relay reads the entry from its app's `ui_call` alone (`fleet:ID`,
  `settings::edit::expected_install`). The relay worker, after `require_admin` and
  `require_owner_decision`, answers `{install_confirm: args}` and installs nothing; the relay
  records the confirmation only when the answer names that entry as `installs.json` holds it
  (`installs::confirm`), then pins its `source` and `commit` in the untargeted `[[shared]]`.
  The row shows on every joined worker's page (one page for every viewer), its status
  "Confirm it in the app paired with your coordinator.", which is also the refusal of its
  Install pressed on a worker's own app.
- No loops: a relayed channel sees the fleet; the coordinator's routing channels
  (`coordinator` in `serve_as`) see only the worker's own, and never relay.
- Failover: when the relayed worker's link ends, the plugin's connection ends and it
  connects again, to the next linked worker; nothing is lost beyond what a worker
  restart loses.
- One push: a linked worker's own app and ntfy push nothing; the coordinator's push for
  all, from the merged `alerts`, `live`, and `notifications`.
- One read state for the badge: a device paired with a worker reads there, while the
  coordinator's app pushes with its own count. A linked worker's app writes its read
  markers by `fleet_key`, a deleted chat's at its last message (`app-reads.json`, `app_server/coordinator.rs` `tell_reads`), the
  worker sends them whole on its link (`reads`), the coordinator merges them
  (`plugins.rs` `take_reads`, `app-fleet-reads.json`), and its app reads its chats up to
  them (`State::take_fleet_reads`). The format is `vendetta_protocol::app_reads`.
- Its chats in a Delete: its router's service declares `bound_topics` alone, as
  `coordinator-app` (`chat_router::service::name`), which the relay worker registers
  while refusing any other service of a relayed plugin (`server.rs` `set_services`). A
  deletion planned there (its own agent's, or another worker's after that worker deleted
  it) names its chat in the relay worker's journal, tagged with that service, and only
  its router acts on it (`reset.rs`). A worker that deletes conversations of its own
  (`deletion::carry_out`, any path) tells the coordinator (`fleet::tell_deleted`,
  `fleet_chats_deleted`, 256 keys a call; keys it did not answer are told again at the
  next deletion or link), which has the relay worker delete its plugins' chats of them
  (`delete_bound_chats`, one key that fails logged and the rest deleted), unless the
  relay worker deleted them itself.
- A worker's newer link closes its older one at once (`Router::add`), and a channel
  number used again belongs to the newest stream alone (`Link::open_stream`).

## Devices

- Adopt: a linked worker tells its own paired devices and web push key (`paired`) at
  link (none, when it has none) and whenever they change, and the coordinator adopts every linked worker's (all
  of an owner's workers' devices are the owner's), so existing pairings carry over and
  are pushed to. Its app waits up to 10 s at its first start for the Master's worker's
  (`master.rs`; a coordinator with no app starts its plugins at once), and takes that worker's web push key while no browser is subscribed to
  its own.
- Web push keys: a subscription is bound to the key it was made with, which it names
  (`key`; the app fills its own into older ones at start, the coordinator the reporting
  worker's). An app pushes only to subscriptions of its own key (`web_push.rs` `signs`).
  A linked worker's app, otherwise quiet, still pushes to subscriptions of its own key
  when the coordinator's app holds another (`devices` carries that key), so a browser
  subscribed on a worker whose key differs from the Master's worker's gets one push,
  from that worker. APNs needs no such key: the coordinator pushes to every iPhone.
- Never drop: the coordinator's devices go to every worker (`devices`) and are merged,
  never replacing; of a device both hold, the one seen later wins (ties: the worker's on
  the coordinator, the worker's own on the worker), so push tokens a device registers
  directly on a worker reach the coordinator. A device registering a push token, a web
  push subscription, or Live Activities counts as seen then (`last_seen_ms`, in the app's
  `handle.rs`), so its new tokens win on the other side too. Only `coordinator revoke` removes a device:
  it adds the digest to the revoked list and drops the device in one step under the app's device lock,
  which a worker's report merges under too. Each `devices` line carries the revoked list, and
  every worker drops it.
- One holder per token: an APNs token, push-to-start token, or web push endpoint is one
  install's. A phone paired again keeps its tokens, so the old pairing may still hold them
  on another worker, seen at the same time as the copy that cleared them. Every merge
  (`app_devices::merged`) and every read of the app's registry (`Devices::one_holder_each`)
  leaves each with the device seen last, so it is pushed to once.

## Validation

Integration tests here run at Deploy, not in the gate; run one by hand when you change it.

`python3 tests/coordinator_apps.py` (the coordinator's own app, a device, and a stand-in push service).
In process: `fleet_tests::app_delete`, a stand-in relayed app's chats deleted with B's agent and A's own, and with one B deletes itself.
`python3 tests/coordinator_webhooks.py` (the coordinator's webhooks running a schedule on its worker, and a worker's own).
