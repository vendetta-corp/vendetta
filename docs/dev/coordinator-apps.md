# Coordinator: apps, relay, ntfy, webhooks, and pushes

Also the devices workers share with it, and the apps' fallback when it is down. Read
`coordinator.md` first. Contracts: docs/protocol.md, "Coordinator", and docs/app-protocol.md,
"Workers"; the apps' side is `apps.md`.

## Behavior to preserve

The owner's rules: change only when asked.

- When the coordinator is down, apps reach the workers directly with the same token (the
  `workers` list). An empty `workers`, as after a restart, never clears the list an app knows.
- The coordinator's app, ntfy, and webhooks are the shipped plugins, never reimplemented; the
  app is relayed. A webhook's `trigger_schedule` runs each schedule on its target, as any worker's
  does; a hook's secret is `env` or `command`, since `secret_config` reads the relay worker's config.
- One push per alert: while a worker is linked, the coordinator's plugins push for the whole
  fleet and the worker's own app and ntfy push nothing (no Live Activity either).
- Apps get no address where nothing serves (`client::app_answers`); one it can't judge stays.
- The coordinator runs no tailscale plugin; the worker on the same host serves its ports while
  `[plugins.tailscale] coordinator` is set.
- A chat names a worker only by the name `list_workers` gave, never its id.

## The web page's policy

`web/policy.txt`: `page_policy` puts the coordinator's workers' origins where it says `{workers}`,
and nothing else, so a page from the coordinator reaches them while it is down. The dev server
takes `?policy=ORIGIN,…`.

## ntfy and webhooks

Answered by the coordinator (`coordinator::served`), the calls they make alone.

- What a worker does for them is asked on a channel with the plugin's rights
  (`plugins::Channel`), never the owner's, and carries no secret references.
- A worker keeps its alerts for the coordinator's ntfy while that is away, and remembers which were
  sent (`Hub::sent`): an alert is lost only when its worker restarts or it expires.
- With updated workers and a coordinator of the version before, its ntfy sends only the alerts of
  the worker it is relayed to.
- A made host's alerts last a minute, and six are sent in one (`joined::Pushed`).
- A run given to a worker is never given again; `coordinator_unreachable` is said only of one that
  was given to none, and the hook waits then.

## Relay

All control connections of the coordinator's app go over link channels to one linked
worker (the Master's first) and are served there, in the worker's process, as plugin
`coordinator-NAME` (`src/worker/relay.rs`), which sees the fleet. Rules:

- A relayed connection has the plugin's rights, never the owner's. The owner gate and pairing
  decide what a device may do, as on a worker.
- The coordinator's app serves the fleet's Master as though its config had `[master.start]`;
  starting it is the relay worker's `master_start` to allow.
- Every key and prompt a relayed plugin has names its worker (`computers`), the relay worker's too:
  compare them whole.
- Secrets: the relay hello carries the `{ secret }` references of `coordinator.toml`, names only,
  never values. The relay worker reads them as its own, for `coordinator-NAME` alone. The
  coordinator never reads a vault.
- No app shows or changes `config.toml` or the shared layer: `[[shared]]` is edited in
  `coordinator.toml`, and a fleet install is confirmed from a terminal (`plugin-install.md`).
- No loops: a relayed channel sees the fleet; the coordinator's routing channels see only the
  worker's own and never relay.
- Failover: a link that drops, flaps or hangs never ends a plugin (`Kept`); its connections move
  together to the next linked worker, and stay there while one is open.
- Badge: one read state. A linked worker's app writes read markers by `fleet_key` (a deleted
  chat's at its last message) and sends them whole on its link (`reads`); the coordinator merges
  them and its app reads its chats up to them. Format: `vendetta_protocol_rt::app_reads`.
- Deletes: the relay worker registers a relayed plugin's service only as `coordinator-app` with
  `bound_topics`, and refuses any other. Only that router acts on deletions tagged with it. A
  worker that deletes its own conversations (any path through `deletion::carry_out`) tells the
  coordinator (`fleet_chats_deleted`; `deleted-untold.json` until answered), which keeps them
  (`deleted-chats.json`) until the worker its app is on deleted their chats. One whose worker does
  not answer waits; one that runs again in a process the deletion never knew keeps its chats and
  marks. Every other app finds out by itself: of a chat no listing has, its router asks the
  chat's worker (`list_history`'s `deleted`, one question per worker, and again right before the chat goes), and of
  a removed worker the coordinator answers. One that left is only away.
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
