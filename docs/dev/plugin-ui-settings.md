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

## Where a value comes from

A `toggle_row` bound to a config key carries `source` (app-wire `SettingSource`): `default`
(no layer sets it), `coordinator` (the coordinator's shared layer, `shared.toml`), or `here`
(this worker's config.toml). The row shows it after `status`: "From coordinator", "Set
here"; `default` shows nothing. An app that does not know a value shows nothing. Marked:
the Plugins and Workflows pages' switches (`enabled`), the Secrets page's "Approve from"
rows (`plugins.NAME.secret_approvals`, marked through `vendetta_secrets::page::mark_with`),
and `claude.login`.

On a joined worker its `actions` gain, beside the row's own:

- **Override here**, icon `pin`, `{action: "override_here", args: {key}}`, on a `coordinator` value:
  copies it into config.toml, so this worker keeps it whatever the coordinator shares.
- **Reset to shared**, icon `undo`, `{action: "reset_to_shared", args: {key}}`, on a `here` value the
  shared layer also has: removes this worker's own, so the shared value applies.

`key` is the dotted config key (`plugins.ntfy.enabled`). They are ordinary row actions:
an app draws them as it draws any. Neither starts or stops a plugin: when moving a
plugin's key makes or removes its table in config.toml, `enabled` is written with the state
it had (`keeping_plugins`). So Override here on a preference of a plugin that is off only
because the shared layer gives its table without `enabled` writes `enabled = false` here,
which then wins over a later shared `enabled = true`; its `enabled` row shows "Set here".

Flipping the switch on a worker writes that worker's config.toml whatever the source: a
shared value becomes this worker's own (`here`). Workers never change the shared layer.
On the coordinator's own Settings (an app paired with the coordinator, relayed as
`coordinator-app`), a flip of a plugin's or workflow's switch writes coordinator.toml's
untargeted `[[shared]]` entry and reaches every worker: the coordinator's relay reads the
switch's key from its app's own `ui_call` (`expected_flip`), the relay worker answers
`{shared_set: {key, value}}` without applying it, and the relay applies the key it read,
with a boolean, only when the answer is for that key (`apply_flip`). Override here and
Reset to shared are refused there (`shared_only`). Its rows show the relay worker's
values and sources.

## In the chooser

The overview's last tab, Settings, is the chooser's own page listing the contributions;
how it draws them and their controls: [Chooser: secrets and Settings](chooser-secrets.md).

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

Plugins (`plugins`, advanced mode, `src/plugins/install/page.rs`): installed plugins with
an on/off switch (its `ask` lists what the plugin asks for before it turns on), Update, and
Remove; what waits for the owner (fetching, then Install or Update with what it asks for,
new lines marked, pinned to the commit shown); and the public index's plugins with Review.
Install from a repository is a button whose ask takes the source. Plugins the config turns
on that this worker lacks (`want:NAME`): fetching, Waiting for you with Install, installing,
or failed with Retry. On a joined worker, "For all your workers" (`fleet:ID`): each fleet
install not yet everywhere, its targets and what each will do, and while unconfirmed its
Install for every worker, which only the coordinator's own app records; its status, and the
refusal anywhere else, is "Confirm it in the app paired with your coordinator." The apps' mocks serve the page the
Rust builds (`web/mock/fixtures/plugins-page.json` and iOS's `MockPluginsPage.swift`,
`UPDATE_FIXTURES=1`): `web/src/ui/plugins-settings.test.tsx`, VendettaTests'
`testThePluginsPageDrawsFleetInstallsWaitsAndSources`, `ios/scripts/isim-plugins.sh`, and the
chooser's `the_plugins_page_draws_fleet_installs_waits_and_sources`.

Workflows (`workflows`, advanced mode, `workflows::page`): what waits for the owner
first, a section per review with its whole text (or an update's changes) in `mono` text
and Install (asking which projects) or Update pinned to the commit shown; then each
installed workflow, a collapsed section with its on/off row (Scope, Update, Remove) and a
row per role with the workflow's text and Edit, the owner's own text in a `multiline`
field; what applies by project and role; and the index's `workflows`. The web mock serves
the page the Rust builds (`web/mock/fixtures/workflows-page.json`, `UPDATE_FIXTURES=1`).
