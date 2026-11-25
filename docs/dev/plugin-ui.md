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

A contribution: `{id, slot, label, icon?, badge?, home?, modes?, order?, when?, on}`.

- `icon` `{symbol}` from the providers' list plus `grid`, `plus`, `team`, `list`, `bell`,
  `check`, `image`, `table`, `form`, `chart`, `cards`, `calendar`, `columns`,
  `utensils`, `calculator`;
  draw any other as `box`. `badge` a count the plugin keeps current.
- `home: true` (`nav`): the desktop's main area shows this page when no chat is open.
  The first such wins; without one (the dashboard plugin off), home is the chat list.
- `modes`: `simple`, `advanced`; default both. `order` sorts within a slot (then id).
- `when` (`chat_menu`): `{live?: bool}` narrows which chats show it.
- `on`, what a click does, one of:
  - `{page: ID}` opens one of the plugin's pages.
  - `{navigate: ROUTE}` opens an app page, ROUTE one of `{chat: {topic}}`,
    `{terminal: {topic}}`, `{new_agent: {project?, draft?}}`, `{forward: {draft}}`,
    `{schedules: {}}`, `{schedule: {id}}`, `{tasks: {}}`, `{task: {id}}`,
    `{project: {name, person?}}`, `{settings: {}}`, `{home: {}}`, `{page_view: {page,
    preview?}}`. An unknown route skips the node. On a node naming a conversation as
    `chat_key`, `{chat: {}}` (its own `on` or its actions') opens that conversation's chat:
    messaging fills in its topic, and leaves the click out while the chat is not this
    person's. `page_view` opens a pages-folder page by name (the kit's `ui::page_view`
    reads it) in the app's page viewer with the chat messaging's page `open` names: beside
    the page on a wide window, a sheet under it on a narrow one, with Open chat;
    `preview: true` runs it with sending and saving off and no chat. The viewer of a page
    with a chat offers Save as app (the kit's `ui::save_as_app_draft` in that chat's
    composer, never sent) unless a page the app holds opens it with `page_view`, as the
    Apps page's In use rows do; the viewer reads the `apps` plugin's `nav` page while it
    shows, and draws no button until that page has come. `draft` is text put in the composer, never sent by itself: New agent's
    first message (`new_agent`), or, for `forward`, the chat the owner picks from the
    app's own list of live agents, after any draft already there.
  - `{action: NAME}` calls the plugin with the arguments it published (below). The
    reply may carry a `notice` text to show and an `on` (navigate or page) to follow.
  - `{filter: {FACET: [VALUES]}}` (pages only) sets those facets of the page's filter.
  - `{url: "https://…"}` opens an https page outside the app ([links](plugin-ui-diffs.md#links)).
  - `{copy: TEXT}` puts TEXT (up to 4 KiB) on the device's clipboard and says "Copied".

## Pages

A page is `{version: 1, title, root, nodes: {KEY: node}}`: a flat map of keyed nodes.
Every node has `kind`; a layout has `children` (keys). Any node may set
`label` (its accessible name), `show: "wide"|"narrow"`, `facets {ID: [values]}` and `search [texts]` (for filtering),
`only {FACET: [values]}` (the node passes only while the filter picks one of those values for each such facet),
and `required: true`.

### Layouts

| Kind | Fields | Draws |
|---|---|---|
| `stack` | `axis` (`column`, `row`), `style` (`strip` for a footer bar) | children in order |
| `lanes` | `open` (a lane key), `animate: "move"` | `lane` children side by side; narrow: pages to swipe under tabs with counts, opening on `open`; arrows move between cards, Enter opens, `t` the terminal, 1–3/`a`/`d` answer, `/` searches, Escape clears it |
| `lane` | `id`, `title`, `tab_title?`, `tab_count?` (false: its narrow tab shows no count), `state` (glyph: `question`, `running`, `idle`, `exited`), `tone?`, `count` (`visible`, `none`), `empty`, `footer?` (keys drawn after the cards, not counted) | a titled column |
| `list` | `title?`, `empty?`, `style?` (`notices`) | rows; nothing when empty and no `empty`. In a lane, compact; elsewhere, whole rows under its title |
| `grid` | `min_width` (in characters) | cells; fewer columns when narrow; `row` cells are tiles (one column: a ruled list); nothing when no cell passes the filter |
| `sections` / `section` | `title`, `collapsed?` | titled groups; a section in a section is a quieter label; nothing when no child draws; `collapsed: true` draws only its title until the owner opens it (on that device) |
| `tabs` / `tab` | `title` | one shown |

### Elements

| Kind | Fields |
|---|---|
| `header` | `title`, `subtitle` (wide only), `search: true` (the page's query field), `search_label?`, `trailing` (keys). Narrow, with a `filter_bar` on the page, it adds a Filter button opening the bar in a sheet. |
| `text` | `text`, `style` (`title`, `body`, `caption`, `mono`, `kicker`), `tone` |
| `badge` | `text` or `count`, `tone` |
| `button` | `label`, `icon`, `style` (`primary`, `secondary`, `ghost`), `on`, `confirm?` (a sentence asked first), `ask?` |
| `row` | `kicker?`, `icon?` (a symbol on a tile before its words, in the project bar's place), `title?`, `spans?`, `text?` (a line under the title, two at most), `project?`, `tone?`, `on?`, `actions?: [{label, icon?, on, aria?}]` (its own buttons, below) |
| `notice` | `kicker`, `text`, `tone`, `project?`, `on` |
| `filter_bar` | `facets: [{id, label, style: chips\|menu\|toggle, icon?, options: [{value, label, project?, provider?}]}]`; `toggle` has one option and draws a two-way switch, `label` when nothing is picked and the option's label when it is (an app without it draws chips) |
| `empty` | `title`, `text?` |
| `agent` | `agent` (below), `answers?: true`, `actions?: [{label, icon, on, aria?}]` (`aria`: its accessible name, `{title}` the agent's), `team?: [keys]` (below) |
| `usage` | none: the app's usage summary |
| `provider`, `toggle_row` | [Plugin UI: providers](plugin-ui-providers.md) |

Diff elements, page marks, pages on request: [Plugin UI: diffs](plugin-ui-diffs.md).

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

## Client state

Filters, focus, scroll, the open lane, the open trees (by node key), and cards answered here stay on the device and
never reach the plugin. A filter is `{facets: {ID: [values]}, query}`, kept per device
per page. A node with `facets` passes when, for each facet with picks, its values meet
them; a node with `only` passes only while each of its facets has one of its values picked, and those facets are judged by `only` alone; a node with `search` passes when the query is empty or found in one of its texts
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
  the provider calls' (`src/plugins/calls.rs`). Everything ends with the plugin's connection.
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

## Validation

Changes here run `cargo test -p vendetta-kit ui::`, the worker's `plugin_ui`,
`plugin_calls`, and `connections` tests, `cargo test -p vendetta-claude-proxy people`,
`python3 tests/providers.py`, `python3 tests/github.py`, `cargo test -p vendetta-dashboard`, `cargo test -p vendetta-diff`, `cargo test -p vendetta-apps`, `python3 tests/apps.py`,
`python3 tests/plugin_ui.py`, `python3 tests/diff.py`
(owned worker, real messaging and dashboard plugins, a paired device), and, for the web
renderer, `bun run test` and `bun run e2e` in `web/`; for the chooser's, `cargo test -p vendetta-tui page` and `python3 tests/tmux_pages.py` and `tests/tmux_diff_pages.py`; for iOS's, `ios/scripts/kit-test.sh`,
`ios/scripts/linux-check.sh --isim`, and `ios/scripts/isim-diff.sh`.
