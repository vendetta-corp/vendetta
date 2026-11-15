# Plugin UI: providers

The providers' UI moves onto plugin UI slots. What stays in the core is the call
registry, the `git_host` declaration, and the people's settings (`inherit`).

## Worker

- `set_providers {providers: [{id, offers?, inherit?}]}` keeps only `id`, `offers`
  (`git_host {hosts}`; any other kind is refused) and `inherit`. No `name`, `icon`,
  `state`, `actions`, `items`. Publishes nothing for the apps.
- Gone: `providers {}`, `provider_call`, `provider_take`, `provider_reply`, the `providers`
  and `provider_call` events, topics `providers`/`provider_calls`, `features.providers`.
- `ui_call` takes `choice` with `item` or alone: `actions[item].ask.choices[choice].on`, or
  `ask.choices[choice].on` of the node itself. The worker checks every `ask.choices[].on`.
- The worker publishes UI itself as plugin `muxscope` (reserved: no supervised plugin of
  that name publishes): on a person's worker, a `connections` contribution and page per
  thing the admin gives (`claude-login`, `git-proxy`, `services`, `shared-tools`), rebuilt
  every 2 s and published only when changed (the `ui` event).
- `provider_summaries {}` (over the link) reads the person's own `connections` pages:
  each plugin's (not `muxscope`'s) `provider` nodes as `{id: CONTRIBUTION, name, icon,
  origin: "own", state: {status, account?}}`. The admin checks them as untrusted input. The
  link reads them again on the person's `ui` events.
- Admin methods for the Claude proxy's picker: `share_picker {name}` →
  the picker (today's `shared-tools` provider for that person or `_machines`).
  `instances` rows and `machines_shared` no longer carry the `shared-tools` provider.
- `muxscope providers list|connect|disconnect|cancel|items` read `ui_contributions` and
  `ui_page` and act with `ui_call` (context `secret`, `query`, `cursor`).

## Slots

| Slot | Where | Contribution `on` | Context |
|---|---|---|---|
| `connections` | Settings → Connections (Simple and Advanced) | `{page: ID}`: drawn inline, one after another by `order` | `{secret}` for a secret flow's submit |
| `new_project` | New project, a source per contribution | `{action: NAME}`: a list call | `{query?, cursor?}` |
| `people` | The admin's People: each person, and "Your container projects" | `{page: PREFIX}`: for person NAME the app opens `PREFIX-NAME` (`PREFIX-_machines` for your container projects), built on request | none |

Connections draws `own` pages under "Yours" and `admin` under "From the admin" (the
origin of the page's `provider` node), as today. Empty: "Nothing to connect here yet."

`new_project` call reply: `{items: [{id, title, subtitle?, private?, updated_ms?,
clone_url}], cursor?}`; the picked item's `clone_url` is cloned as today.

## Elements

`provider`: `{name, description?, icon: {symbol}|{image}, origin: "own"|"admin", state:
{status, account?, detail?, flow?}, actions: [{id, on}], items?}`, drawn as Connections
draws a provider today. `actions[].id`: `connect`, `disconnect`, `cancel`, `submit` (the
secret form's; sent with `context.secret`); unknown ids are skipped; labels and the
Disconnect confirmation are the app's, as today. `items` (read-only rows
`{id, title, subtitle?, status, detail?}`) open on their own screen, as today.
Apps check `flow` URLs (https, or loopback http) and icon images (PNG or SVG data URLs)
themselves now.

`toggle_row`: `{title, detail?, status?, tone?, value: bool, locked?: bool, on, ask?,
actions?: [{label, icon?, pressed?, on, ask?}]}`: a row with a switch showing `value`;
flipping it runs `on` (the plugin publishes the flip's arguments), after `ask` when
present. `locked` disables the switch. `actions` are small buttons in the row ("Everyone",
`pressed`). Busy while its call runs; the page's next patch shows the result.

`ask` (any node with `on`, any action): `{title, text, note?, cancel?, choices: [{label,
style?, on?}]}`: a dialog with `text`, `note` in small type, Cancel (`cancel`, default
"Cancel"), and each choice; a choice runs its `on` (`ui_call` with `choice`), one without
`on` just closes.

`button` also takes `ask`.

## Plugins

- `github`: `set_providers` with `id`, `git_host` (while connected), `inherit`;
  contributions `github` (`connections`, page `github`: root `provider` node `provider`)
  and, while connected, `github-source` (`new_project`, "Copy from GitHub", `{action:
  "list"}`). The diff plugin asks for pull requests with `plugin_call {plugin: "github",
  action: "pulls"}`.
- `claude-proxy`: contribution `shared-tools` (`people`, "Skills and MCP servers",
  `{page: "share"}`), on-demand prefix `share-`; page `share-NAME`: `header` (title, the
  picker's status as subtitle, search; trailing Reload with `ask` when offered),
  `sections` by kind with a `toggle_row` per item (`search` its title), Everyone as a row
  action with `ask`. Rebuilt on `people` events and after each call. Toggling calls
  `instance_share_item`, Reload `instance_reload`; the notice says what reloaded.

## Messaging

`ui_action` passes `context.topic` (checked), `secret`, `query`, `cursor` (bounded text),
and `choice`; `ui_action_result` adds `items` and `cursor` when the plugin answers them.
The `providers` request, event, and 2 s reread go.
