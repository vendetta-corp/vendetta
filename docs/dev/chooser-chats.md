# Chooser: Chats

The Chats view (Ctrl+g, `--chats`, `[tui] start = "chats"`) is a client of the app plugin's WebSocket (`crates/app-wire`). Chat logic the apps share goes into the kit (`crates/kit`) with tests, never into `apps/tui`; only drawing and keys are the chooser's. Files: `apps/tui/src/chat/`, `apps/tui/src/ui/chats.rs`.

## Behavior to preserve

### Link and sends

- Pairs once, as "Terminal on HOSTNAME", through this worker's `service_call {service: "app", method: "pair"}`; the token is kept in `tui-app.json` (state directory, 0600) and every computer of the owner's takes it. `hosts.rs`: `--host` for that run, else the last pick (`chats_host` in `chooser.json`), else the coordinator if it runs an app, else this worker's. None is ever left, the others only offered, once; a worker that isn't running is said, never taken for having no coordinator. App plugin off: Chats says so.
- Every linked worker's chat takes the same input.
- An unreachable worker's chat (`Model::unreachable`, from the kit's `Endpoints`) is read-only: `unreachable_note`, no buttons, Ctrl+X, queue, own-message or plugin actions.
- With nothing to connect to, Chats retries every 5 s and on Ctrl+r, and says why in plain words, no codes.
- A send shows at once and goes at each connection until the kit sees it arrive (`chat/held.rs`). Of other requests only stop, interrupt and queue changes are asked again; the rest settle as uncertain. A send to a starting agent waits here until it is ready; a refused queue `add` puts its text back in the message box. Attachments cannot be queued. A computer left for another keeps its `ChatView` (`App::chats_left`) and sends when chosen again.
- A chat the log has nothing of says why (`lacks`) above any messages, never an empty chat.
- The open chat is read only while looked at (`presence.rs`). Long chats draw the newest window; older messages are asked for past the top, or as a chat holding none opens (`ask_newest`).
- A chat with `log` draws its rows and what came live (`model/live.rs`), asking only while on screen.

### Drafts (privacy)

- The owner's own unsent drafts are the one exception to never persisting prompts or messages: `tui-drafts.json` (`tui-drafts-ID.json` for another computer: apps number chats on their own), state directory, 0600, with the reply target and @-names. Written while typing (at most every 2 s), on leaving a chat, and on close; a send drops it. So are their messages the server never had: `tui-waiting/` (`waiting.rs`), one 0600 file each, gone as it is written, its clipboard images a day later; its lock keeps a second chooser from sending it. Nothing else goes there.
- The Alt+Shift+E and attachment temp files (clipboard images, opened media) are 0600 under the runtime folder, removed once read or when the chooser leaves. `event_loop` runs the editor with the event stream dropped (its reader thread would steal the editor's keys).
- A draft shows on its chat's row as "Draft: …", unless that waits on a question or approval.

### Transcript

- Width: the panel less 2 columns each side (left 2 are the selection gutter), capped and centered by `[tui] chat_width`.
- Replies paint no background; the owner's messages sit left under "You", time, and receipt on a `RAISED` block 1 column wider each side. Agent replies carry name and time above.
- Italic only for Markdown emphasis and voice transcripts, and dropped when `TERM` starts with `screen` (tmux draws it reversed).
- Redraw only when the chat changes or a shown clock next reads differently (`changes_at`); clocks tick each second without frames or keys.
- A team update (origin `worker`, "Team update") is a card from `team::entries`; Enter folds it to its first line.
- Photos draw inline through Kitty graphics (`images.rs`), found directly or through tmux passthrough; elsewhere, or wider than the panel, as a 🖼 line. Decode off the loop.
- Links are OSC 8; a link opens only where `actions::opens_here` (not over SSH). Copying is OSC 52.

### Attachments

- A bracketed paste whose every word is an absolute path, `~/` path, or `file://` URI attaches those files. Ctrl+V reads the clipboard off the loop: files named, else an image, else text typed. Ctrl+F prompts for a path.
- Kinds and limits follow `docs/app-protocol.md` and web's `upload.ts`; change them together. The local copy shows at once; uploads resume with `upload_start` after a dropped link and are cancelled once the send is taken or refused.
- Enter on a message with attachments opens each through `xdg-open` (`open` on macOS; `VENDETTA_TUI_OPENER` in tests).

### Keys

- `[tui.keys.chat]` binds by the kit's action IDs. A key two actions take, or 1–9, is refused at config load (so `vendetta tui check` refuses it). Moving actions never act in the message box, whose editing chords keep their meaning.
- Modified keys are asked for (`CSI > 4;2 m`). tmux's `extended-keys-format xterm` sends `CSI 27;…~`, and two Escapes in one read must stay two: both need the patched crossterm in `third_party/crossterm` (`PATCHES.md`). An Alt+Esc (tmux's quick Esc Esc) becomes two Escapes but in a pane being typed into (`event_loop::escapes`).
- `@` offers the apps' mentions (a shared chat's people, the message's photos, then the kit's `mention_menu`: chats and open tasks under a bar of projects, which Shift+Tab and Shift+← → choose from; Tab or Enter on "N older and ended" opens them, on "N more in All" chooses All); the send carries `mentions` only for names the text still holds. Naming a person warns (`NOTE_WARNING`) and Enter sends `notes add`: text only, no reply, never queued.
- Tab/Shift+Tab open the next chat needing the owner by `waiting::next` over every chat, whatever the search shows: `waits_on_owner`, then unread finished turn, then any unread; never a muted chat's unread. None: "Nothing else needs you."
- Own-message actions match the apps' menu: Send now and Cancel on a waiting one; Send again (with reply, files, mentions) and Discard on a failed or refused one. The newest `SENDS_KEPT` alone keep files and mentions, in memory; one refused before a restart, its files not held, offers only Discard. An open menu follows its message and closes with it.
- Ctrl+o opens an agent in one of this machine's terminals; one in a sandbox, shared, or on another worker shows read-only in the preview; one in no pane says where it runs.

### Group chats

- Behind `features.groups` as the server says it: off, no row, key, choice or help names one. Who is asked, what an ask says and what can be done about it, and who can join are the kit's (`crates/kit/src/group.rs`); `chat/group.rs` draws and takes the keys.
- No key is a group's own: `.` on a message (with none selected, on the newest ask something can be done about) lets an agent answer, resends, or takes an ask back; Ctrl+X stops the group and never asks to end an agent; Alt+. → Agents and people adds, names, stops and takes out, or for a person only shows; Leave group… is theirs in the same menu; New agent's Type makes one (`n`).
- A member's question or approval is its own chat's card, drawn under the message that asked it and pressed there. A choice answered in words opens that chat.
- While several members' cards wait, digits and Always allow answer only the selected card, and only that one shows its keys: the newest may stand above the one just read.
- A group has no queue, terminal, slash commands, jobs or usage, and no "Working" line: what it is at stands over the message box.
- Over the message box, before the message goes: that it asks nobody, or that the group can't be reached and the message waits.

### List

- A row ends with its age; its last words (`row_preview`) take a second line when every row fits, else follow the title; none while it needs the owner or shows a draft.
- The top line counts chats needing the owner and others' unread replies.
- A group's row says who in it asks the owner, else, at rest, who is in it.
- All chats (`saved.rs`) reads the same `LogBook`, in memory only, and lays out only what shows.

## Validation

`cargo nextest run -p vendetta-tui chat`. `VENDETTA_TUI_APP_URL` and `VENDETTA_TUI_APP_TOKEN` point Chats at an endpoint and token, without worker or pairing.
