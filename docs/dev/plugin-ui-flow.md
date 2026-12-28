# Plugin UI: client state and data flow

## Client state

Filters (`{facets, query}`), focus, scroll, the open lane, open trees, and cards answered
here stay on the device, per page, and never reach the plugin. The kit holds filtering
(`ui::visible`) and patching (`ui::apply`) for every app:

- `facets`, `search`: the public reference; search folds.
- `only`: the facets it names are judged by `only` alone.
- `put_away {snoozed: [keys], settled: [keys]}` (a `row`, from messaging): the kit words it by those
  that pass otherwise (`lines` in its layout), and hides it when none does.

## Data flow

Methods and frames: [protocol](../protocol.md#plugin-ui), [app
protocol](../app-protocol.md#plugin-ui).

- **Worker**: checks bounds and structure, never kinds. Calls share the provider call
  registry (`crates/plugins/src/calls.rs`).
- **Messaging**: holds each page some device has open once, with a hash per node as sent
  and its own `rev`. On a `ui` event it rebuilds changed nodes (its `agent` nodes made the
  app's), and every 2 s those that follow a chat (at once as one is put away or back), sending only changed
  hashes. A device opening a held page brings the others up to date first. Patches go to
  connections with the page open, outside the replayed event log. Checks
  `context.topic` is this person's chat and adds `conversation_key`.
- **App**: applies patches with the kit, reopens on a gap. A move is animated under `animate: "move"` (FLIP on web, matched
  geometry on iOS, none in a terminal).
