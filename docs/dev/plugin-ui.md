# Plugin UI

Plugins put buttons and pages into the apps as data. The apps draw them with their
own native pieces; no plugin code, HTML, or script ever reaches a device. The first
user is the dashboard: `plugins/dashboard` builds the Overview page from the worker's
`overview`, and the core keeps only the generic slot, page, and element machinery.

The model assumes no browser: every kind is drawable by the web, iOS, and a terminal
client (the chooser): layouts are rows, columns, and pages; colours are tones; motion is
optional; text is plain.

## Slots

A slot is a place in the apps that takes contributions. A contribution for a slot an
app doesn't know is skipped.

| Slot | Where | Context sent with a click |
|---|---|---|
| `nav` | Sidebar (web), tab bar or sidebar (iOS), where Overview sat | none |
| `chat_menu` | A chat's actions menu | `{topic}`; messaging adds `conversation_key` |
| `connections`, `new_project`, `people` | Connections, New project, People: [Plugin UI: providers](plugin-ui-providers.md) | as there |
| `settings` | [Settings](plugin-ui-settings.md) | none |

A contribution: `{id, slot, label, icon?, badge?, status?, key?, home?, modes?, order?, when?, on}`.

- `icon` `{symbol}` from the providers' list plus `grid`, `plus`, `team`, `list`, `bell`,
  `check`, `image`, `table`, `form`, `chart`, `cards`, `calendar`, `columns`,
  `utensils`, `calculator`;
  draw any other as `box`. `badge` a count the plugin keeps current.
- `home: true` (`nav`): the desktop's main area shows this page when no chat is open.
  The first such wins; without one (the dashboard plugin off), home is the chat list.
- `modes`: `simple`, `advanced`; default both. `order` sorts within a slot (then id).
- `when` (`chat_menu`): `{live?: bool}` narrows which chats show it.
- `status` (`nav`): `{text, tone?}`, at most 12 characters, drawn where a count goes, as
  a figure (mono, tabular), in its tone; `ask` or `alarm` adds a dot of that tone before it.
  With both, `status` is drawn and `badge` left out of the count total.
- `key` (`nav`): one lowercase letter the web's keyboard binds the entry to when no other
  binding has it, ahead of the letters it picks from the label.
- `on`, what a click does: a page, an app page (`navigate`), an action, a filter, a web
  link, or the clipboard: [Plugin UI: what a click does](plugin-ui-on.md).

## Pages

A page is `{version: 1, title, root, nodes: {KEY: node}}`: a flat map of keyed nodes.
Every node has `kind`; a layout has `children` (keys). Any node may set
`label` (its accessible name), `show: "wide"|"narrow"`, `facets {ID: [values]}` and `search [texts]` (for filtering),
`only {FACET: [values]}` (the node passes only while the filter picks one of those values for each such facet),
and `required: true`.

### Layouts

| Kind | Fields | Draws |
|---|---|---|
| `stack` | `axis` (`column`, `row`), `style` (`strip` for a footer bar; `media`: a row whose first child, a `page_preview`, stands phone-sized beside the rest, a column with it on top when narrow) | children in order |
| `lanes` | `open` (a lane key), `animate: "move"` | `lane` children side by side; narrow: pages to swipe under tabs with counts, opening on `open`; arrows move between cards, Enter opens, `t` the terminal, 1–3/`a`/`d` answer, `/` searches, Escape clears it |
| `lane` | `id`, `title`, `tab_title?`, `tab_count?` (false: its narrow tab shows no count), `state` (glyph: `question`, `running`, `idle`, `exited`), `tone?`, `count` (`visible`, `none`), `empty`, `footer?` (keys drawn after the cards, not counted) | a titled column |
| `list` | `title?`, `empty?`, `style?` (`notices`) | rows; nothing when empty and no `empty`. In a lane, compact; elsewhere, whole rows under its title |
| `grid` | `min_width` (in characters) | cells; fewer columns when narrow; `row` cells are tiles (one column: a ruled list); nothing when no cell passes the filter |
| `sections` / `section` | `title`, `collapsed?`, `subtitle?`, `tone?`, `trailing?` (keys) | titled groups; a section in a section is a quieter label; nothing when no child draws, unless it has a `subtitle` (then its title line alone, with nothing to open); `collapsed: true` draws only its title line until the owner opens it (on that device). `subtitle` is a quieter line beside the title (under it when narrow), `tone` a state dot before the title, `trailing` nodes (compact `meter`s) drawn on the title line whether open or not, below the title when narrow |
| `tabs` / `tab` | `title` | one shown |

### Elements

| Kind | Fields |
|---|---|
| `header` | `title`, `subtitle` (wide only), `search: true` (the page's query field), `search_label?`, `trailing` (keys). Narrow, with a `filter_bar` on the page, it adds a Filter button opening the bar in a sheet. |
| `text` | `text`, `style` (`title`, `body`, `caption`, `mono`, `kicker`), `tone` |
| `badge` | `text` or `count`, `tone` |
| `button` | `label`, `icon`, `style` (`primary`, `secondary`, `ghost`), `on`, `confirm?` (a sentence asked first), `ask?` |
| `row` | `kicker?`, `icon?` (a symbol on a tile before its words, in the project bar's place), `title?`, `spans?`, `text?` (a line under the title, two at most), `project?`, `tone?`, `on?`, `actions?: [{label, icon?, on, aria?}]` (its own buttons, below), `media?` (a `page_preview` node's key: on a tile, drawn on top as part of its press; not a child) |
| `page_preview` | `page` (a pages-folder page's name), `aspect?` (its box's width over height, 0.25 to 4; a phone's 390 / 844 when absent), `label` |
| `notice` | `kicker`, `text`, `tone`, `project?`, `on` |
| `filter_bar` | `facets: [{id, label, style: chips\|menu\|toggle, icon?, options: [{value, label, project?, provider?}]}]`; `toggle` has one option and draws a two-way switch, `label` when nothing is picked and the option's label when it is (an app without it draws chips) |
| `empty` | `title`, `text?` |
| `agent` | `agent` (below), `answers?: true`, `actions?: [{label, icon, on, aria?}]` (`aria`: its accessible name, `{title}` the agent's), `team?: [keys]` (below) |
| `usage` | none: the app's usage summary |
| `meter` | `title`, `value` (0 to 1), `text?`, `caption?`, `tone?`, `style?` (`compact`) |
| `sparkline` | `title?`, `points` (at most 240 numbers or `null`), `max?`, `style?` (`line`, `bars`), `text?`, `caption?`, `tone?` |
| `table` | `title?`, `columns: [{label, align?: start\|end, narrow?: false}]` (at most 8), `rows: [{cells, tone?}]` (at most 64), `empty?` |
| `provider`, `toggle_row` | [Plugin UI: providers](plugin-ui-providers.md) |

- **Figures.** `meter`, `sparkline`, and `table` are for measurements
  ([Plugin UI: resources](plugin-ui-resources.md) is their first user). Labels are sans;
  figures (`text`, end-aligned cells, mono cells) are mono with tabular digits, so a value
  that updates never shifts what is beside it. Colour only means something: no tone is the
  neutral ink, `ask` a warning, `alarm` past it, `muted` off or stopped.
- A `meter` is a title, its figure (`text`) at the end of the line, a thin bar filled to
  `value`, and `caption` a quieter line under it. `compact` (a `section`'s `trailing`) is
  the title and figure over a short bar, a fixed width each so a row of them lines up.
- A `sparkline` is a calm line, no axes, oldest point first, scaled to `max` (else the
  largest point), with a faint fill under it; `null` leaves a gap. `bars` draws one bar
  per point side by side, such as a machine's cores. Its title and figure sit above it,
  `caption` (such as "15 min") beside the title.
- A `table` is a ruled grid: a cell is a string or a span (`{text, tone?, mono?, faint?}`),
  `align: end` columns are figures; `narrow: false` hides a column when narrow. A row's
  `tone` `muted` dims it. `empty` shows with no rows.

Diff elements, page marks, pages on request: [Plugin UI: diffs](plugin-ui-diffs.md).

- **`page_preview` shows a page as it looks.** The app opens the page by name (`page`
  `open`) and draws it with its own page view in preview mode: laid out at a phone's width
  (390 px, the kit's `ui::PREVIEW_WIDTH`), scaled down to fill the box's width, cut at its
  height, light or dark as the app is, with no sending, no saving, no pointer or keyboard
  input, and no scrolling inside. A skeleton shows while it loads, the row's icon (else
  nothing) if it fails. Previews off screen are not loaded, and those far away are let go,
  so a grid of many stays light. The kit reads the node (`ui::page_preview`).

- A row's `actions` act on that row without opening it, in a menu of the row's. Each runs
  its `on` (`copy`, `navigate`, `url`, `page`, or a plugin call naming its place as `item`);
  one the app cannot follow is left out, keeping the others' places. `aria` is its
  accessible name when the label alone does not say which row.
- `ask`: a question before acting, [Plugin UI: providers](plugin-ui-providers.md#ask).
- `spans`: inline parts, each `{text, tone?, mono?, faint?}` or `{time: MS, style: run|due|age,
  all_day?, zone?}`, a time the app words and keeps current (a run's "14:30", a task's
  due, an age).
- `project {name, person?}` draws the project's colour mark and takes its colour from
  the app's own colours. `tone`: `ask`, `alarm`, `ok`, `accent`, `muted`. Theme and accent
  are the app's.
- **The `agent` element is the app's own agent card.** `agent` is the overview's entry
  as the plugin read it; messaging turns it into the app's `OverviewAgent` (clean
  title, app state, `topic` from its chats, `todo` from the chat's plan) on the way to
  each device. The app adds what it holds from the chat: the state glyph, provider
  mark, running tool, team badge, the open question's or approval's answers (with
  `answers`; the owner's press, through the app's question path), and Open chat,
  Terminal, Stop, and Resume with their confirmations. `actions` are the plugin's
  extra buttons, such as Show team. The plugin cannot answer, stop, or resume.
- An `agent`'s `team` lists `agent` nodes of its direct members, each with its own `team`
  for a sub-manager: a tree drawn indented beneath the card, collapsed until the owner opens
  it, with a disclosure showing the members' count and how many work. Team nodes are not a
  layout's children; they pass the filter as any node (`only` included), and the
  disclosure shows only while one passes (`ui::visible`'s `trees`: per card with a `team`, its members at any depth, each once, how many run, start, or team work, and whether one passes). One node may appear in several trees (a member
  of two managers). Arrows reach the open tree's cards in the chooser and on the web.

### Versions and unknown kinds

The `ui` frame's `version` is the layer's (1). An app
skips a node of an unknown kind or route, with its subtree; a skipped node marked
`required` shows "Update the app to see this page" in place of the page. New kinds and
fields are additions within a version.

## Client state and data flow

[Plugin UI: client state and data flow](plugin-ui-flow.md): filters and what stays on a
device, and who does what between the plugin, the worker, messaging, and the app.

## The dashboard page

[Plugin UI: the dashboard](plugin-ui-dashboard.md) lists its page's nodes.

## Security

- No plugin code runs in any app: pages are data drawn by the app's own pieces. Text is
  plain text, never Markdown or markup; icons are symbols.
- Only supervised plugins publish; the worker bounds and checks every page.
- Actions are this person's callers', agents included: the owning plugin alone answers,
  arguments fixed by the plugin, context checked and bounded by messaging (`topic` this
  person's chat; `secret`, `query`, `cursor`, and an `ask`'s `fields` text). `ui_take` names the `caller`; a plugin
  changing what only the owner decides (the Claude proxy's picker) refuses a caller without
  `owner`.
- Owner decisions stay the owner's: the agent element's answers, Stop, and Resume are
  the app's own requests, never a plugin action.
- Agent text in pages is untrusted and shown as text.

## iOS and the chooser

[Plugin UI: iOS and the chooser](plugin-ui-clients.md).

## Providers

[Plugin UI: providers](plugin-ui-providers.md): Connections, New project, and People.

## The MCP gateway

[Plugin UI: the MCP gateway](plugin-ui-tools.md): its Settings page and the tool pickers.

## Validation

Changes here run `cargo test -p vendetta-kit ui::`, the worker's `plugin_ui`,
`plugin_calls`, and `connections` tests, `cargo test -p vendetta-claude-proxy people`,
`python3 tests/providers.py`, `python3 tests/github.py`, `cargo test -p vendetta-dashboard`, `cargo test -p vendetta-diff`, `cargo test -p vendetta-apps`, `python3 tests/apps.py`,
`python3 tests/plugin_ui.py`, `python3 tests/diff.py`
(owned worker, real messaging and dashboard plugins, a paired device), and, for the web
renderer, `bun run test` and `bun run e2e` in `web/`; for the chooser's, `cargo test -p vendetta-tui page` and `python3 tests/tmux_pages.py` and `tests/tmux_diff_pages.py`; for iOS's, `ios/scripts/kit-test.sh`,
`ios/scripts/linux-check.sh --isim`, and `ios/scripts/isim-diff.sh`.
