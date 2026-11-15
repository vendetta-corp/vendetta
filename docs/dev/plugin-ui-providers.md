# Plugin UI: providers

What a person connects, and what the admin shares with people, as [plugin UI](plugin-ui.md).

## Slots

| Slot | Where | Context sent with a click |
|---|---|---|
| `connections` | Settings → Connections (both modes): each contribution's page (`on: {page}`) drawn inline by `order`, under "Yours" or "From the admin" by its `provider` node's `origin` | `{secret}` from a secret flow's `submit` |
| `new_project` | New project: a source per contribution; `on: {action}` lists it, the reply `{items: [{id, title, subtitle?, private?, updated_ms?, clone_url}], cursor?}` | `{query?, cursor?}` |
| `people` | The admin's People: a row per contribution for each person and "Your container projects"; `on: {page: PREFIX}` opens `PREFIX-NAME` (`PREFIX-_machines`), built on request | none |

## Elements

| Kind | Fields |
|---|---|
| `provider` | `name`, `description?`, `icon` (`{symbol}` or a PNG/SVG data URL `{image}`), `origin` (`own`, `admin`), `state {status, account?, detail?, flow?}`, `actions: [{id, on}]`, `items?`: a provider as Connections draws it ([app protocol](../app-protocol.md#providers)) |
| `toggle_row` | `title`, `detail?`, `status?`, `tone?`, `value` (the switch), `locked?`, `on?` (what flipping runs; no switch without it), `ask?`, `actions?: [{label, icon?, pressed?, aria?, on, ask?}]` (small buttons in the row) |

### Ask

`ask` (`button`, `toggle_row`, a row's action): `{title?, text, note?, cancel?,
choices: [{label, style?, on?}]}`, a dialog asked before acting: `text`, `note` in small
type, Cancel (`cancel`, default "Cancel"), and each choice, which runs its own `on`
(`ui_call` with `choice`, and `item` for an action's); one without `on` closes it. A
`toggle_row`'s call shows busy, and the page's next patch shows what changed.

## Who publishes what

The providers are on these slots. GitHub (`plugins/github`) contributes `github`
(`connections`, page `github`) and, while connected, `github-source` (`new_project`, "Copy
from GitHub"). On a person's worker, the worker publishes what the admin gives them as
plugin `muxscope` (`src/connections.rs`): a `connections` contribution and page per thing
given, built again every 2 s and published only when changed. The Claude proxy contributes
`shared-tools` (`people`) and builds `share-NAME`: a `header` with the picker's state,
search, and Reload (`ask`); a `section` per kind with a `toggle_row` per skill or server
and its Everyone action (`ask`); it calls `instance_share_item` and `instance_reload`.
`set_providers` keeps only a plugin's `git_host` and `inherit`.

## Security

A `connections` call may come from an agent: connecting is the person's to drive from
the CLI too. What the admin shares with people is the owner's alone: `ui_take` names the
`caller`, and the Claude proxy refuses one without `owner`. Messaging passes a device's
`secret`, `query`, and `cursor` as bounded text and keeps none of it.
