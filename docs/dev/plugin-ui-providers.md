# Plugin UI: providers

What a person connects, and what the admin shares with people, as [plugin UI](plugin-ui.md).

## Slots

| Slot | Where | Context sent with a click |
|---|---|---|
| `connections` | Settings → Connections (both modes): each contribution's page (`on: {page}`) drawn inline by `order`, under "Yours" or "From the admin" by its `provider` node's `origin` | `{secret}` from a secret flow's `submit` |
| `new_project` | New project: a source per contribution; `on: {action}` lists it, the reply `{items: [{id, title, subtitle?, private?, updated_ms?, clone_url}], cursor?}` | `{query?, cursor?}` |
| `people` | The admin's People: for each person and "Your sandbox projects", each contribution's page `PREFIX-NAME` (`PREFIX-_sandboxes`) of `on: {page: PREFIX}`, built on request: drawn in the person's card with `inline: true` (nothing when the page has no children), else a row (icon, label) opening it | none |

## Elements

| Kind | Fields |
|---|---|
| `provider` | `name`, `description?`, `icon` (`{symbol}` or a PNG/SVG data URL `{image}`), `origin` (`own`, `admin`), `state {status, account?, detail?, flow?}`, `actions: [{id, on}]`, `items?`: a provider as Connections draws it ([app protocol](../app-protocol.md#providers)) |
| `toggle_row` | `title`, `detail?`, `status?`, `tone?`, `value` (the switch), `locked?`, `busy?` (a spinner, the switch disabled: the plugin is still applying it), `on?` (what flipping runs; no switch without it), `ask?`, `confirm_off?` (a sentence asked before flipping it off: "Turn off TITLE?", Cancel, Turn off), `source?` (`default`, `coordinator`, or `here`: where a setting's value comes from, [Plugin UI: settings](plugin-ui-settings.md#where-a-value-comes-from)), `actions?: [{label, icon?, pressed?, aria?, on, ask?}]` (small buttons in the row) |

### Ask

`ask` (`button`, `toggle_row`, a row's action): `{title?, text, note?, cancel?,
choices: [{label, style?, on?}]}`, a dialog asked before acting: `text`, `note` in small
type, Cancel (`cancel`, default "Cancel"), and each choice, which runs its own `on`
(`ui_call` with `choice`, and `item` for an action's); one without `on` closes it. `fields:
[{id, label, placeholder?, value?}]` (up to 4, ids lowercase words) are one-line text fields
above the choices, starting with `value` (one line, at most 2,000 characters);
`{id, label, kind: "multiline", value?, placeholder?}` is a text area keeping newlines,
`value` at most 16,384 characters; `{id, label, kind: "toggle", value?}` is a switch, off
unless `value`. A choice sends what was typed, and each switch's `"true"` or `"false"`, as
`context.fields {ID: text}`: one line of at most 2,000 characters, a multiline field's at most
16,384 with its newlines and tabs. The worker checks prefills (a node's 16 KiB leaves out
multiline ones) and both, by the kinds the ask declares, the rest of the context 4 KiB;
messaging checks what a device sends the same way (the Apps page's Add source, with its
review switch). An app that meets a field kind it does not know shows the ask's words and
Cancel alone ("Update the app to answer this."), so no choice sends what it could not show;
a new kind needs no version. A `toggle_row`'s call shows busy, and the page's next patch
shows what changed.

## Who publishes what

The providers are on these slots. GitHub (`plugins/github`) contributes `github`
(`connections`, page `github`) and, while connected, `github-source` (`new_project`, "Copy
from GitHub"). On a person's worker, the worker publishes what the admin gives them as
plugin `vendetta` (`people::connections`): a `connections` contribution and page per thing
given, built again every 2 s and published only when changed.
`set_providers` keeps only a plugin's `git_host` and `inherit`.

## The worker's People switches

On the admin's worker, plugin `vendetta` contributes `given` (`people`, "Takes from you",
`inline: true`, `{page: "people"}`) and builds `people-NAME` on request (empty for
`_sandboxes`): a `stack` of a `text` caption "Takes from you", a `toggle_row` per capability
(`claude-login`, `git-proxy`, `services`, `master`: name, the description as `detail`, a
note such as "Pending update" or "Not set up on your side" as `status`, `busy` while an
update job for that person runs, `confirm_off` for the Master), and a `text` caption per
provider of their own ("GitHub: connected as octocat"). Flipping runs `share {capability,
on}`: the worker starts `instance update NAME --claude-login|--git|--services|--master`
in a job titled with what it switches ("Turning Claude on for Ana"), and answers at once; the page shows the rest. The worker answers
`ui_call`s on its own nodes itself, the owner's alone. `instances` carries no `providers`.

## Security

A `connections` call may come from an agent: connecting is the person's to drive from
the CLI too. What the admin shares with people is the owner's alone: `ui_take` names the
`caller`, and the Claude proxy refuses one without `owner`. Messaging passes a device's
`secret`, `query`, and `cursor` as bounded text and keeps none of it.
