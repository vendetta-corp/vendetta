# Plugin UI: settings

Settings pages: what the `settings` slot ([Plugin UI](plugin-ui.md#slots)) opens.

## The slot

A `settings` contribution is `{id, slot: "settings", label, icon, badge?, order?, modes?,
on: {page}}`: a row in the app's Settings (icon, label, and `badge`, the count of what
waits for the owner there) that opens its page. iOS and the web list them after the app's
own entries, by `order`; the chooser lists them on its own Settings page.

## A settings page

A document: no `lanes`, `filter_bar`, or `agent`. Its root is a `stack` of a `header`
(`title`; `subtitle` one line of state) and `section`s, each holding:

- `toggle_row`, a setting. With `on`, a switch showing `value`; `locked: true` draws it
  disabled, `status` saying why ("in config"). `ask` is asked before flipping,
  `confirm_off` before flipping off. Without `on`, a plain row: `title`, `detail`,
  `status` in its `tone`. `spans` (a `row`'s inline parts) follow `status` on its line,
  such as a grant's end, `{time, style: run}`. Its `actions` are buttons in the row
  (Revoke, Remove), each with its `ask`.
- `button`, an action of the section (Confirm), with its `ask`.
- `text` (`caption`: a section's note), `notice`, and `empty` (a section with nothing).
- `list` of `row`s: read-only lines, such as an activity log, with `{time, style: age}`
  spans.

Clicks are `{action}` with the args the page published, or `{page}`; no context. A switch
shows busy until its call answers and the page's next patch shows the change; a reply's
`notice` is shown, and an error as the call's. A page is the same on every device and
changes only when what it shows does: times are spans the app words, never text the
worker rewords each minute.

## In the chooser

The overview's last tab, Settings, is the chooser's own page: a row per contribution, its
badge beside it, opening its page; its tab's badge is their sum. A `toggle_row` is a line
with its status and spans, its actions as `[Label]`, and its switch (`● On`, `○ Off`, `…`
while its call is on its way), its detail beneath. Enter flips a switch (a locked one says
why), runs a plain row's one action, or opens the actions menu for several; `ask` and
`confirm_off` open a dialog whose choices go by number or Enter, Esc cancelling
(`apps/tui/src/plugin_page/controls.rs`).

## The worker's settings pages

The worker publishes them as plugin `vendetta` ([Secrets](plugin-ui-secrets.md) is the
first) and answers them itself:

- Reading one (`ui_page`, patches too) takes the check its data's methods take: a caller
  they refuse gets their `owner_only`.
- An action runs as the caller, found from the connection's peer as the methods find it,
  with the methods' own checks. A supervised plugin is never let through as the owner, so
  a plugin an agent adds to config can't press a switch.
- Building one never calls a plugin: it reads what the worker holds, rebuilt in a
  watched loop, so `ui_page` and `ui_call` never wait on a provider.
