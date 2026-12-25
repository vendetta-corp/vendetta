# Chooser: Chats

The Chats view (Ctrl+g, `--chats`, `[tui] start = "chats"`) is a client of the app plugin's WebSocket transport and wire (`crates/app-wire`), as the web and iOS apps are. Chat logic the apps share goes into the kit (`crates/kit`) as pure Rust with tests, never into `apps/tui`; only drawing and keys are the chooser's. Files: `apps/tui/src/chat/`, and `apps/tui/src/ui/chats.rs` for switching between agents and Chats.

## Behavior to preserve

### Link and sends

- Pairs once, as "Terminal on HOSTNAME", through the worker's `service_call {service: "app", method: "pair"}`; the token is kept in `tui-app.json` (state directory, 0600) and the chooser connects only there. A coordinator pairing falls back to workers while it is down. App plugin off: Chats says so.
- An unreachable worker's chat (`Model::unreachable`, from the kit's `Endpoints`) is read-only: `unreachable_note`, no buttons, Ctrl+X, queue, own-message or plugin actions.
- With nothing to connect to, Chats retries every 5 s and on Ctrl+r, and says why in plain words, never a refusal's codes.
- A send shows at once and goes again once after a dropped link; still unanswered, it fails. Only stop and interrupt are asked again; other requests settle as uncertain. A send to a starting agent goes to its queue. Attachments cannot be queued.
- A failed history read shows "Couldn't load this chat's history" with Ctrl+R Retry (`retry_history`) above any messages, never an empty chat.
- A start in progress or failed (`Topic::start`) shows between the transcript and the message box in the kit's words (`start_view`); a failed one that can be retried takes Ctrl+R before a failed history does, and Retry start in its menu.
- A chat on a run has the run's glyph where others have their worker's icon (`Model::mark`), its name alone where fonts lack it; a start finds its place by `start_place`.
- Opening a chat reads it. Long chats draw the newest window; older messages are asked for only past the top, or as a chat holding none of its own opens (`ask_newest`).

### Drafts (privacy)

- The owner's own unsent drafts are the one exception to never persisting prompts or messages: `tui-drafts.json`, state directory, 0600, with the reply target and @-names. Written while typing (at most every 2 s), on leaving a chat, and on close; a send drops it. Nothing else is written there.
- The Alt+Shift+E editor file and attachment temp files (clipboard images, opened media) are 0600 under the runtime folder, removed once read or when the chooser leaves. `event_loop` runs the editor with the event stream dropped (its reader thread would steal the editor's keys).
- Another chat's draft shows on its row as "Draft: …", unless it waits on a question or approval.

### Transcript

- Width: the panel less 2 columns each side (left 2 are the selection gutter), capped and centered by `[tui] chat_width`.
- Replies paint no background; the owner's messages sit left under "You", time, and receipt on a `RAISED` block 1 column wider each side. Agent replies carry name and time above.
- Italic only for Markdown emphasis and voice transcripts, and dropped when `TERM` starts with `screen` (tmux draws it reversed).
- Redraw only when the chat changes or a shown clock next reads differently (`changes_at`); clocks tick each second without frames or keys.
- A team update (origin `worker`, "Team update") is a card from `team::entries`; Enter folds it to its first line.
- Photos draw inline through Kitty graphics (`images.rs`) when Kitty is found directly or through tmux passthrough; elsewhere, or when the panel is narrower than the image, a 🖼 line. Decode off the loop.
- Links are OSC 8; a link opens only where `actions::opens_here` (not over SSH). Copying is OSC 52.

### Attachments

- A bracketed paste whose every word is an absolute path, `~/` path, or `file://` URI attaches those files. Ctrl+V reads the clipboard off the loop: files named, else an image, else text typed. Ctrl+F prompts for a path.
- Kinds and limits follow `docs/app-protocol.md` and web's `upload.ts`; change them together. The local copy shows at once; uploads resume with `upload_start` after a dropped link and are cancelled once the send is taken or refused.
- Enter on a message with attachments opens each through `xdg-open` (`open` on macOS; `VENDETTA_TUI_OPENER` in tests).

### Keys

- `[tui.keys.chat]` binds by the kit's action IDs. A key two actions take, or 1–9, is refused at config load (so `vendetta tui check` refuses it). Moving actions never act in the message box, whose editing chords keep their meaning. The footer comes from the bindings.
- The chooser asks for modified keys (`CSI > 4;2 m`). tmux's `extended-keys-format xterm` sends `CSI 27;…~`, and two Escapes in one read must stay two: both need the patched crossterm in `third_party/crossterm` (`PATCHES.md`). An Alt+Esc (tmux's quick Esc Esc) becomes two Escapes everywhere but a pane being typed into (`event_loop::escapes`).
- `@` offers the apps' mentions (a shared chat's people, the message's photos, agents by the kit's `mentions::agents`, open tasks); the send carries `mentions` only for names the text still holds. Naming a person warns (`NOTE_WARNING`) and Enter sends `notes add`: text only, no reply, never queued.
- Tab/Shift+Tab open the next chat needing the owner by `waiting::next` over every chat, whatever the search shows: `waits_on_owner`, then unread finished turn, then any unread; never a muted chat's unread. None: "Nothing else needs you."
- Own-message actions match the apps' menu: Send now and Cancel on a waiting one; Send again (with reply, files, mentions) and Discard on a failed or refused one. Only the newest `SENDS_KEPT` sends keep their files and mentions, in memory only; a refused send from before a restart without held files offers only Discard. An open menu follows its message and closes when it is gone.
- Toasts go after 4 s, warnings after 9 s, as the apps'.
- Ctrl+o opens an agent in one of this machine's terminals; one in a sandbox, shared, or on another worker shows read-only in the preview; one in no pane says where it runs.

### List

- A row ends with its age and shows its last words (`row_preview`) on a second line when every row fits, else after the title; nothing while it needs the owner or shows a draft.
- The top line counts chats needing the owner and others' unread replies. Footer keys drop from the end; `? keys` always shows.

## Validation

`cargo nextest run -p vendetta-tui chat`. `VENDETTA_TUI_APP_URL` and `VENDETTA_TUI_APP_TOKEN` point Chats at a given endpoint and token, skipping the worker and pairing, for live tests. Changes here also run `tests/tmux_chats.py`; endpoint and fleet changes `tests/tmux_chats_fleet.py`.
