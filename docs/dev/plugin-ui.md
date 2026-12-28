# Plugin UI

Plugins put buttons and pages into the apps as data. No plugin code, HTML, or script reaches a device.

- Every kind must be drawable by the web, iOS, and the chooser: layouts are rows,
  columns, and pages; colours are tones; motion is optional.
- The public reference is `website/docs/src/content/docs/building/plugin-ui.md`: update it
  with any slot, kind, or field change.
- More: [what a click does](plugin-ui-on.md), [client state and data flow](plugin-ui-flow.md),
  [iOS, web, and the chooser](plugin-ui-clients.md), [providers](plugin-ui-providers.md),
  [diffs](plugin-ui-diffs.md), [the dashboard](plugin-ui-dashboard.md),
  [figures](plugin-ui-resources.md#figure-elements).

## Slots

The public reference lists the slots and a contribution's fields; [providers](plugin-ui-providers.md)
has `connections`, `new_project`, and `people`. Beyond it:

- Without a `home` page the desktop's main area is the chat list.
- With `status`, `badge` is left out of the total.
- `key`: the worker assigns `letter` (`src/plugins/page_letters.rs`), never one the web binds
  (`ui_page_keys`).

## Pages

`{version: 1, title, root, nodes: {KEY: node}}`. The public reference has the fields any node may
set, the layouts, and the elements. Beyond it:

- `grid`: `row` cells are tiles (one column: a ruled list); nothing when no cell passes.
- `section`: nothing when no child draws, unless it has a `subtitle`.
- `lane`: `footer` keys are not counted.

### Elements

- `header`: narrow, `subtitle` is left out over `lanes` alone.
- `row`: `put_away?` ([flow](plugin-ui-flow.md)).
- `agent`: an action's `aria` may use `{title}`.
- `filter_bar`: an app without `toggle` facets draws chips.
- `spans`: a time also takes `all_day?` and `zone?`.
- `ask`: [providers](plugin-ui-providers.md#ask).
- **`page_preview`** draws the page at 390 px (`ui::PREVIEW_WIDTH`), scaled to the box and
  inert: no send, save, input, or scroll. Off-screen ones are not loaded; far ones are released.
- **Row `actions`** act without opening the row. One the app can't follow is left out; the others
  keep their index (`item`).
- **`agent`**: messaging turns the plugin's overview entry into an `OverviewAgent`.
- **`team`**: `agent` nodes of direct members (each may have its own `team`), drawn as a
  collapsed indented tree with a disclosure counting members and how many work. Team nodes
  are not layout children but pass the filter like any node; the disclosure shows only
  while one passes (`ui::visible`'s `trees`). A node may sit in several trees.

## Security

- The public reference's "Who may do what" holds.
- Only the owning plugin answers a call; messaging checks and bounds its context (`topic` is
  this person's chat; `secret`, `query`, `cursor`, `fields`).

## Validation

Web: the page's test in `web/`; chooser: `cargo nextest run -p vendetta-tui page`; iOS:
`ios/scripts/kit-test.sh`; the kit's model: `cargo nextest run -p vendetta-kit ui::`; the worker's
side: `tests/plugin_ui.py`.
