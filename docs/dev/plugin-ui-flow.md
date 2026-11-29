# Plugin UI: client state and data flow

What stays on a device and how a page travels, for [Plugin UI](plugin-ui.md).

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
  the provider calls' (`crates/plugins/src/calls.rs`). Everything ends with the plugin's connection.
- **Messaging** keeps each page some device has open once, the worker's nodes as text
  and a hash of each node as devices were sent it (its `agent` nodes made the app's),
  with its own `rev`; on the worker's `ui` event it makes again the nodes that changed,
  and every 2 s those that follow a chat (a todo, a chat linked), sending those whose hash
  differs; a device opening a page already held brings the others up to date first, and queues each patch to the
  connections with the page open, outside the replayed event log. It checks an action's
  `context.topic` is this person's chat and adds its `conversation_key`.
- **The app** applies patches with the kit (`ui::apply`), reopens on a gap, and treats a
  key as a node's identity: the same key elsewhere is the same node moved, which
  `animate: "move"` layouts animate (FLIP on the web, matched geometry on iOS, nothing in
  a terminal).
