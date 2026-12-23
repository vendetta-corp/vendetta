# Plugin UI: providers

What a person connects, as [plugin UI](plugin-ui.md).

## Slots

| Slot | Where | Click context |
|---|---|---|
| `connections` | `vendetta providers`: each page's (`on: {page}`) `provider` node | `{secret}` from a secret flow's `submit` |
| `new_project` | `vendetta providers items`, a source each; `on: {action}` replies `{items: [{id, title, subtitle?, private?, updated_ms?, clone_url}], cursor?}` | `{query?, cursor?}` |
| `people` | Per person (and `_sandboxes`), page `PREFIX-NAME` of `on: {page: PREFIX}`, built on request; no command or app shows it | none |

## Elements

| Kind | Fields |
|---|---|
| `provider` | `name`, `description?`, `icon` (`{symbol}` or a PNG/SVG data URL `{image}`), `origin` (`own`, `admin`), `state {status, account?, detail?, flow?}`, `actions: [{id, on}]`, `items?` ([app protocol](../app-protocol.md#providers)) |
| `toggle_row` | `title`, `detail?`, `status?`, `tone?`, `value`, `locked?` (disabled, `status` says why), `busy?` (spinner, disabled), `on?` (no switch without it), `ask?`, `confirm_off?`, `source?` (`default` \| `coordinator` \| `here`), `spans?` (after `status`), `actions?: [{label, icon?, pressed?, aria?, on, ask?}]` |

### Ask

`ask` (on a `button`, `toggle_row`, or row action): `{title?, text, note?, cancel?,
choices: [{label, style?, on?}], fields?}`. Each choice runs its own `on` (`ui_call` with
`choice`, and `item` for an action); one without `on` closes.

- `fields` (≤ 4, lowercase-word ids): `{id, label, placeholder?, value?}` one line ≤ 2,000
  chars; `kind: "multiline"` keeps newlines, ≤ 16,384; `kind: "toggle"` a switch sent as
  `"true"`/`"false"`. Sent as `context.fields {ID: text}`.
- The worker checks prefills (a node's 16 KiB excludes multiline ones) and answers by the
  kinds the ask declares, the rest of the context ≤ 4 KiB; messaging checks a device's
  send the same way.
- An app meeting an unknown field kind shows only the words and Cancel ("Update the app
  to answer this."), so no choice sends what it couldn't show. New kinds need no version.

## Who publishes what

- GitHub (`plugins/github`): `github` (`connections`) and, while connected, `github-source`
  (`new_project`).
- `set_providers` keeps only a plugin's `git_host` and `inherit`.

## Security

- A `connections` call may come from an agent: connecting is the person's to drive, CLI
  included.
- Messaging passes a device's `secret`, `query`, and `cursor` as bounded text and keeps
  none of it.
