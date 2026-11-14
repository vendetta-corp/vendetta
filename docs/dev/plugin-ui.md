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

## Pages

A page is `{version: 1, title, root, nodes: {KEY: node}}`: a flat map of keyed nodes.
Every node has `kind`; a layout has `children` (keys). Any node may set
`show: "wide"|"narrow"`, `facets {ID: [values]}` and `search [texts]` (for filtering),
and `required: true`.

### Layouts

| Kind | Fields | Draws |
|---|---|---|
| `stack` | `axis` (`column`, `row`), `style` (`strip` for a footer bar) | children in order |
| `lanes` | `open` (a lane key), `animate: "move"` | `lane` children side by side; narrow: pages to swipe under tabs with counts, opening on `open`; arrows move between cards, Enter opens, `t` the terminal, 1–3/`a`/`d` answer, `/` searches, Escape clears it |
| `lane` | `id`, `title`, `tab_title?`, `state` (glyph: `question`, `running`, `idle`, `exited`), `tone?`, `count` (`visible`, `none`), `empty`, `footer?` (keys drawn after the cards, not counted) | a titled column |
| `list` | `title?`, `empty?` | rows; nothing when empty and no `empty` |
| `grid` | `min_width` (in characters) | cells; fewer columns when narrow |
| `sections` / `section` | `title` | titled groups |
| `tabs` / `tab` | `title` | one shown |

### Elements

| Kind | Fields |
|---|---|
| `header` | `title`, `subtitle` (wide only), `search: true` (the page's query field), `trailing` (keys). Narrow, with a `filter_bar` on the page, it adds a Filter button opening the bar in a sheet. |
| `text` | `text`, `style` (`title`, `body`, `caption`, `mono`, `kicker`), `tone` |
| `badge` | `text` or `count`, `tone` |
| `button` | `label`, `icon`, `style` (`primary`, `secondary`, `ghost`), `on`, `confirm?` (a sentence asked first) |
| `row` | `kicker?`, `title?`, `spans?`, `project?`, `tone?`, `on?` |
| `notice` | `kicker`, `text`, `tone`, `project?`, `on` |
| `filter_bar` | `facets: [{id, label, style: chips\|menu, options: [{value, label, project?, provider?}]}]` |
| `empty` | `title`, `text?` |
| `agent` | `agent` (below), `answers?: true`, `actions?: [{label, icon, on}]` |
| `usage` | none: the app's usage summary |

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

### Plugin and worker (`docs/protocol.md`, "Plugin UI")

| Method | Caller | Does |
|---|---|---|
| `ui_set_contributions {contributions}` | supervised plugins | Replaces this plugin's (at most 16). |
| `ui_set_page {page, title, root, nodes}` | supervised plugins | Replaces one page (at most 8 per plugin). |
| `ui_remove_page {page}` | supervised plugins | Removes it. |
| `ui_contributions {}` | any | `{version, contributions}`, each with its `plugin`. |
| `ui_page {plugin, page, since?}` | any | `{rev, patches}` since `since`, or `{rev, title, root, nodes}`. |
| `ui_call {plugin, page?, node, item?, context?}` | any | The plugin's reply; 10 s, never resent. |
| `ui_take {call}` / `ui_reply {call, result?, error?}` | the owning plugin | `{call, page?, node, action, args, context}`, once; then its answer. |

The plugin always sends the whole page. The worker checks it (ids a lowercase word,
4,000 nodes, 16 KiB a node, 2 MiB a page, keys at most 200 bytes, children naming
nodes that exist), compares it node by node by key, and when anything changed raises
`rev` and keeps the patch `{rev, set: {KEY: node|null}, root?, title?}`, the last 64 per
page. Everything a plugin published ends with its connection. Events: `ui {plugin}`
(topic `ui`) and `ui_call {call, plugin}` (topic `ui_calls`).

`ui_call` looks the node up in what the plugin published (a contribution by id, or a
page node) and passes its `on.action` and `args` as published, so a caller names a node
and can't forge an action or its arguments. One call per node at a time (`ui_busy`);
past 10 s `ui_timeout`; its plugin gone, `ui_gone`. The call registry is the provider
calls' (`src/plugin_calls.rs`).

### Messaging and the app (`docs/app-protocol.md`, "Plugin UI")

- `ui {version, contributions}`: right after `snapshot` or `welcome`, and on change.
- `ui_open {request, plugin, page}` → `ui_page {request, plugin, page, rev, title,
  root, nodes}` (or `{request, plugin, page, gone: true}`), then `ui_patch {plugin, page,
  rev, set, root?, title?}` while it stays open. A patch whose `rev` isn't one past the
  client's means a gap: open again. `ui_close {plugin, page}` stops them; so does the
  connection ending. A page that goes sends `ui_page {plugin, page, gone: true}`.
- Messaging keeps one copy of each page with its `agent` nodes made the app's, its own
  `rev` and patch log, and diffs again when chats change (a todo, a chat linked), so
  devices get patches that way too. Patches go to connections with the page open,
  outside the replayed event log.
- A key is a node's identity: the same key elsewhere is the same node moved, which
  `animate: "move"` layouts animate (FLIP on the web, matched geometry on iOS, nothing in
  a terminal).
- `ui_action {request, plugin, page?, node, item?, context?}` (`item`: one of a node's `actions`) → `ui_action_result {request, ok,
  notice?, on?, message?}`. Messaging checks `context.topic` is a chat of this person's
  and adds its `conversation_key`.

## The dashboard page

`plugins/dashboard` subscribes to `agents`, `project_files`, and `tasks`, reads
`overview` and `teams` (at most every 300 ms, and each minute), and publishes page
`overview` and the `nav` contribution `overview` (`label: "Overview"`, `icon: grid`,
`home`, `modes: [advanced]`, `badge`: agents needing you). Nodes:

| Key | Node |
|---|---|
| `top` | `stack`: `head`, `notices`, `filters`, `lanes`, `strip` |
| `head` | `header` "Overview", subtitle the verdict ("2 agents need you · 3 working", "all quiet"), search, trailing `new` |
| `new` | `button` "New agent", `plus`, primary, wide, `{navigate: {new_agent: {}}}` |
| `notices` | `list` of `notice:schedule:ID` (failed, uncertain, or recovery run → the schedule) and `notice:file:FOLDER` (a project file waiting → the project) |
| `filters` | `filter_bar`: `project` (chips, needing you first, then by name), `provider` (menu), `team` (menu: managers with a card, by title; values conversation keys) |
| `lanes` | `lanes` of `lane:needs` (Needs you, `ask`, footer `coming`), `lane:working`, `lane:ready`, `lane:ended` (Ended today, tab Ended, `count: none`); `open` needs when it has a card, else working |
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

iOS renders the same nodes natively: `lanes` as a paged `TabView` on iPhone and columns
on iPad, `list`/`sections` as `List`, `agent` as the existing `AgentCard`, `filter_bar`
as the existing chips and menus, tones as Quiet's, through the kit's `ui` module. Until
that renderer lands, iOS keeps its native dashboard on the kit's `dashboard_lanes`
(`crates/kit/src/dashboard.rs`, its FFI export): **the one dashboard piece left in core,
deleted with the iOS renderer.** A terminal client draws lanes as columns or a lane
switcher, tones as colours, and skips `usage` and animation.

## Providers

One model: a provider becomes a contribution with an app element. Next step:

| Today | In plugin UI |
|---|---|
| `set_providers` provider | slot `connections`, element `provider` (`name`, `description`, `icon`, `origin`, `state`, `flow`, `actions`, `items`, `confirm_off`), drawn as today |
| `offers.project_source {label}` | slot `new_project`, `{action: "list"}` with its search |
| `offers.git_host` | stays a worker declaration (not UI) |
| `items` with share switches (People) | slot `people`, element `toggle_row` |
| `provider_call` / `provider_take` / `provider_reply` | `ui_call` / `ui_take` / `ui_reply` |
| `providers` reread every 2 s | the `ui` event |

This step shares the call registry; the next moves GitHub, the worker's admin-given
providers, and the Claude proxy's share items onto these slots and drops
`set_providers`' UI fields.

## Validation

Changes here run `cargo test -p muxscope-kit ui::`, the worker's `plugin_ui` and
`plugin_calls` tests, `cargo test -p muxscope-dashboard`, `python3 tests/plugin_ui.py`
(owned worker, real messaging and dashboard plugins, a paired device), and, for the web
renderer, `bun run test` and `bun run e2e` in `web/`.
