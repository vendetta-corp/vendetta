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
| `connections` | Settings → Connections (both modes): each contribution's page (`on: {page}`) drawn inline by `order`, under "Yours" or "From the admin" by its `provider` node's `origin` | `{secret}` from a secret flow's `submit` |
| `new_project` | New project: a source per contribution; `on: {action}` lists it, the reply `{items: [{id, title, subtitle?, private?, updated_ms?, clone_url}], cursor?}` | `{query?, cursor?}` |
| `people` | The admin's People: a row per contribution for each person and "Your container projects"; `on: {page: PREFIX}` opens `PREFIX-NAME` (`PREFIX-_machines`), built on request | none |
| later: `project_page`, `chat_header`, `settings` | as named | the project, the chat, or nothing |

A contribution: `{id, slot, label, icon?, badge?, home?, modes?, order?, when?, on}`.

- `icon` `{symbol}` from the providers' list plus `grid`, `plus`, `team`, `list`, `bell`;
  draw any other as `box`. `badge` a count the plugin keeps current.
- `home: true` (`nav`): the desktop's main area shows this page when no chat is open.
  The first such wins; without one (the dashboard plugin off), home is the chat list.
- `modes`: `simple`, `advanced`; default both. `order` sorts within a slot (then id).
- `when` (`chat_menu`): `{live?: bool}` narrows which chats show it.
- `on`, what a click does, one of:
  - `{page: ID}` opens one of the plugin's pages.
  - `{navigate: ROUTE}` opens an app page, ROUTE one of `{chat: {topic}}`,
    `{terminal: {topic}}`, `{new_agent: {project?}}`, `{schedules: {}}`, `{schedule: {id}}`,
    `{tasks: {}}`, `{task: {id}}`, `{project: {name, person?}}`, `{settings: {}}`,
    `{home: {}}`. An unknown route skips the node.
  - `{action: NAME}` calls the plugin with the arguments it published (below). The
    reply may carry a `notice` text to show and an `on` (navigate or page) to follow.
  - `{filter: {FACET: [VALUES]}}` (pages only) sets those facets of the page's filter.
  - `{url: "https://…"}` opens an https page outside the app ([links](plugin-ui-diffs.md#links)).

## Pages

A page is `{version: 1, title, root, nodes: {KEY: node}}`: a flat map of keyed nodes.
Every node has `kind`; a layout has `children` (keys). Any node may set
`label` (its accessible name), `show: "wide"|"narrow"`, `facets {ID: [values]}` and `search [texts]` (for filtering),
and `required: true`.

### Layouts

| Kind | Fields | Draws |
|---|---|---|
| `stack` | `axis` (`column`, `row`), `style` (`strip` for a footer bar) | children in order |
| `lanes` | `open` (a lane key), `animate: "move"` | `lane` children side by side; narrow: pages to swipe under tabs with counts, opening on `open`; arrows move between cards, Enter opens, `t` the terminal, 1–3/`a`/`d` answer, `/` searches, Escape clears it |
| `lane` | `id`, `title`, `tab_title?`, `tab_count?` (false: its narrow tab shows no count), `state` (glyph: `question`, `running`, `idle`, `exited`), `tone?`, `count` (`visible`, `none`), `empty`, `footer?` (keys drawn after the cards, not counted) | a titled column |
| `list` | `title?`, `empty?`, `style?` (`notices`) | rows; nothing when empty and no `empty`. In a lane, compact; elsewhere, whole rows under its title |
| `grid` | `min_width` (in characters) | cells; fewer columns when narrow |
| `sections` / `section` | `title` | titled groups |
| `tabs` / `tab` | `title` | one shown |

### Elements

| Kind | Fields |
|---|---|
| `header` | `title`, `subtitle` (wide only), `search: true` (the page's query field), `search_label?`, `trailing` (keys). Narrow, with a `filter_bar` on the page, it adds a Filter button opening the bar in a sheet. |
| `text` | `text`, `style` (`title`, `body`, `caption`, `mono`, `kicker`), `tone` |
| `badge` | `text` or `count`, `tone` |
| `button` | `label`, `icon`, `style` (`primary`, `secondary`, `ghost`), `on`, `confirm?` (a sentence asked first), `ask?` |
| `row` | `kicker?`, `title?`, `spans?`, `project?`, `tone?`, `on?` |
| `notice` | `kicker`, `text`, `tone`, `project?`, `on` |
| `filter_bar` | `facets: [{id, label, style: chips\|menu, icon?, options: [{value, label, project?, provider?}]}]` |
| `empty` | `title`, `text?` |
| `agent` | `agent` (below), `answers?: true`, `actions?: [{label, icon, on, aria?}]` (`aria`: its accessible name, `{title}` the agent's) |
| `usage` | none: the app's usage summary |
| `provider` | `name`, `description?`, `icon` (`{symbol}` or a PNG/SVG data URL `{image}`), `origin` (`own`, `admin`), `state {status, account?, detail?, flow?}`, `actions: [{id, on}]`, `items?`: a provider as Connections draws it ([app protocol](../app-protocol.md#providers)) |
| `toggle_row` | `title`, `detail?`, `status?`, `tone?`, `value` (the switch), `locked?`, `on?` (what flipping runs; no switch without it), `ask?`, `actions?: [{label, icon?, pressed?, aria?, on, ask?}]` (small buttons in the row) |

Diff elements, page marks, pages on request: [Plugin UI: diffs](plugin-ui-diffs.md).

- `ask` (`button`, `toggle_row`, a row's action): `{title?, text, note?, cancel?,
  choices: [{label, style?, on?}]}`, a dialog asked before acting: `text`, `note` in small
  type, Cancel (`cancel`, default "Cancel"), and each choice, which runs its own `on`
  (`ui_call` with `choice`, and `item` for an action's); one without `on` closes it. A
  `toggle_row`'s call shows busy, and the page's next patch shows what changed.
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

### Versions and unknown kinds

The `ui` frame's `version` is the layer's (1). An app
skips a node of an unknown kind or route, with its subtree; a skipped node marked
`required` shows "Update the app to see this page" in place of the page. New kinds and
fields are additions within a version.

## Client state

Filters, focus, scroll, the open lane, and cards answered here stay on the device and
never reach the plugin. A filter is `{facets: {ID: [values]}, query}`, kept per device
per page. A node with `facets` passes when, for each facet with picks, its values meet
them; a node with `search` passes when the query is empty or found in one of its texts
(the kit's folding search). Nodes without them always pass. Layouts hide nodes that
fail; `count: "visible"` counts what passes; `empty` shows when nothing does. The kit
holds this (`ui::visible`) and the patch (`ui::apply`), for every app.

Per-person state needs nothing: each person's worker runs its own plugins.

## Data flow

```
plugin --ui_set_page--> worker --ui event--> messaging --ui_page/ui_patch--> app
app --ui_action--> messaging --ui_call--> worker --ui_call event--> plugin
```

The methods and frames are [the protocol's](../protocol.md#plugin-ui) and [the app
protocol's](../app-protocol.md#plugin-ui). What each side does:

- **The plugin** always sends the whole page; it never diffs.
- **The worker** checks bounds and structure (never kinds), compares each page node by
  node by key, and keeps the last 64 patches by `rev`. `ui_call` looks the node up in
  what the plugin published and passes its `on.action` and `on.args` as published, so a
  caller names a node and can't forge an action or its arguments. Its call registry is
  the provider calls' (`src/plugin_calls.rs`). Everything ends with the plugin's connection.
- **Messaging** keeps one copy of each page some device has open, its `agent` nodes made
  the app's, with its own `rev`; it diffs again on the worker's `ui` event and every 2 s
  for chats that changed (a todo, a chat linked), and queues each patch to the
  connections with the page open, outside the replayed event log. It checks an action's
  `context.topic` is this person's chat and adds its `conversation_key`.
- **The app** applies patches with the kit (`ui::apply`), reopens on a gap, and treats a
  key as a node's identity: the same key elsewhere is the same node moved, which
  `animate: "move"` layouts animate (FLIP on the web, matched geometry on iOS, nothing in
  a terminal).

## The dashboard page

[Plugin UI: the dashboard](plugin-ui-dashboard.md) lists its page's nodes.

## Security

- No plugin code runs in any app: pages are data drawn by the app's own pieces. Text is
  plain text, never Markdown or markup; icons are symbols.
- Only supervised plugins publish; the worker bounds and checks every page.
- Actions are this person's callers', agents included: the owning plugin alone answers,
  arguments fixed by the plugin, context checked and bounded by messaging (`topic` this
  person's chat; `secret`, `query`, `cursor` text). `ui_take` names the `caller`; a plugin
  changing what only the owner decides (the Claude proxy's picker) refuses a caller without
  `owner`.
- Owner decisions stay the owner's: the agent element's answers, Stop, and Resume are
  the app's own requests, never a plugin action.
- Agent text in pages is untrusted and shown as text.

## iOS and the chooser

iOS draws the same nodes natively (`PluginPageViews.swift`, `PluginUIModel.swift`, the
kit's `ui_apply`/`ui_visible` in MuxscopeKit's `PluginUI.swift`): the header in the
navigation bar (title, subtitle, search, trailing buttons; on a phone the search drawer
and a Filter button with the bar in a sheet); `lanes` as columns from 900 points, else
pages a swipe apart under tabs with counts, cards moving with matched geometry; `agent`
as its card; `nav` in the home dock with its badge, and wide, the `home` page as the
detail when nothing is open; `chat_menu` in a chat's row and header menus. iOS draws no
`usage` yet.

The chooser (`apps/tui/src/plugin_page.rs`, `pages_ui.rs`) reads pages from the worker
(`ui_page`, patched on each `ui` event) and calls `ui_call`; its `agent` element is the
overview's entry, matched to the chooser's handles by process. It draws `lanes` as
columns from 100 columns, else one under tabs, and a page without lanes as one
scrolling column; Advanced mode's `nav` entries as tabs; `chat_menu` in an agent card's
actions, with its `conversation_key`. `chat` and `terminal` open the agent bound to the
topic (asking the plugins that serve `bound_topics`) in its pane; `settings` and `url`
say where to go, since a terminal has neither. It skips `usage`, `connections`, `new_project`, `people`, and animation.

## Providers

The providers are on these slots. GitHub (`plugins/github`) contributes `github`
(`connections`, page `github`) and, while connected, `github-source` (`new_project`, "Copy
from GitHub"). On a person's worker, the worker publishes what the admin gives them as
plugin `muxscope` (`src/connections.rs`): a `connections` contribution and page per thing
given, built again every 2 s and published only when changed. The Claude proxy contributes
`shared-tools` (`people`) and builds `share-NAME`: a `header` with the picker's state,
search, and Reload (`ask`); a `section` per kind with a `toggle_row` per skill or server
and its Everyone action (`ask`); it calls `instance_share_item` and `instance_reload`.
`set_providers` keeps only a plugin's `git_host` and `inherit`.

## Validation

Changes here run `cargo test -p muxscope-kit ui::`, the worker's `plugin_ui`,
`plugin_calls`, and `connections` tests, `cargo test -p muxscope-claude-proxy people`,
`python3 tests/providers.py`, `python3 tests/github.py`, `cargo test -p muxscope-dashboard`, `cargo test -p muxscope-diff`,
`python3 tests/plugin_ui.py`, `python3 tests/diff.py`
(owned worker, real messaging and dashboard plugins, a paired device), and, for the web
renderer, `bun run test` and `bun run e2e` in `web/`; for the chooser's, `cargo test -p muxscope-tui page` and `python3 tests/tmux_pages.py` and `tests/tmux_diff_pages.py`; for iOS's, `ios/scripts/kit-test.sh`
and `ios/scripts/linux-check.sh --isim`.
