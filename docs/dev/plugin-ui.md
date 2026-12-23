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

An app skips a contribution for a slot it doesn't know.

| Slot | Where | Click context |
|---|---|---|
| `nav` | Web rail, iOS More or sidebar, chooser tabs | none |
| `chat_menu` | A chat's actions menu | `{topic}`; messaging adds `conversation_key` |
| `connections`, `new_project` | [providers](plugin-ui-providers.md) (CLI only) | as there |
| `people` | Nothing shows it ([providers](plugin-ui-providers.md)) | none |

Contribution: `{id, slot, label, icon?, badge?, badge_chats?, status?, key?, home?, order?, when?, on}`.

- `icon {symbol}`: a provider symbol or one of the site's list; anything else draws as `box`.
- `home: true` (`nav`): the desktop's main area when no chat is open; first wins; none
  means the chat list.
- `status` (`nav`): `{text, tone?}`, ≤ 12 chars, in the badge's place; `ask`/`alarm`
  add a dot. With `status`, `badge` is left out of the total.
- `badge_chats`: the conversation keys `badge` counts, ≤ 1000 and 128 KiB, for messaging alone.
- `key` (`nav`): the wanted letter. The worker assigns `letter` (`src/plugins/page_letters.rs`),
  never one the web binds (`ui_page_keys`).
- `order` then id; `when {live?}` (`chat_menu`) narrows chats.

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
| `page_preview` | `page` (pages-folder name), `aspect?` (0.25–4; default 390/844), `label` |
| `filter_bar` | `facets: [{id, label, style: chips\|menu\|toggle\|line, icon?, options: [{value, label, project?, provider?}]}]`; `toggle` has one option (apps without it draw chips); a `line` is picked by rows (`on.filter`), not in the bar, and Clear keeps it |
| `agent` | `agent`, `answers?`, `actions?` (`aria` may use `{title}`), `team?: [keys]` |
| `usage` | none: the app's usage summary |
| `table` | `title?`, `columns: [{label, align?: start\|end, narrow?: false}]` (≤ 8), `rows: [{cells, tone?}]` (≤ 64), `empty?` |
| `provider`, `toggle_row` | [providers](plugin-ui-providers.md) |
| `text`, `badge`, `empty`, `notice`, `meter`, `sparkline` | as the public reference has them |

- `spans`: `{text, tone?, mono?, faint?}` or `{time: MS, style: run|due|age, all_day?, zone?}`,
  worded and kept current by the app.
- `tone`: `ask`, `alarm`, `ok`, `accent`, `muted`. `project {name, person?}` takes the
  app's colour. Theme and accent are the app's.
- `ask`: [providers](plugin-ui-providers.md#ask).
- **`page_preview`** draws the page at 390 px (`ui::PREVIEW_WIDTH`), scaled to the box and
  inert: no send, save, input, or scroll. Off-screen ones are not loaded; far ones are released.
- **Row `actions`** act without opening the row. One the app can't follow is left out,
  keeping the others' indexes (`item`).
- **`agent`** is the app's own card: messaging turns the plugin's overview entry into an
  `OverviewAgent`; the app adds its state, answers (with `answers`) and controls. The
  plugin's `actions` are extras; it can't answer, stop, or resume.
- **`team`**: `agent` nodes of direct members (each may have its own `team`), drawn as a
  collapsed indented tree with a disclosure counting members and how many work. Team nodes
  are not layout children but pass the filter like any node; the disclosure shows only
  while one passes (`ui::visible`'s `trees`). A node may sit in several trees.

### Versions and unknown kinds

Layer version 1. An app skips a node of an unknown kind or route with its subtree; a
skipped `required` node replaces the page with "Update the app to see this page". New
kinds and fields are additions within a version.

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
