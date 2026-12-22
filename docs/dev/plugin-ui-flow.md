# Plugin UI: client state and data flow

## Client state

Filters (`{facets, query}`), focus, scroll, the open lane, open trees, and cards answered
here stay on the device, per page, and never reach the plugin. The kit holds filtering
(`ui::visible`) and patching (`ui::apply`) for every app:

- `facets`: passes when, for each facet with picks, its values meet them.
- `only`: passes only while each named facet has one of its values picked; those facets
  are judged by `only` alone.
- `search`: passes when the query is empty or found (folding search) in one of its texts.
- `put_away {snoozed: [keys], settled: [keys]}` (a `row`, from messaging): the kit words it by those
  that pass otherwise (`lines` in its layout), and hides it when none does.

## Data flow

```
plugin --ui_set_page--> worker --ui event--> messaging --ui_page/ui_patch--> app
app --ui_action--> messaging --ui_call--> worker --ui_call event--> plugin
```

Methods and frames: [protocol](../protocol.md#plugin-ui), [app
protocol](../app-protocol.md#plugin-ui).

- **Plugin**: always sends the whole page; never diffs.
- **Worker**: checks bounds and structure, never kinds; diffs by node key; keeps 64
  patches by `rev`. `ui_call` takes `on.action`/`on.args` from what the plugin published,
  so a caller names a node and can't forge an action or arguments. Calls share the
  provider call registry (`crates/plugins/src/calls.rs`). All of a plugin's UI ends with
  its connection.
- **Messaging**: holds each page some device has open once, with a hash per node as sent
  and its own `rev`. On a `ui` event it rebuilds changed nodes (its `agent` nodes made the
  app's), and every 2 s those that follow a chat (at once as one is put away or back), sending only changed
  hashes. A device opening a held page brings the others up to date first. Patches go to
  connections with the page open, outside the replayed event log. Checks
  `context.topic` is this person's chat and adds `conversation_key`.
- **App**: applies patches with the kit, reopens on a gap. A key is a node's identity: the
  same key elsewhere is a move, animated under `animate: "move"` (FLIP on web, matched
  geometry on iOS, none in a terminal).
