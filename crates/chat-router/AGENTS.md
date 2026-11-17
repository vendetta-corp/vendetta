# Chat router

Rules for `crates/chat-router`: routing between agents and one chat platform, its checkpoints, and the `Transport` trait each platform implements. The chat plugins (`plugins/telegram`, `plugins/discord`, `plugins/app`) each run it; its rules below hold for every platform. `src/plugin.rs`: what their binaries share.

## Files

- `src/transport.rs` (re-exported at the crate root): the `Transport` trait, the owner's input as the router reads it, rendered messages, `StatusDrawing` for platforms with native status, and the settings and limits every platform shares. What differs by platform is a `Transport` method, never a platform name; checkpoints name their platform.
- `src/run.rs`: each platform's router on its own thread: connecting, subscribing, the event pump, ticks under the heartbeat, and reconnecting with a fresh router.
- `src/router.rs` holds the router's state and loop; each owner input goes through `src/input.rs`'s stages in order (callbacks, slash commands, target conversation, exact agent with its guards, guarded submission), and areas of the router sit in their own `#[path]` files beside it: `targets.rs` (discovery, the Master, the exact agent), `asking.rs` (todos, questions, approvals), `running.rs` (progress and draining replies), `progress.rs` (Progress), `status.rs` (status cards and the dashboard), `voice.rs` (voice notes and marked sends), `topics.rs` (adopting, renaming, archiving, history), and `reset.rs` (/new, /delete, /stop, and confirmed deletions).
- `src/router/harness.rs`: the scripted worker (`Harness`) and fake transport. With the `testing` feature, each plugin's `src/router_tests/` use it over their own transport, reaching internals only via `src/testing.rs`. Tests: `src/router/tests/`.

## Behavior to preserve

These rules are the owner's: change them only when asked, and add new ones here, not to the root `AGENTS.md`.

### Transport and topics

The router beats its 90 s watch before each bounded step; none blocks past 60 s,
and long work (transcription, read-aloud) runs on its own threads.

Messaging is a plugin process supervised by the existing notification worker,
never a separate daemon or an OMP Telegram plugin; it reaches agents only through
the control socket. Route all six recognized providers with exact identity.
Master is an optional agent role, not the owner of the transport. Preserve topic
IDs, cursors, owner pinning, private metadata, and uncertain-delivery checkpoints.
Private-chat topic archive/resume is local routing state: preserve the topic
and never call Telegram's supergroup-only close/reopen methods.
Create new OMP/Codex/Claude topics only after a conversation ID is known; unidentified
processes must not create orphan topics or duplicates during identity loss.
A chat the platform opened for a new agent before it started (the app's Create, owner
request 2026-11-18: open the chat at once) is the one exception: `Transport::opened_for`
binds the agent there once discovered, matched exactly by its launch's server, pane,
provider, and process or conversation key, never by name or folder, and holds adoption
only while that launch has no receipt yet.
Preserve existing bindings and process-only provider promotion. Never merge
distinct conversations by project/title.
Telegram topic status symbols lead the name and use observed agent state, not
terminal title markers. Completion updates readiness without another owner
message or a redundant idle/input notice; archived Telegram titles must lose
their running marker. Discord channel names stay stable after creation.
Discord status lives in pinned native cards and a project-grouped control
dashboard. Keep display receipts independent of input/reply checkpoints,
reconcile known messages by exact bot-message ID, and never replay uncertain
message creation. Preserve all entries across bounded dashboard pages.
Refresh is read-only, including blocked/approval/exited states. Stop buttons
bind to the exact card and process, revalidate identity/questions/approvals,
and use the existing durable interrupt path; never terminate or approve.

### Prompts

Text, voice, and photo prompts use normal submission while idle, ready, or
running, never a separate automatic interrupt. Preserve question, approval,
identity, ambiguity, and uncertain-delivery guards through final submission.
Refusals for an open question show its card; state changes sync at once.

### Deletion and stop

Agent/topic deletion is authorized by an owner-confirmed /delete in its bound
topic, Vendetta deletion confirmed locally with the affected conversations and
Telegram topics listed, or `delete_agent`: an app's confirmed Delete or a
manager's of its own member, never a kept agent or one working, asking, or
awaiting approval; one SIGTERM once idle, confirmed exit, then that same path.
The owner's enabled `[auto_delete]`
also authorizes deleting exited conversations' history entries, app chats,
Telegram topics, and Discord channels, through that same path; it never ends a
process or touches a file, and authorizes nothing else. Removing a container project, its
plan listing each of its conversations (one that runs as stopping), authorizes deleting
them through that same path once its machine is gone. Telegram /delete presents Yes/No
controls bound to the exact owner, destination, conversation, and process.
Acknowledge the selection and disable resolved controls; stale confirmations
must never affect a replacement agent. Pin the process with pidfd, revalidate
identity, send SIGTERM once, and require confirmed exit before deleting the
topic. Preserve unrelated processes, shells, and conversation files; direct-exec
panes may end naturally. The /stop command gracefully terminates only the exact
agent process while preserving its saved conversation and Telegram topic.
Ordinary process exit, crashes, and /stop leave exited conversations restorable.
Never infer termination or topic-deletion authority from Telegram errors,
native topic deletion, or process disappearance. Keep deletion tombstones and
uncertain shutdown/delete intents across restarts; never recreate deleted
topics or replay uncertain operations. A deleted conversation resumed by a new
process, the deleted one confirmed exited, gets a new topic in its binding's place. Fences and notice intents still
uncertain after 15 minutes retire without replay, with an audit receipt and
an owner notice; an uncertain deletion settles as deleted.

### Prompt receipts

An accepted prompt's receipt (waiting, read, dropped) marks the owner's message;
a dropped one is told, never resent: only the owner's Resend sends it again.
Never replay uncertain mutations, or approve a provider dialog but on the owner's
press of its exact app buttons, forgotten before the answer goes out. Test with owned
agents and synthetic Bot API credentials; never send test inputs to user agents.

### Voice, replies, and images in

Voice transcription is transport-independent and opt-in. Download only for an
authorized exact idle, ready, or running target with no question or approval;
revalidate after transcription. Spoken commands are literal prompts, never bot
commands or question answers. Keep audio/transcripts out of checkpoints and
persistent files, bound bytes/duration/deadlines, and never retry uncertain input.
Replies to owner-authored voice notes in the same chat/topic include a separate
quoted transcription alongside the current message. Revalidate after each
transcription, bound the combined prompt, and never submit a contextless reply
on failure. Reply context is not a question answer or a Telegram command.
Replies to owner- or bot-authored text in the same chat/topic quote at most 2,000
characters of it before the current message, kept in memory only.
Image replies may reference owner- or configured-bot-authored images in the same
chat/topic. Preserve the referenced image, quoted caption, and current input.
Submit native images as one ordered batch (references before their attached
images, album members in Telegram message order), limited to ten images including
references, 8 MiB each and 16 MiB total. Validate all before dispatch; never send
partial batches or use file-path fallback for native providers.
After confirmed voice prompt submission, echo the exact transcription as plain
text to its original messaging destination for chat history. Never echo failed
or uncertain submissions as sent, persist the text locally, or replay an
uncertain echo or its already submitted prompt.
ChatGPT transcription reuses Codex subscription auth without paid fallback;
test real transcription only with owned synthetic audio.

### Replies and progress

OMP/Codex/Claude replies use exact transcripts; other providers use explicitly untrusted
terminal snapshots, never presented as parsed assistant replies. Baseline startup
and replacement processes without replaying old terminal contents.
OMP/Codex/Claude progress edits the exact running-message receipt with the configured
commentary and provider-recorded reasoning; both default on in
`[messaging.progress]`. The app always receives readable reasoning, each block a
response marked as thinking, live and in history, for each device to show or hide.
Keep the newest 4,000 rendered UTF-16 units and throttle edits; the app instead
continues a turn past 8,000 units in a new message below, never dropping a
response it showed.
OMP/Claude thinking text and readable Codex reasoning summaries are eligible; never
export encrypted/redacted reasoning, signatures, or tool output. Tool calls appear
only with opt-in `tool_calls` (off by default; the app always gets them), as one
shortened `⏺ Tool(summary)` line each.
Telegram/Discord render reasoning in quote blocks without a heading; keep commentary outside them.
Do not emit tool start/finish/failure notices. Final answers stay separate.
Baseline restarts without replay; recover late transcripts only for observed
new runs. Across OMP transcript rewrites, resume only after an unchanged,
unambiguous consumed record within the bounded scan, never a header alone or
a partially delivered final. Progress text stays in memory; failed
progress retries with backoff, blocking nothing.

### Questions, bridges, and interrupts

OMP/Claude/OpenCode ordinary questions use native APIs and retain the local UI; custom
replies bind to exact question prompts. Stale answers must never become ordinary
input. Provider approvals stay with the owner (see Claude). OMP/OpenCode native image input uses the
same guarded bridge; other providers get explicit private-file/caption/path delivery.
OMP/OpenCode text prompts also use the bridge when it advertises text, so long
pastes never meet provider paste dialogs; slash commands stay terminal input.
Interrupts end only a running turn: Claude/OMP/OpenCode through their native
abort (also outside tmux), others with one Ctrl+C in the pinned pane. Refuse
them, sending nothing, while idle or with a question or approval open.
Track question-menu receipts and remove their buttons after accepted answers,
cancellation, or local resolution. A question still open whose menu the app lost
to a restart is shown again once. Preserve failed/uncertain answer controls;
keyboard cleanup must never replay an answer or an uncertain edit.
After confirmed Telegram question answers, send a plain-text receipt showing
the question and accepted selections/custom answers/notes, or cancellation.
Never claim rejected/uncertain answers were accepted, persist receipt text, or
replay an uncertain receipt or its already accepted native answer.

### Images out and app media

Export explicit final assistant images/links, OMP/Claude tool-result image blocks, and
owner-requested `/photo` files. Tool images carry no tool text, arguments, or
file references and never replace the latest final-answer reference. Never
export user attachments or scan terminal references. Preserve whole-Markdown
context across reply chunks, private cache bounds, and uncertain image receipts.
The app keeps each photo and video it shows as a private copy named by its hash: a
message always shows what it first showed, and a removed copy is gone, never another
in its place. A media URL serves one device one copy for an hour, ended when the device
is revoked. The owner's marks reach the agent only through a send's normal guards,
checked whole first against media the chat showed; a history copy reads them back from
the prompt or shows plain text. Spoken notes are transcribed off the router thread, a
few at a time within one deadline, the agent checked again after; any failure sends
nothing, and clips stay in memory, never the media store.
