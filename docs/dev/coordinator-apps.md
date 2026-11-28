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
- The coordinator's app and ntfy are the shipped plugins, relayed, never reimplemented.
- One push for each alert: while a worker is linked, the coordinator's plugins push
  for the whole fleet and the worker's own push nothing.

## Files

- `src/coordinator/plugins.rs`: the coordinator's `[plugins.app|ntfy]`, their
  state under `plugins/vendetta`, started once a first worker links; `pair`; the relay
  of the app's and ntfy's control connections; and the copies of the app's devices.
- `src/plugins/tailnet.rs`: the coordinator runs no tailscale plugin; the worker's on
  the same computer serves its `listen` port (target `coordinator`) and its app's
  (`coordinator-app`) from `coordinator.toml`, while `[plugins.tailscale] coordinator`
  is set.
- `src/worker/relay.rs`: a relayed plugin on the worker: `serve_as` hands a coordinator
  channel whose hello is `relay:NAME` to a `vendetta coordinator relay` helper the worker
  trusts as `coordinator-NAME` (the shipped manifest), so the plugin's calls carry its
  rights and see the fleet. `src/worker/app_devices.rs`: the devices the coordinator copies.
- `plugins/app/src/app_server/coordinator.rs`: `quiet` while the worker is linked (no
  push, no Live Activity), and `workers` for snapshots, from `list_workers`, on the
  coordinator's own app (`VENDETTA_COORDINATOR_PLUGIN`). ntfy keeps quiet the same way.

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
- A relayed connection has the plugin's rights, never the owner's: the helper is a
  process the worker trusts by pid and start time, as it trusts its own plugins. The
  owner gate and pairing decide what a device may do, as on a worker.
- No loops: a relayed channel sees the fleet; the coordinator's routing channels
  (`coordinator` in `serve_as`) see only the worker's own, and never relay.
- Failover: when the relayed worker's link ends, the plugin's connection ends and it
  connects again, to the next linked worker; nothing is lost beyond what a worker
  restart loses.
- One push: a linked worker's own app and ntfy push nothing; the coordinator's push for
  all, from the merged `alerts`, `live`, and `notifications`.
- The helper starts on its own, with no shell barrier: it connects only after the
  worker trusted its pid and wrote `go` on its stdin. Every copy along the relay is a
  read-and-write loop (`relay.rs` `pump`), never `io::copy`, whose splice between a pipe
  and a socket held a frame back until more came, stalling the plugin's hello.
- A worker's newer link closes its older one at once (`Router::add`), and a channel
  number used again belongs to the newest stream alone (`Link::open_stream`).

## Validation

`python3 tests/coordinator_apps.py` (the coordinator's own app, a device, and a stand-in push service).
