# Plugin UI

Plugins put buttons and pages into the apps as data. The apps draw them with their
own native pieces; no plugin code, HTML, or script ever reaches a device. The first
user is the dashboard: `plugins/dashboard` builds the Overview page from the worker's
`overview`, and the core keeps only the generic slot, page, and element machinery.

The model assumes no browser: every kind is drawable by the web, iOS, and a terminal
client (the TUI, once it is its own app): layouts are rows, columns, and pages; colours
are tones; motion is optional; text is plain.

## Slots

A slot is a place in the apps that takes contributions. A contribution for a slot an
app doesn't know is skipped.

| Slot | Where | Context sent with a click |
|---|---|---|
| `nav` | Sidebar (web), tab bar or sidebar (iOS), where Overview sat | none |
| `chat_menu` | A chat's actions menu | `{topic}`; messaging adds `conversation_key` |
| later: `project_page`, `chat_header`, `settings`, `connections`, `new_project`, `people` | as named | the project, the chat, or nothing |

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
  - `{url: "https://…"}` opens that web page outside the app (https only, at most
    2,000 characters), such as a commit or pull request on a git host.
- `muxscope://page/PLUGIN/PAGE`, in a chat message's Markdown, is a link the apps open
  as that plugin's `{page: PAGE}`.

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
| `list` | `title?`, `empty?`, `style?` (`notices`) | rows; nothing when empty and no `empty` |
| `grid` | `min_width` (in characters) | cells; fewer columns when narrow |
| `sections` / `section` | `title` | titled groups |
| `tabs` / `tab` | `title` | one shown |

### Elements

| Kind | Fields |
|---|---|
| `header` | `title`, `subtitle` (wide only), `search: true` (the page's query field), `search_label?`, `trailing` (keys). Narrow, with a `filter_bar` on the page, it adds a Filter button opening the bar in a sheet. |
| `text` | `text`, `style` (`title`, `body`, `caption`, `mono`, `kicker`), `tone` |
| `badge` | `text` or `count`, `tone` |
| `button` | `label`, `icon`, `style` (`primary`, `secondary`, `ghost`), `on`, `confirm?` (a sentence asked first) |
| `row` | `kicker?`, `title?`, `spans?`, `project?`, `tone?`, `on?` |
| `notice` | `kicker`, `text`, `tone`, `project?`, `on` |
| `filter_bar` | `facets: [{id, label, style: chips\|menu, icon?, options: [{value, label, project?, provider?}]}]` |
| `empty` | `title`, `text?` |
| `agent` | `agent` (below), `answers?: true`, `actions?: [{label, icon, on, aria?}]` (`aria`: its accessible name, `{title}` the agent's) |
| `usage` | none: the app's usage summary |
| `file_tree` | `entries: [{path, status, add, del, node}]` (`status` as `diff_file`'s): folders folded to their common path, counts per file; a click scrolls to `node` |
| `diff_file` | `path`, `old_path?`, `status` (`added`, `modified`, `deleted`, `renamed`, `binary`), `add`, `del`, `collapsed?`, `reason?` (`lockfile`, `generated`, `large`, `binary`: why it starts collapsed), `children` (its `diff_hunk` and `thread` nodes), `on?` (opens what is not inline, such as a page of its own), `mark?` |
| `diff_hunk` | `header?`, `old_start`, `new_start`, `lines: [[op, text]]` (`op` `" "`, `"+"`, `"-"`; numbers counted from the starts), `mark?` |
| `thread` | `anchor {node, line?}` (a `diff_hunk` and a line index, or a `diff_file`), `number?`, `state` (`open`, `addressed`, `outdated`), `kicker?`, `items: [{who: "owner"\|"agent", text, time?}]` |

- **Diffs.** `diff_file` draws a sticky header (path, `old_path →` when renamed, `+add −del`,
  a reason badge); collapsed it shows only that, and a click expands it on the device.
  `diff_hunk`s draw unified when narrow and side by side when wide, plain text, no
  highlighting. A hunk over 16 KiB comes as consecutive `diff_hunk` nodes, the later
  without `header`. A `thread` draws under its anchor line, or under its file's header;
  `outdated` dimmed, its `kicker` saying where it was ("on r2").
- **Marks on page nodes.** A node with `mark {item, labels?}` can be marked by the owner, as
  photos and videos are: a line or range of a node's `lines` (`labels` words each line,
  such as `new 42` or `old 17`), or the node itself without a line. Drafts stay on the
  device until sent, as an ordinary `send` to the page's `chat`: the root node names
  the conversation as `chat_key`, and messaging adds `chat`, its topic, on the way with `page_marks` ([the app protocol](../app-protocol.md#page-marks)).
  Messaging checks each against the page and writes the agent's block from the node
  alone (`item`, the labels, the lines' text): it never reads what the page is about.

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

### Pages on request

A plugin's `ui_set_contributions` may name `on_demand` page id prefixes (`["change-",
"file-"]`). Opening a page it has not published whose id starts with one asks the
plugin for it (`ui_wanted {plugin, page}`); the open waits up to 8 s for it, else it is
gone. The plugin keeps at most 32 such pages, besides its 8 others, and removes the
least recently wanted itself; the worker refuses more.

### Versions and unknown kinds

`features.plugin_ui` is the layer's version (1); without it apps show no slots. An app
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

`plugins/dashboard` subscribes to `agents`, `project_files`, and `tasks`, reads
`overview` and `teams` (at most every 300 ms, and each minute), and publishes page
`overview` and the `nav` contribution `overview` (`label: "Overview"`, `icon: grid`,
`home`, `modes: [advanced]`, `badge`: agents needing you). Nodes:

| Key | Node |
|---|---|
| `top` | `stack`: `head`, `filters`, `notices`, `lanes`, `strip` |
| `head` | `header` "Overview", subtitle the verdict ("2 agents need you · 3 working", "all quiet"), search, trailing `new` |
| `new` | `button` "New agent", `plus`, primary, wide, `{navigate: {new_agent: {}}}` |
| `notices` | `list` of `notice:schedule:ID` (failed, uncertain, or recovery run → the schedule) and `notice:file:FOLDER` (a project file waiting → the project) |
| `filters` | `filter_bar`: `project` (chips, needing you first, then by name), `provider` (menu), `team` (menu: managers with a card, by title; values conversation keys) |
| `lanes` | `lanes` of `lane:needs` (Needs you, `ask`, footer `coming`), `lane:working`, `lane:ready`, `lane:ended` (Ended today, tab Ended without a count); `open` needs when it has a card, else working |
| `agent:KEY` | `agent` per conversation (its key, else its id), once, in its live lane; facets `project`, `provider`, `team` (every manager above it, any depth); search: title, detail, project, provider; `answers` in Needs you; a manager's `actions` Show team `{filter: {team: [KEY]}}` |
| `coming` | `list` "Coming up", narrow: `run:ID` and `task:ID` rows with `run`/`due` times |
| `strip` | `stack` row, `strip`, wide: `strip:next` (Next: three runs), `strip:today` (Today: count, overdue, two tasks), `usage` |

## Security

- No plugin code runs in any app: pages are data drawn by the app's own pieces. Text is
  plain text, never Markdown or markup; icons are symbols.
- Only supervised plugins publish; the worker bounds and checks every page.
- Actions are authorised as provider calls are: this person's callers, the owning plugin
  alone answers, arguments fixed by the plugin, context checked by messaging.
- Owner decisions stay the owner's: the agent element's answers, Stop, and Resume are
  the app's own requests, never a plugin action.
- Agent text in pages is untrusted and shown as text.

## iOS and terminals

iOS draws the same nodes natively (`PluginPageViews.swift`, `PluginUIModel.swift`, the
kit's `ui_apply`/`ui_visible` in MuxscopeKit's `PluginUI.swift`): the header in the
navigation bar (title, subtitle, search, trailing buttons; on a phone the search drawer
and a Filter button with the bar in a sheet); `lanes` as columns from 900 points, else
pages a swipe apart under tabs with counts, cards moving with matched geometry; `agent`
as its card; `nav` in the home dock with its badge, and wide, the `home` page as the
detail when nothing is open; `chat_menu` in a chat's row and header menus. iOS draws no
`usage` yet. A terminal client draws lanes as columns or a lane switcher, tones as
colours, and skips `usage` and animation.

## Providers

One model, the next step:

A `set_providers` provider becomes a `connections` contribution with a `provider`
element (its `name`, `description`, `icon`, `origin`, `state`, `flow`, `actions`, `items`,
`confirm_off`, drawn as today); `offers.project_source` a `new_project` contribution
calling `list`; `items` with share switches a `people` slot with `toggle_row`;
`provider_call`/`take`/`reply` become `ui_call`/`take`/`reply`; the 2 s `providers`
reread becomes the `ui` event. `offers.git_host` stays a worker declaration.

This step shares the call registry; the next moves GitHub, the worker's admin-given
providers, and the Claude proxy's share items onto these slots and drops
`set_providers`' UI fields.

## Validation

Changes here run `cargo test -p muxscope-kit ui::`, the worker's `plugin_ui` and
`plugin_calls` tests, `cargo test -p muxscope-dashboard`, `cargo test -p muxscope-diff`,
`python3 tests/plugin_ui.py`, `python3 tests/diff.py`
(owned worker, real messaging and dashboard plugins, a paired device), and, for the web
renderer, `bun run test` and `bun run e2e` in `web/`; for iOS's, `ios/scripts/kit-test.sh`
and `ios/scripts/linux-check.sh --isim`.
