# Coordinator: apps, calls, ntfy, webhooks, and pushes

Read `coordinator.md` first. Contracts: docs/protocol.md
("Coordinator"), docs/app-protocol.md ("Workers"); the apps' side: `apps.md`.

## Behavior to preserve

- When the coordinator is down, the owner can choose a worker in an app, which takes the same
  token (the `workers` list); no app moves by itself. An empty `workers`, as after a restart, never clears the list an app knows.
- A coordinator that stops ends its plugins before its links, and one that started says nothing of reach while a worker is `awaited`: apps never show a computer away because the coordinator restarts.
- The coordinator's app, ntfy, and webhooks are the shipped plugins, never reimplemented: the
  coordinator answers their calls. A webhook's `trigger_schedule` runs each schedule on its target; a hook's secret is `env` or `command`, since `secret_config` reads the config of the worker that answers the rest.
- One push per alert: while a worker is linked, the coordinator's plugins push for the whole
  fleet and the worker's own app and ntfy push nothing (no Live Activity either).
- Apps get no address where nothing serves (`client::app_answers`); one it can't judge stays.
- The coordinator runs no tailscale plugin; the worker on the same host serves its ports while
  `[plugins.tailscale] coordinator` is set.
- A worker's own app shows that worker's own (`Control::own_alone`). Others' chats kept there
  (known by the router's `worker:` keys, never saved) are hidden, never ended, deleted or counted.
- A chat names a worker only by the name `list_workers` gave, never its id.

## The web page's policy

`web/policy.txt`: `page_policy` puts the coordinator's workers' origins where it says `{workers}`,
and nothing else, so a page from the coordinator reaches them while it is down.

## ntfy and webhooks

Answered by the coordinator (`coordinator::served`), the calls they make alone.

- What a worker does for them is asked on a channel with the plugin's rights
  (`plugins::Channel`), never the owner's, and carries no secret references.
- A worker keeps its alerts for the coordinator's ntfy while that is away, and remembers which were
  sent (`Hub::sent`): an alert is lost only when its worker restarts or it expires.
- A made host's alerts last a minute, and six are sent in one (`joined::Pushed`).
- A run given to a worker is never given again; `coordinator_unreachable` is said only of one that
  was given to none, and the hook waits then.

## Calls

The coordinator serves its app's control connections (`coordinator::app`), each call in one of
three ways:

- **Lists** come from the copies each worker tells (`coordinator::joined`), and no worker is asked. A
  worker that is off has no rows, but its projects, harnesses and last-known plugin offers; a linked one whose rows are missing, or one
  `awaited`, makes the list `partial` or `incomplete`, so no chat is taken for gone and what is sent waits.
  Harnesses one has not told make `harnesses` and `list_agents` `partial`.
- **What a worker has** (an agent by its handle or key, a prompt, an alert, a picture, a harness's logo, notes between
  people, what `at` names, and any plugin's pages, buttons, and services) is one whole call on the
  computer that runs it. `vendetta_base::link::offers` holds the order for `once` and `every` plugins;
  stateful calls stay on the computer that started them (`session_key`), and `fill` methods merge
  across computers. A chat's own `ui_call` goes to that chat's computer when the plugin runs there.
  Pages from a non-default computer, and same-plugin links in them, are marked `w-<worker_id>-<page>`
  so later calls stay there statelessly; `Event::Ui` passes from every owner computer for `every`
  plugins. While its computer is off, the item stays visible and its calls fail, both saying
  `"<Name> runs on WORKER, which is off"`.
- **The rest** (teams, order, pins, schedules, `create_agent`, `delete_agent`, people, the vault, the
  services the app declares) goes over a channel to one linked worker, the Master's first ("the rest's
  worker"), which serves it in its own process as plugin `coordinator-NAME` (`src/worker/relay.rs`), seeing
  the fleet.

Rules:

- Each has the plugin's rights on the worker, never the owner's. The owner gate and pairing
  decide what a device may do, as on a worker. The coordinator decides no right itself.
- An event goes to the app once the list it is about is here. Changes in the agents of people who share
  with a worker go to the app alone, never to the other workers.
- A worker older than the coordinator (`WORKERS_PROTOCOL`) is asked nothing and shown as needing the
  update.
- The coordinator's app serves the fleet's Master as though its config had `[master.start]`;
  starting it is the rest's worker's `master_start` to allow.
- Every key and prompt the app has names its worker (`computers`), the rest's worker's too:
  compare them whole.
- Secrets: the rest's hello carries the `{ secret }` references of the coordinator's own eight
  plugins in `coordinator.toml`, names only, never values (tables handed on to the coordinator's
  computer's worker are read by that worker alone). The rest's worker reads them as its own, for
  `coordinator-NAME` alone. The coordinator never reads a vault.
- A plugin of the coordinator's whose `secret_approvals = false` is taken away shows cards again only
  once the owner confirmed it on the rest's worker (`approvals.rs`); that worker being away, or a file
  that can't be read, leaves it off.
- No app shows or changes `config.toml` or the shared layer: `[[shared]]` is edited in
  `coordinator.toml`, and a fleet install is confirmed from a terminal (`plugin-install.md`).
- Failover: a link that drops, flaps or hangs never ends the app (`Kept`). Its connections that use
  the rest move together to the next linked worker, and back to the Master's once it is linked again and
  no request, taken service call or voice call is under way (`plugins::UnderWay`): nothing is cut off or
  sent twice. It answers a hello first, and each try soon after another waits longer (`plugins::Tried`), so
  the app never goes back and forth. With none linked only the rest fails; the app connects anew once one links.
- Badge: one read state. A linked worker's app writes read markers by `fleet_key` (a deleted
  chat's at its last message) and sends them whole on its link (`reads`); the coordinator merges
  them and its app reads its chats up to them.
- Deletes: the rest's worker registers the app's service only as `coordinator-app` with
  `bound_topics`, and refuses any other. Only that router acts on deletions tagged with it. A
  worker that deletes its own conversations (any path through `deletion::carry_out`) tells the
  coordinator (`fleet_chats_deleted`; `deleted-untold.json` until answered), which keeps them
  (`deleted-chats.json`) until the worker its app is on deleted their chats. One whose worker does
  not answer waits; one that runs again in a process the deletion never knew keeps its chats and
  marks. Telegram and Discord find out themselves: of a chat no listing has, the router asks the
  chat's worker (`list_history`'s `deleted`, again right before the chat goes), and of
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
