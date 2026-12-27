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

`{version: 1, title, root, nodes: {KEY: node}}`. Layouts have `children` (keys). Any node may set `label` (accessible name), `show: wide|narrow`,
`facets`, `search`, `only {FACET: [values]}`, `required`.

### Layouts

| Kind | Fields | Draws |
|---|---|---|
| `stack` | `axis` (`column`, `row`), `style` (`strip` footer bar; `media`: first child a `page_preview` beside the rest, above it when narrow) | children in order |
| `lanes` | `open`, `animate: "move"` | lanes side by side; narrow, one at a time under tabs |
| `lane` | `id`, `title`, `tab_title?`, `tab_count?` (`false`: none while empty), `state` (`question`, `running`, `idle`, `exited`), `tone?`, `count` (`visible`, `none`), `empty`, `footer?` (keys, not counted) | titled column |
| `list` | `title?`, `empty?`, `style?` (`notices`) | rows; nothing when empty without `empty` |
| `grid` | `min_width` (chars) | cells; `row` cells are tiles (one column: a ruled list); nothing when no cell passes |
| `sections` / `section` | `title`, `style?` (`card`), `provider?` (harness icon), `collapsed?`, `subtitle?`, `tone?`, `trailing?` (compact `meter` keys) | nothing when no child draws, unless it has a `subtitle`; `collapsed` opens per device |
| `tabs` / `tab` | `title` | one shown |

### Elements

| Kind | Fields |
|---|---|
| `header` | `title`, `subtitle` (narrow: not over `lanes`), `search: true`, `search_label?`, `trailing` (keys); narrow, a Filter button opens a `filter_bar` of menus alone in a sheet |
| `button` | `label`, `icon`, `style` (`primary`, `secondary`, or `ghost`: its `icon` alone), `on`, `confirm?`, `ask?` |
| `row` | `kicker?`, `icon?`, `title?`, `spans?`, `text?` (≤ 2 lines), `project?`, `tone?`, `on?`, `actions?: [{label, icon?, on, aria?}]`, `media?` (a `page_preview` key, drawn on the tile; not a child), `put_away?` ([flow](plugin-ui-flow.md)) |
| `agent` | `agent`, `answers?`, `actions?` (`aria` may use `{title}`), `team?: [keys]` |
| `provider`, `toggle_row` | [providers](plugin-ui-providers.md) |
| `text`, `badge`, `empty`, `notice`, `meter`, `sparkline`, `table`, `usage`, `page_preview`, `filter_bar` | as the public reference has them; an app without `toggle` facets draws chips |

- `spans`: `{text, tone?, mono?, faint?}` or `{time: MS, style: run|due|age, all_day?, zone?}`,
  worded and kept current by the app.
- `ask`: [providers](plugin-ui-providers.md#ask).
- **`page_preview`** draws the page at 390 px (`ui::PREVIEW_WIDTH`), scaled to the box and
  inert: no send, save, input, or scroll. Off-screen ones are not loaded; far ones are released.
- **Row `actions`** act without opening the row. One the app can't follow is left out; the others
  keep their index (`item`).
- **`agent`** is the app's own card: messaging turns the plugin's overview entry into an
  `OverviewAgent`; the app adds its state, answers (with `answers`) and controls. The
  plugin's `actions` are extras; it can't answer, stop, or resume.
- **`team`**: `agent` nodes of direct members (each may have its own `team`), drawn as a
  collapsed indented tree with a disclosure counting members and how many work. Team nodes
  are not layout children but pass the filter like any node; the disclosure shows only
  while one passes (`ui::visible`'s `trees`). A node may sit in several trees.

## Security

- Text is plain, never Markdown or markup; icons are symbols. Agent text is untrusted.
- Only supervised plugins publish; the worker bounds and checks every page.
- Any of this person's callers may act, agents included. Only the owning plugin answers,
  with the arguments it published; messaging checks and bounds the context (`topic` is
  this person's chat; `secret`, `query`, `cursor`, `fields`). `ui_take` names the
  `caller`; a plugin changing what only the owner decides refuses one without `owner`.

## Validation

Web: the page's test in `web/`; chooser: `cargo nextest run -p vendetta-tui page`; iOS:
`ios/scripts/kit-test.sh`; the kit's model: `cargo nextest run -p vendetta-kit ui::`; the worker's
side: `tests/plugin_ui.py`.
