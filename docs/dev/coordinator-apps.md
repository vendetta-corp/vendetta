# Coordinator: apps, relay, and pushes

The coordinator's own app and ntfy plugins, relayed through a linked worker, the devices and
pushes they share with workers, and the apps' fallback when the coordinator is down. Read
`coordinator.md` first. Contracts: docs/protocol.md, "Coordinator", and docs/app-protocol.md,
"Workers"; the apps' side is `apps.md`.

## Behavior to preserve

These rules are the owner's: change them only when asked.

- When the coordinator is down, apps reach the workers directly with the same token (the
  `workers` list). An empty `workers` never clears the list an app knows: a just-restarted
  coordinator may name none.
- The coordinator's app, ntfy, and webhooks are the shipped plugins, relayed, never
  reimplemented. A webhook's `trigger_schedule` runs each schedule on its target, as any worker's
  does; a hook's secret is `env` or `command`, since `secret_config` reads the relay worker's config.
- One push per alert: while a worker is linked, the coordinator's plugins push for the whole
  fleet and the worker's own app and ntfy push nothing (no Live Activity either).
- The coordinator runs no tailscale plugin; the worker on the same host serves its ports while
  `[plugins.tailscale] coordinator` is set.
- A chat names a worker only by the name `list_workers` gave, never its id.

## The web page's policy

`web/policy.txt`: `page_policy` puts the coordinator's workers' origins where it says `{workers}`,
and nothing else, so a page from the coordinator reaches them while it is down. The dev server
takes `?policy=ORIGIN,…`.

## Relay

Each control connection of the coordinator's app and ntfy goes over a link channel to one linked
worker (the Master's first) and is served there, in the worker's process, as plugin
`coordinator-NAME` (`src/worker/relay.rs`), which sees the fleet. Rules:

- A relayed connection has the plugin's rights, never the owner's. The owner gate and pairing
  decide what a device may do, as on a worker.
- The coordinator's app serves the fleet's Master as though its config had `[master.start]`;
  starting it is the relay worker's `master_start` to allow. Only chats the relay worker lists as
  its own take its name.
- Secrets: the relay hello carries the `{ secret }` references of `coordinator.toml`, names only,
  never values. The relay worker reads them as its own, for `coordinator-NAME` alone. The
  coordinator never reads a vault.
- Shared settings: the relay reads the key a `ui_call` flips (`expected_flip`). The relay worker
  answers `{shared_set: {key, value}}` and applies nothing; the relay writes the key it read to
  the untargeted `[[shared]]` only when the answer is for that key. A worker approves; it never
  names the key.
- Fleet installs: the relay reads the entry from its app's `ui_call` alone (`expected_install`).
  The relay worker checks `require_admin` and `require_owner_decision`, answers
  `{install_confirm: args}`, and installs nothing; the relay records it only when the answer names
  the entry as `installs.json` holds it, then pins `source` and `commit` in `[[shared]]`. On a
  worker's own app, Install is refused with "Confirm it in the app paired with your coordinator."
- No loops: a relayed channel sees the fleet; the coordinator's routing channels see only the
  worker's own and never relay.
- Failover: when the relay worker's link ends, the plugin reconnects to the next linked worker.
- Badge: one read state. A linked worker's app writes read markers by `fleet_key` (a deleted
  chat's at its last message) and sends them whole on its link (`reads`); the coordinator merges
  them and its app reads its chats up to them. Format: `vendetta_protocol_rt::app_reads`.
- Deletes: the relay worker registers a relayed plugin's service only as `coordinator-app` with
  `bound_topics`, and refuses any other. Only that router acts on deletions tagged with it. A
  worker that deletes its own conversations (any path through `deletion::carry_out`) tells the
  coordinator (`fleet_chats_deleted`; `deleted-untold.json` until answered), which keeps them
  (`deleted-chats.json`) until the worker its app is on deleted their chats. One whose worker does
  not answer waits; one that runs again in a process the deletion never knew keeps its chats and
  marks. A chat bound by its worker's own key and one by the wrapped key are the same.
- A worker's newer link closes its older one at once; a reused channel number belongs to the
  newest stream alone.

## Devices

- Adopt: a linked worker tells its paired devices and web push key at link and on change; the
  coordinator adopts every linked worker's. Its app waits up to 10 s at first start for the Master's
  worker's, and takes that worker's web push key while no browser subscribed to its own.
- Web push keys: a subscription names the key it was made with; an app pushes only to its own
  key's subscriptions. A linked worker's otherwise quiet app still pushes to its own key's
  subscriptions when the coordinator's app holds another key. APNs needs no key: the coordinator
  pushes to every iPhone.
- Only the owner's own workers take part: a host a worker made is sent no devices, only the
  revoked list, none are adopted from it, and the registry keeps no `app_url` for it.
- Never drop: devices are merged both ways, never replaced; of a device both hold, the one seen
  later wins (ties: the worker's on the coordinator, the worker's own on the worker). Registering
  a push token, web push subscription, or Live Activity counts as seen.
- Only `coordinator revoke` removes a device: it adds the digest to the revoked list and drops the
  device in one step under the app's device lock. Every `devices` line carries the revoked list.
- One holder per token: an APNs token, push-to-start token, or web push endpoint is one
  install's. Every merge (`app_devices::merged`) and registry read (`Devices::one_holder_each`)
  leaves each with the device seen last, so it is pushed to once.

## Validation

Integration tests here run at Deploy, not in the gate; run one by hand when you change it (`tests/map.toml`).
