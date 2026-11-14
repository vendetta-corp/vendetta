# Plugin UI (design draft)

Plugins put buttons and pages into the apps as data. The apps draw them with their
own native pieces; no plugin code, HTML, or script ever reaches a device. The first
user is the dashboard, which leaves the core and becomes `plugins/dashboard`.

## Slots

A slot is a place in the apps that takes contributions. Each app knows its slots;
a contribution for a slot an app doesn't know is skipped.

| Slot | Where | Context passed with a click |
|---|---|---|
| `nav` | Sidebar beside Chats (web), tab bar / sidebar (iOS); where Overview sits now | none |
| `chat_menu` | A chat's actions menu: chat row, chat header, a card's menu | `{topic, conversation_key}` |
| later: `project_page`, `chat_header`, `settings`, `connections`, `new_project`, `people` | as named | the project, the chat, or nothing |

A contribution:

```json
{"id": "overview", "slot": "nav", "label": "Overview", "icon": {"symbol": "grid"},
 "badge": 3, "home": true, "modes": ["advanced"], "order": 10,
 "on": {"page": "overview"}}
```

- `icon` is the providers' icon (`symbol` from one shared list, or a small PNG/SVG
  data URL drawn as an image). `badge` a number the plugin keeps current.
- `home: true` (nav only): the desktop's main area shows this page when no chat is
  open. The first such wins; with none, home is the chat list as in Simple mode.
- `modes`: `simple`, `advanced`; default both. `when` (chat_menu only):
  `{live?, providers?}` narrows which chats show it.
- `on` is what a click does, one of:
  - `{page: ID}` opens one of the plugin's pages.
  - `{navigate: ROUTE}` opens an app page: `chat {topic}`, `terminal {topic}`,
    `new_agent {project?}`, `schedules`, `schedule {id}`, `tasks`, `task {id}`,
    `project {name, person?}`, `settings {section?}`, `home`. Unknown route: skipped.
  - `{action: NAME, args?}` calls the plugin (below); its reply may carry a
    `notice` text and an `on` to follow (navigate or page).
  - `{filter: {FACET: [VALUES]}}` (pages only) sets the page's client filter.
  - `{open_url: URL}` (`https:` only) opens the browser after showing its host.

## Pages

A page is a flat map of keyed nodes and a root:

```json
{"version": 1, "title": "Overview", "root": "top",
 "nodes": {
  "top":   {"kind": "stack", "children": ["head", "filters", "lanes", "strip"]},
  "head":  {"kind": "header", "title": "Overview", "subtitle": "2 need you",
            "search": "q", "trailing": ["new"]},
  "new":   {"kind": "button", "label": "New agent", "icon": {"symbol": "plus"},
            "style": "primary", "show": "wide", "on": {"navigate": {"new_agent": {}}}},
  "filters": {"kind": "filter_bar", "facets": [
     {"id": "project", "style": "chips", "options": [{"value": "muxscope", "label": "muxscope", "project": {"name": "muxscope"}}]},
     {"id": "provider", "style": "menu", "label": "Provider", "options": [...]},
     {"id": "team", "style": "menu", "label": "Team", "options": [...]}]},
  "lanes": {"kind": "lanes", "children": ["needs", "working", "ready", "ended"],
            "open": "working", "animate": "move"},
  "needs": {"kind": "lane", "title": "Needs you", "count": "visible", "tone": "ask",
            "empty": "Nothing waiting", "children": ["c:conv-1"]},
  "c:conv-1": {"kind": "agent", "style": "card", "agent": {...},
            "facets": {"project": ["muxscope"], "provider": ["claude"], "team": ["t9", "t2"]},
            "search": ["Fix login", "muxscope", "claude", "Which branch?"]}
 }}
```

### Layouts (have `children`)

| Kind | Draws | Narrow screens |
|---|---|---|
| `stack` | children in a column (`axis: "row"` for a row) | same |
| `lanes` | `lane` children as columns side by side | swipeable pages under tabs with counts, opening on `open` |
| `lane` | a titled column with `count`, `tone`, `empty` | a page |
| `list` | rows, with `empty` | same |
| `grid` | cards in columns of `min_width` | fewer columns |
| `sections` | titled groups (`section` children) | same |
| `tabs` | `tab` children, one shown | same |

### Elements

| Kind | Fields |
|---|---|
| `header` | `title`, `subtitle`, `search` (a search field bound to the page's query), `trailing` (child keys) |
| `text` | `text`, `style` (`title`, `body`, `caption`, `mono`, `kicker`), `tone` |
| `badge` | `text` or `count`, `tone` |
| `button` | `label`, `icon`, `style` (`primary`, `secondary`, `ghost`), `on`, `confirm` (a sentence asked first) |
| `row` | `title`, `subtitle`, `trailing`, `leading` (icon or `project`), `tone`, `on` |
| `notice` | `kicker`, `text`, `tone`, `project`, `on` |
| `filter_bar` | `facets`: `{id, label, style: chips\|menu, options: [{value, label, project?, provider?, chat?}]}` |
| `empty` | `title`, `text`, `on`/`label` |
| `agent` | `style` (`card`, `row`), `agent`: the overview's agent fields (`id`, `conversation_key`, `topic`, `title`, `provider`, `project`, `state`, `detail`, `updated_ms`, `peek`, `todo`, `schedule`, `kept`, `ephemeral`, `deletes_ms`) |
| `usage` | none: the app's own usage summary |

Any node may set `show: "wide"|"narrow"`, `facets` and `search` (for filtering), and
`required: true`.

**The `agent` element is the app's own agent card.** The plugin says which agent and
what it knows; the app adds what it already holds from its chat state: the provider
mark, the state glyph, the open question's or approval's answer buttons (the owner's
press, through the app's existing question path), the running tool line, the team
badge, and the Open chat / Terminal / Show team / Stop / Resume actions with their
confirmations. The plugin cannot answer, stop, or resume anything through it.

**Tones and colours are references**, never colour values: `tone` is `ask`, `alarm`,
`ok`, `accent`, `muted`; `project {name, person?}` takes the project's colour the
app already keeps. Theme and accent are the app's.

### Versions and unknown kinds

`features.plugin_ui` is the layer's version (1); without it apps show no slots. A
page's `version` names the schema it was written for. An app skips a node of an
unknown kind, field value, or route, with its subtree; a skipped node marked
`required` makes the app show "Update the app to see this page" instead of the
page. New kinds and fields are additions within a version; a breaking change is a
new version, which the worker serves only to apps that report it.

## Client state

What a viewer narrows or scrolls stays on their device and never reaches the plugin:

- **Filters**: each facet's picked values and the search query, kept per device per
  page (as the dashboard keeps its filter today). A node passes when, for each facet
  with picks, its `facets[id]` has one of them, and the query is found in its `search`
  texts (the kit's folding search). Layouts hide nodes that don't pass; `count:
  "visible"` counts what passes; `empty` shows when nothing does. The team filter at
  any depth works because the plugin lists every manager above a chat in its `team`
  facet.
- **Focus, scroll, the open tab or lane**, and cards answered and collapsed here.

Plugin-side state that differs per person comes free: each person's worker runs its
own plugins. A page that needs state per device asks for it with an `action`.

## Data flow

```
plugin --ui_set--> worker --ui event--> messaging --ui_page/ui_patch--> app
app --ui_action--> messaging --ui_call--> worker --ui_call event--> plugin
```

**Plugin → worker** (supervised plugins, like `set_providers`):

| Method | Does |
|---|---|
| `ui_set_contributions {contributions}` | Replaces this plugin's contributions (at most 16). |
| `ui_set_page {page, title, root, nodes}` | Replaces one page (at most 8 per plugin). |
| `ui_remove_page {page}` | Removes it. |
| `ui_take {call}` / `ui_reply {call, result?, error?}` | An action, as `provider_take`/`provider_reply`. |

The plugin always sends the whole page; it never diffs. The worker validates it
(kinds are open, but sizes are not: 4,000 nodes, 16 KiB a node, 2 MiB a page,
unknown fields dropped), compares it node by node with the last one by key, and
when anything changed raises `rev` and keeps the patch: `{rev, set: {KEY: node|null},
root?, title?}`. It keeps the last 64 patches per page. Contributions and pages end
with the plugin's connection, as providers do.

**Worker → messaging.** Event `ui {plugin, page?, rev?}` (topic `ui`). Messaging
reads `ui_contributions {}` or `ui_page {plugin, page, since?}`, which answers the
patches since `since` or, when they're gone, the whole page.

**Messaging → app**, on the app connection, outside the replayed event log:

- `ui {version, contributions}` in each snapshot and `welcome`, and as an event on
  change, each contribution tagged with its `plugin`.
- `ui_open {request, plugin, page}` → `ui_page {plugin, page, rev, title, root,
  nodes}`; then `ui_patch {plugin, page, rev, set, root?, title?}` frames while it
  stays open. `ui_close {plugin, page}` stops them; so does the connection ending.
  A patch whose `rev` isn't one past the client's means a gap: the client opens
  again. A page that goes sends `ui_page {plugin, page, gone: true}`.
- A key is the node's identity: the same key in another parent, or another place,
  is the same node moved. The renderer animates moves of `animate: "move"` layouts
  (FLIP on the web, matched geometry on iOS), and fades nodes in and out.

**Actions back.** `ui_action {request, plugin, page?, node, context?}`. Messaging
checks the device's person, and that `context.topic` is a chat this person sees,
then calls the worker's `ui_call {plugin, page, node, context, caller}`. The worker
looks the node up in what it holds (a contribution or a page node) and sends the
plugin the action name and `args` **as the plugin published them**, so a device
names a node and can't forge an action or its arguments; only `context` comes from
the app, checked by messaging. The plugin replies within 10 s (`ui_timeout`
otherwise, never resent); one call per node at a time (`ui_busy`). Replies:
`{notice?, on?}`.

## Security

- No plugin code runs in any app: pages are data drawn by the app's own pieces.
  Text is plain text, never Markdown or markup; images are icons or small data
  URLs drawn as images; links are app routes or `https:` after showing the host.
- Only supervised plugins publish; the worker bounds and validates everything,
  dropping fields it doesn't know.
- Actions are authorised as provider calls are: the person's own devices, the
  owning plugin alone answers, arguments fixed by the plugin, context checked by
  messaging. A shared chat's context reaches only plugins of the chat's viewer.
- Owner decisions stay the owner's: no element approves, answers, stops, or
  deletes for the plugin; the agent element's buttons are the app's own.
- Agent text in pages (titles, peeks, questions) is untrusted and shown as text.

## iOS

Same data, native views: a SwiftUI renderer maps `lanes` to a paged `TabView` on
iPhone and side-by-side columns on iPad, `list`/`sections` to `List`, `agent` to
the existing `AgentCard`, `filter_bar` to the existing chips and menus, tones to
Quiet's. The kit gets a generic `ui` module (in Rust, used by both apps): page
store, patch apply, facet filter and search, visible counts. Each app keeps only
its renderer. Moves animate by node key (`.id(key)` with `matchedGeometryEffect`).
Until then iOS keeps its native dashboard (decision below).

## Providers

One model: a provider is a contribution with an app element. Mapping:

| Today | In plugin UI |
|---|---|
| `set_providers` provider | contribution in slot `connections` with element `provider` (`name`, `description`, `icon`, `origin`, `state`, `flow`, `actions`, `items`, `confirm_off`), drawn exactly as today |
| `offers.project_source {label}` | contribution in slot `new_project`, `on: {action: "list"}` with the search box |
| `offers.git_host` | stays a worker-only declaration (not UI) |
| `items` rows with share switches (People) | slot `people`, element `toggle_row` |
| `provider_call` / `provider_take` / `provider_reply` | `ui_call` / `ui_take` / `ui_reply`; the same busy, timeout, never-resent rules |
| `providers` event every few seconds | the `ui` event, event-driven |

**This spike doesn't migrate providers**; it builds `ui_call` from the provider call
code so they share one path, and the next step moves GitHub, the worker's admin-given
providers, and claude-proxy's share items onto these slots and removes
`set_providers`' UI fields (no compatibility layer).

## Plan (after approval)

1. **Wire and worker**: `crates/protocol` `ui` types; `src/plugin_ui.rs` (contributions,
   pages, validation, node diff, patch log, `ui_call` sharing the provider call path);
   control-server methods and the `ui` topic; `docs/protocol.md`.
2. **Messaging**: `ui` in snapshot/welcome, `ui_open`/`ui_close`/`ui_action`, patch
   forwarding per connection, `features.plugin_ui`; `app-wire` types; `docs/app-protocol.md`.
3. **`plugins/dashboard`**: subscribes to agent changes, reads `overview` (debounced,
   plus every minute), builds the page above (the lanes and facets logic from
   `crates/kit/src/dashboard.rs`, the verdict, notices, next runs and today's tasks),
   publishes it and the `nav` contribution (`home`, `badge` = needing you). Shipped in
   `SHIPPED`, on by default in the example config.
4. **Kit**: generic `ui.rs` (store, patch, filter, counts) with wasm bindings.
5. **Web**: a renderer for every kind above, the `nav` and `chat_menu` slots, the
   lanes keyboard (arrows, Enter, `t`, `/`, 1–3, a, d), FLIP moves; remove
   `Dashboard.tsx`'s dashboard specifics and `kit/dashboard.ts`; the overview read
   stays only for project colours.
6. **Remove core dashboard code**: `crates/kit/src/dashboard.rs` and its wasm export.
7. **Tests**: worker unit tests (validation, diff, patch log, action lookup), kit
   tests (filter, team depth, counts), web unit tests per renderer kind; web e2e for
   dashboard parity on the mock (lanes, moves, filters, search, counts, open chat and
   terminal, New agent, answers, phone pager); `tests/plugin_ui.py`: an owned worker
   running the real `muxscope-dashboard` and messaging, a paired client opens the page,
   a fixture agent changes state and its card moves by patch, a chat_menu action of a
   scripted plugin round-trips; entries in `tests/map.toml`.
8. **Docs**: `docs/plugins.md` (writing a page, the dashboard plugin), `docs/dev/apps.md`.

## Decisions for the owner

- **iOS meanwhile**: iOS's dashboard calls the kit's `dashboard_lanes` today. Either
  keep that one function in the kit for iOS only until its renderer lands (recommended:
  no iOS change in this spike), or point iOS's native dashboard at the plugin's page
  through the new kit `ui` module now.
- **Home**: the plugin's `home: true` page becomes the desktop home; without the
  dashboard plugin, desktop home is the chat list.
- **Action arguments**: fixed by the plugin per node (recommended), or allow declared
  inputs (a text field's value) from the device in a later version.
