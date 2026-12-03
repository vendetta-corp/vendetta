# Chooser: Chats

The chooser's Chats view (Ctrl+g, `vendetta tui --chats`, `[tui] start = "chats"`) is a
client of the app plugin's WebSocket transport and wire (`crates/app-wire`), as the web
and iOS apps are. Its model is the kit (`crates/kit`): `chat::Chat`, `tree`, `rows`,
`connect`, `start`, `stop`, `words`. Chat logic the apps share goes into the kit as pure
Rust with tests, never into `apps/tui`; only drawing and keys are the chooser's own.

## Files

- `apps/tui/src/chat/session.rs`: the link: pairing, the saved device, the endpoint,
  `hello`, inflating frames, pings, backoff, and the fleet's workers (`connect::Endpoints`).
- `apps/tui/src/chat/model.rs`: the kit's `Chat` fed the link's frames; requests with
  their ids, sends held until answered, and what changed for drawing.
- `apps/tui/src/chat/list.rs`: the chat list: the kit's tree, search, row hints, and lines.
- `apps/tui/src/chat/mod.rs`: `ChatView`: focus, keys, dialogs, and the panels;
  `Outcome` hands the chooser New agent, its screens, and a terminal pane.
- `apps/tui/src/chat/queue.rs`: the queue dialog (`Q`), as the apps': edit, move,
  remove, clear, resume, and what a restart dropped.
- `apps/tui/src/chat/drafts.rs`: drafts kept across runs, by `fleet_key`, else
  conversation hash, else chat ID.
- `apps/tui/src/chat/{transcript,cards,composer,keymap,help}.rs`: the transcript, cards,
  composer, keys, and help drawn.
- `apps/tui/src/ui/chats.rs`: the switch between the agents and Chats, `o` on an agent,
  Ctrl+o to its pane, and New agent through the launch dialog.

## Behavior to preserve

- The chooser pairs once, as "Terminal on HOSTNAME", through the worker's
  `service_call {service: "app", method: "pair"}`, and keeps the token in
  `tui-app.json` in the state directory, mode 0600. A linked worker's chooser talks to the
  coordinator's app (`coordinator_status.app_url`), others to the local one. A first
  pairing, made with this worker, moves to the coordinator's app once paired; its refusals
  there are tried again for a minute, while the coordinator adopts the device. With the
  app plugin off, Chats says so and sends nothing.
- A send shows at once and goes again once after a dropped link; one still unanswered
  then fails. Only stop and interrupt are asked again; other requests settle as
  uncertain. A send to a starting agent goes to its queue.
- Opening a chat reads it. Long chats draw a window of the newest messages; older ones
  are asked for only past the top.
- A chat whose history read failed (its topic's `history`) shows "Couldn't load this
  chat's history" with Ctrl+R Retry (`retryHistory`, which sends `retry_history`) above
  any messages, never an empty chat; "Loading history…" while retrying.
- The transcript runs at most `READING` (104) columns, centered in a wider panel.
  It paints no backgrounds, so light terminals read it too; quotes are a dim bar and
  muted text, inline code a peach foreground. Italic is kept to Markdown emphasis and
  voice transcripts, and dropped when `TERM` starts `screen`: tmux draws italic there
  reversed, as boxes. An agent's reply carries its name and time above it.
- A team update (origin `worker`, name "Team update") is a card drawn from
  `team::entries` over the kit's shown text: a row per member, its quote's first line
  until Enter opens it (`unfolded`).
- Each chat's unsent draft is kept in `tui-drafts.json` in the state directory, mode
  0600, as the apps keep theirs on the device: written while typing (at most every
  2 s), on leaving a chat, and as the chooser closes; a send drops it. Only the owner's
  own unsent text goes there. Another chat's draft shows on its row as "Draft: …",
  unless it waits on a question or approval.
- The chooser asks for modified keys (`CSI > 4;2 m`) except in a tmux whose
  `extended-keys-format` is `xterm`: crossterm drops its `CSI 27;…~` keys, Alt+Enter
  and Ctrl+J among them.
- `@` in the message box offers the apps' mentions: the Master, each chat with its
  project, then open tasks (a `tasks` request, once a connection, after the first @);
  Tab or Enter names one, and the send or queue carries `mentions` for the ones the
  text still names (`mentions::references`). People and photos are the apps' only.
- A toast on the bottom line goes after 4 s, a warning after 9 s, as the apps'.
- Ctrl+o opens only an agent in one of this machine's terminals; one on another worker
  says where it runs.

## Validation

`cargo nextest run -p vendetta-tui chat`: the model and view fed `fixtures/app` frames,
and the link against a test WebSocket server. `VENDETTA_TUI_APP_URL` and
`VENDETTA_TUI_APP_TOKEN` point Chats at a given app endpoint and token, skipping the
worker and pairing, for live tests.

Changes here also run `python3 tests/tmux_chats.py`: the chooser in an owned tmux server
pairs through the worker, lists, opens, sends to, and follows omp stand-ins, queues to one
while it works, searches, renames, and deletes, refused while the agent works. Behind the
real app plugin, a stand-in worker's agents ask a question, wait on an approval, take an
interrupt (the header reads Stopping until it is answered), and hold 300 messages, drawn
within `VENDETTA_TEST_TMUX_CHATS_OPEN_MS` and paged back to the first with `older`. Endpoint and fleet changes run
`python3 tests/tmux_chats_fleet.py`: a linked worker's `app_url`, and the chooser on it
opening and messaging another worker's chat on the coordinator's app.
