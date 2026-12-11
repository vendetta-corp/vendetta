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
  their ids, sends held until answered, what changed for drawing, and the link's
  `Endpoints` (`Incoming::Endpoint`), which say what is out of reach.
- `apps/tui/src/chat/list.rs`: the chat list: the kit's tree, search, row hints, and lines.
- `apps/tui/src/chat/mod.rs`: `ChatView`: focus, keys, dialogs, and the panels;
  `Outcome` hands the chooser New agent, its screens, and a terminal pane.
- `apps/tui/src/chat/queue.rs`: the queue dialog (`Q`), as the apps': edit, move,
  remove, clear, resume, and what a restart dropped.
- `apps/tui/src/chat/editor.rs`: Alt+Shift+E, the message in the owner's editor: a 0600
  file under the runtime folder, gone once read back. `event_loop` runs it with the event
  stream dropped (its reader thread would take the editor's keys) and the screen restored.
- `apps/tui/src/chat/drafts.rs`: drafts kept across runs, by `fleet_key`, else
  conversation hash, else chat ID.
- `apps/tui/src/chat/{transcript,cards,composer,keymap,help}.rs`: the transcript, cards,
  composer, keys, and help drawn.
- `apps/tui/src/chat/{actions,reader,find,reading}.rs`: a message's actions, Read in
  full, find in the chat, and their keys on the view.
- `apps/tui/src/ui/chats.rs`: the switch between the agents and Chats, `o` on an agent,
  Ctrl+o to its pane, and New agent through the launch dialog.

## Behavior to preserve

- The chooser pairs once, as "Terminal on HOSTNAME", through the worker's
  `service_call {service: "app", method: "pair"}`, and keeps the token in
  `tui-app.json` in the state directory, mode 0600. It connects to the app it paired with,
  this worker's, and never moves to the coordinator's (owner, 2026-12-11). Each `snapshot`
  and `welcome` hands `self_worker` to the kit's `Endpoints::serving`: on a worker, other
  workers' chats are listed and read, read-only (`Model::unreachable`, the kit's
  `worker_unreachable` and `unreachable_note`): the note in the composer's place, no card
  buttons, Ctrl+X, queue, or own-message actions, and the menu's kit keep-list with no
  plugin items. A coordinator's pairing falls back to a worker while it is down and returns
  once a retry answers, reading the whole state again. With the app plugin off, Chats says
  so and sends nothing.
- A chat's worker shows by its icon (the kit's `worker_icon` over the `workers` list's
  `os` and `icon`) after its row's marks and before its name in the header: the built-in
  icon's Nerd Font glyph (`IconSet::worker`), an emoji as it is, else the name cut to 6.
  The chooser has no Settings → Workers: its Settings tab lists the worker's control-socket
  pages, while `workers set_icon` is an app-transport request.
- A send shows at once and goes again once after a dropped link; one still unanswered
  then fails. Only stop and interrupt are asked again; other requests settle as
  uncertain. A send to a starting agent goes to its queue.
- Opening a chat reads it. Long chats draw a window of the newest messages; older ones
  are asked for only past the top.
- A chat whose history read failed (its topic's `history`) shows "Couldn't load this
  chat's history" with Ctrl+R Retry (`retryHistory`, which sends `retry_history`) above
  any messages, never an empty chat; "Loading history…" while retrying.
- The transcript runs the panel's width less 2 columns each side (the left 2 are the selection gutter); `[tui] chat_width` (`TranscriptView::cap`) caps it, centered.
  Replies paint no backgrounds; quotes are a dim bar and
  muted text, inline code a peach foreground. Italic is kept to Markdown emphasis and
  voice transcripts, and dropped when `TERM` starts `screen`: tmux draws italic there
  reversed, as boxes. An agent's reply carries its name and time above it.
- The owner's messages sit left under "You", time, and receipt (owner, 2026-12-04),
  on a `RAISED` block (grey 236 in 256-color tmux) 1 column wider each side; replies
  have no background.
- A team update (origin `worker`, name "Team update") is a card drawn from
  `team::entries` over the kit's shown text: a row per member, its quote open; Enter
  folds it to its first line (`unfolded` holds folded team updates).
- The transcript is drawn again only when its chat changes, or when a clock it shows
  (the working row's time, a running timer) next reads differently (`changes_at`):
  the clocks count each second with no frame or key.
- Attachments (`attach.rs`, `attaching.rs`, `model/outgoing.rs`): a bracketed paste whose
  every word is an absolute path, `~/` path, or `file://` URI of a file attaches those files;
  Ctrl+V (`pasteImage`) reads the clipboard off the loop (`wl-paste`, `xclip`, `osascript`:
  files it names, else an image kept 0600 under `$XDG_RUNTIME_DIR/vendetta-tui/clipboard-PID`,
  else its text, typed); Ctrl+F (`attachFile`) is the path prompt. Kinds and limits follow
  `docs/app-protocol.md` and the web's `upload.ts`: JPEG/PNG/WebP up to 8 MiB are photos,
  MP4/QuickTime videos, the rest files; videos and files over 20 MiB (or past 32 MiB inline
  together) upload first, at most 4. The local copy shows at once; uploads resume with
  `upload_start` after a dropped link and are cancelled once the send is taken or refused.
  Attachments cannot be queued.
- Enter on a message with attachments opens each: a local copy as it is, a video or a file
  too large to fetch through its `media` URL, anything else fetched to a 0600 file under
  `open-PID`, then `xdg-open` (`open` on macOS; `VENDETTA_TUI_OPENER` in tests). Both
  folders go when the chooser leaves.
- Photos and photo chips draw inline through Kitty graphics (`images.rs`) when
  `graphics::Graphics::detect` finds Kitty, or tmux passing through to it: decoded off the
  loop (PNG, JPEG via `zune-jpeg`, WebP), shrunk to 480 px, sent once as a `U=1` virtual
  placement, and drawn as Unicode placeholder cells. Elsewhere, and in a panel narrower than
  the image, they are their 🖼 line.
- Each chat's unsent draft, with the message it replies to and what it names with @, is
  kept in `tui-drafts.json` in the state directory, mode 0600, as the apps keep theirs on the device: written while typing (at most every
  2 s), on leaving a chat, and as the chooser closes; a send drops it. Only the owner's
  own unsent text goes there: the owner's unsent TUI drafts are the exception to never
  persisting prompts or messages (`tui-drafts.json`, 0600, owner 2026-12-03). Another
  chat's draft shows on its row as "Draft: …", unless it waits on a question or approval.
- Keys (`keymap.rs`): `[tui.keys.chat]` by the kit's action IDs and the terminal's own
  (`TERMINAL`). A key two actions take, or 1–9, is refused when the config loads, so
  `vendetta tui check` refuses it too. Moving actions (`ChatAction::moves`) never act in
  the message box, whose editing chords keep their meaning; the open chat's footer is
  built from the bindings (`chat_hints`).
- The chooser asks for modified keys (`CSI > 4;2 m`). tmux's `extended-keys-format
  xterm` sends them as `CSI 27;…~`, which upstream crossterm 0.29 drops; the patched
  copy in `third_party/crossterm` (`PATCHES.md`) reads it.
- Two Escapes read in one chunk are two Escapes: crossterm is patched for it
  (`third_party/crossterm/PATCHES.md`; upstream drops the second). One that comes as
  Alt+Esc, as tmux may send a quick Esc Esc, `event_loop::escapes` makes two again
  everywhere but a pane being typed into, so Esc Esc leaves the box and the chat.
- `@` in the message box offers the apps' mentions: the Master, each chat with its
  project, then open tasks (a `tasks` request, once a connection, after the first @);
  Tab or Enter names one, and the send or queue carries `mentions` for the ones the
  text still names (`mentions::references`). Before them: a shared chat's people
  (`notes people`, once per open after the first @; `Model::people`), then the message's
  photos (`@Photo N` by place; removing a chip runs `photo_removed`). Naming a person
  (`people_named`) shows `NOTE_WARNING` and Enter sends `notes add`: text only, no reply,
  never queued; the box empties on its `notes_result`.
- A toast on the bottom line goes after 4 s, a warning after 9 s, as the apps'.
- The transcript marks each day it crosses (`day_divider`) and names a run of one
  sender's messages once (the kit's `rows::same_run`). Web links carry their target
  in their span's underline colour (`markdown::link_of`) until `transcript` reads it
  off into `links`; the view makes them OSC 8 hyperlinks a cell at a time.
- Selection after a scroll starts from the messages on screen. The wheel scrolls the
  transcript or moves the list, in Chats and in the preview's chat.
- `.` (`actions.rs`), Shift+C, Read in full (`reader.rs`, the mouse left to the
  terminal while it shows), and `f` (`find.rs`: every held message, unfolded) are
  wired in `reading.rs`. Copying is OSC 52 (`crate::clipboard`). A link opens only
  where `actions::opens_here`: not over SSH. On the owner's own message
  (`actions::own_entries`), as the apps' menu: Send now (`n:now`, while the agent
  works) and Cancel (`n:cancel`, while `cancellable`) on a waiting one, Send again on a
  failed or refused one (`Model::can_send_again`; a failed one under its client ID) with
  its reply, files, and mentions: the newest `SENDS_KEPT` sends keep their files (clipboard
  copies too) and mentions in memory (`resendable`), for a send a restart lost too (`send_lost_again`); a refused one from before a restart
  names what the kit read from its references block (`Message::mentions`), files not
  held offering only Discard. Discard on a failed one. An open menu follows its message
  (`refresh_menu`): rebuilt on each change, closed once the message is gone.
- With nothing to connect to (the app plugin off, the worker down or starting, a
  refused pairing), Chats reads where to connect again every 5 s and on Ctrl+r,
  in the owner's words, never a refusal's codes.
- A chat's row ends with its age, and says its last words (the kit's `row_preview`) on a
  second line when every row fits so, otherwise after its title; nothing while it needs
  the owner, whose state says it, or while its line shows a draft.
- Beside the list with no chat open, the keys to open one; an open chat with nothing yet
  says "No messages yet · Send a prompt to start.", or that its worker can't be reached,
  in the apps' words.
- The top line counts the chats needing the owner and the others' unread replies. The
  footer's keys give way from its end, `? keys` last, which always shows.
- Tab and Shift+Tab (the kit's `nextWaiting`, `previousWaiting`) open the next chat
  needing the owner by `waiting::next`, over every chat of the layout whatever the search
  shows: a question or approval, then an unread finished turn, then any unread; never a
  muted chat's unread. With none, "Nothing else needs you."
- Ctrl+o opens an agent in one of this machine's terminals; one in a sandbox, shared, or
  on another worker shows in the switcher, selected, its screen read-only in the preview;
  one in no pane anywhere says where it runs.

## Validation

`cargo nextest run -p vendetta-tui chat`: the model and view fed `fixtures/app` frames,
and the link against a test WebSocket server. `VENDETTA_TUI_APP_URL` and
`VENDETTA_TUI_APP_TOKEN` point Chats at a given app endpoint and token, skipping the
worker and pairing, for live tests.

Changes here also run `python3 tests/tmux_chats.py`: the chooser in an owned tmux server
pairs through the worker, lists, opens, sends to, and follows omp stand-ins (Working, a
reply mid-turn, and the turn's end each drawn within `VENDETTA_TEST_TMUX_CHATS_LIVE_MS` of
the app frame a second connection gets, and `VENDETTA_TEST_TMUX_CHATS_EVENT_MS` of the
agent writing it; the working clock counting up), queues to one
while it works, searches, renames, and deletes, refused while the agent works. Behind the
real app plugin, a stand-in worker's agents ask a question, wait on an approval, take an
interrupt (the header reads Stopping until it is answered), and hold 300 messages, drawn
within `VENDETTA_TEST_TMUX_CHATS_OPEN_MS` and paged back to the first with `older`. Endpoint and fleet changes run
`python3 tests/tmux_chats_fleet.py`: a linked worker's `app_url`, and the chooser on it
opening and messaging another worker's chat on the coordinator's app.
