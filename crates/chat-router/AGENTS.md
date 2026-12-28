# Chat router

Routing agents to one chat platform, its checkpoints, and the `Transport` trait. Telegram, Discord, and the app plugin each run it.

## Files

- `src/transport.rs`: platform differences are `Transport` methods or `Capabilities`, never platform names; checkpoints name their platform.
- `src/router.rs`: owner input runs `src/input.rs`'s stages in order, guards before submission; areas are `#[path]` files beside it.
- `src/effects.rs`: when saves reach disk; read it before adding an effect.
- `src/router/harness.rs`: scripted worker and fake transport, also for plugins' tests.

## Behavior to preserve

The owner's rules: change only when asked; add new ones here.

### Transport and topics

- The router beats its 90 s watch before each bounded step; none blocks past 60 s; long work (transcription, read-aloud) runs on its own threads.
- Messaging is a worker-supervised plugin reaching agents only through the control socket, never a separate daemon. Route all six providers by exact identity. Master is an optional agent role, not the transport's owner.
- Preserve topic IDs, cursors, owner pinning, private metadata, uncertain-delivery checkpoints, existing bindings, and process-only provider promotion. Never merge distinct conversations by project/title.
- A load repairs or drops each inconsistent topic, logged; never reject the whole state. A state that can't load alerts the owner.
- Create OMP/Codex/Claude topics only once a conversation ID is known: no orphan or duplicate topics.
- Private-chat topic archive/resume is local routing state: never call Telegram's supergroup-only close/reopen.
- Telegram topic names lead with a status symbol from observed state, not terminal titles; completion changes it with no extra message; archived titles lose the running marker. Discord channel names never change after creation.
- Discord status: pinned cards and a project-grouped dashboard, every entry kept across bounded pages. Display receipts stay apart from input/reply checkpoints; reconcile by exact bot-message ID; never replay uncertain message creation.
- Refresh is read-only. Stop binds to the exact card and process, revalidates, and uses the durable interrupt path; never terminates or approves.

### Prompts and receipts

- Text, voice, and photo prompts use normal submission while idle, ready, or running, never an automatic interrupt. Keep question, approval, identity, and ambiguity guards through final submission. One sent while an approval is open, or refused for what passes by itself (`waiting::passing`), waits in memory, saying why; never a thread. `/stop` drops what waits.
- A message with a `request` for an agent that `saves_messages` (`goes_saved`) goes to the worker whatever the agent does and waits there. A try without an answer is made again; after one, only the worker may say it was not taken. After a restart (`src/owed.rs`) its device sends what the worker never got.
- Input that comes while the agents can't be listed is not taken (`src/unlisted.rs`): the offset stays before it, so it goes once, in order, by whichever router comes next. Never refuse for a passing fault, or send the owner to a terminal for one.
- An unconfirmed prompt or answer is never resent: its message says it may not have arrived; the next goes to the live agent. A dropped receipt is told, never resent; only the owner's Resend sends again.
- A refusal for an open question shows its card; state changes sync at once. Any other refusal before sending is settled and never stops the router.
- `/usage` (`/cost`, `/stats`, `/context`) is answered from `agent_info`, never sent to the agent. A send's `output` shows as the reply; a `terminal_only` refusal shows the bridge's line.
- Never replay uncertain mutations. Approve a provider dialog only on the owner's press of its exact app buttons, forgotten before the answer goes out. A command lost with its link is asked once more under its `request_id`; the worker runs it once.
- Test with synthetic Bot API credentials.

### Deletion and stop

- Deletion is authorized only by: an owner-confirmed /delete in its bound topic; a local Vendetta confirmation listing affected conversations and topics; `delete_agent` (an app's confirmed Delete, or a manager's of its own member, never a kept agent or one working, asking, or awaiting approval: one SIGTERM once idle, confirmed exit, then the same path); enabled `[auto_delete]` for exited conversations' history, chats, topics, and channels (never ends a process, touches a file, or authorizes anything else); removing a sandbox project, whose plan lists its conversations, once the sandbox is gone; another worker's word that it deleted the conversation, or the coordinator's that the owner removed that worker (`list_history`'s `deleted`).
- Without asking, the router also deletes a chat of a conversation proven never saved, once its process shows another that has a chat, and the stale one of two chats of one conversation: the listed one stays, else the one written to last. A chat with a reply or waiting input is never dropped as unsaved.
- Telegram /delete's Yes/No binds to the exact owner, destination, conversation, and process; resolved controls are disabled; a stale one never touches a replacement agent. Pin the process with pidfd and revalidate before its one SIGTERM. Keep unrelated processes, shells, and conversation files (direct-exec panes may end).
- An agent signaled by /stop or /delete that is slow to exit (`src/late_exit.rs`): messages sent to its chat wait, and only the proven exit of that exact process ends the pause, finishes the deletion, or sends what waited, to that conversation alone. A conversation running again is never deleted.
- What waits for an agent whose process ends (`src/waiting.rs`): `process_gone`'s `ended` says how. A Stop from any chat, app or the chooser drops it, a voice note still transcribed included, and says so; a restart carries it to the new process, or, when that did not resume the conversation (`unresumed`), restores it; any other exit is said, and sends nothing on by itself. What is sent after a Stop restores the conversation once the process has exited; a process that outlives a Stop by 15 minutes runs on, gets what waited, and a new /stop signals it again.
- /stop ends only the exact agent process, keeping conversation and topic. Exit, crash, or /stop leaves it restorable.
- Never infer termination or deletion authority from Telegram errors, native topic deletion, or a process disappearing.
- Keep tombstones and uncertain shutdown/delete intents across restarts; never recreate deleted topics or replay uncertain operations. A deleted conversation resumed by a new process (old one confirmed exited) gets a new topic in its binding's place.
- Fences still uncertain after 15 minutes retire without replay, with an audit receipt and owner notice; an uncertain deletion settles as deleted. A blocked request whose process is gone, history entry deleted, and agent unlisted deletes its chats as a ready one does.
- A send of our own nobody confirmed (`src/notices.rs`) holds nothing up. A plain notice is never repeated; what asks the owner is shown again, marked, until confirmed or closed, and a press never reaches another question, approval or secret request.

### Voice, replies, and images in

- Voice transcription is opt-in. Download only for an authorized exact idle/ready/running target with no open question or approval; revalidate after transcribing. Spoken text is a literal prompt, never a command or answer. Keep audio and transcripts out of checkpoints and files; bound bytes, duration, deadlines; never retry uncertain input.
- Once a voice prompt is confirmed, echo its exact transcription as plain text. Never echo a failed or uncertain one as sent, persist it, or replay an uncertain echo.
- ChatGPT transcription reuses Codex subscription auth with no paid fallback; test it only with owned synthetic audio.
- Replies to the owner's voice notes quote the transcription; replies to owner or bot text quote at most 2,000 characters, in memory only. Bound the combined prompt; never submit a contextless reply on failure. Reply context is never a question answer or command.
- Image replies may reference owner- or configured-bot images in the same chat/topic, keeping image, quoted caption, and current input. Native images go as one ordered batch (references first, album order), at most ten including references, 8 MiB each, 16 MiB total; validate all first, never send partial batches or fall back to file paths for native providers.

### Replies and progress

- OMP/Codex/Claude replies come from exact transcripts; others from untrusted terminal snapshots, never shown as parsed replies. Baseline startup, restarts, and replacement processes without replaying old content; recover late transcripts only for observed new runs.
- Across OMP transcript rewrites, resume only after an unchanged, unambiguous consumed record within the bounded scan, never a header alone or a partially delivered final.
- Progress edits the exact running-message receipt with commentary and reasoning (`[messaging.progress]`, both on by default): newest 4,000 UTF-16 units, throttled, a held edit published before the final reply. The app always gets readable reasoning (marked thinking) and continues a turn past 8,000 units in a new message, never dropping a shown response.
- Eligible reasoning: OMP/Claude thinking text, readable Codex summaries. Never export encrypted/redacted reasoning, signatures, or tool output. Tool calls only with opt-in `tool_calls` (the app always gets them), one shortened `⏺ Tool(summary)` line each; no tool start/finish/failure notices.
- At a stop, a request that sends nothing is left (`vendetta_http::cut`), and a send not begun answers `Refused` with a `retry_after`; notices and cards still count as unconfirmed.
- Telegram/Discord render reasoning in headingless quote blocks, commentary outside. Final answers stay separate. Progress text stays in memory; failed progress retries with backoff, blocking nothing.

### Questions, bridges, and interrupts

- OMP/Claude/OpenCode questions use native APIs and keep the local UI; custom replies bind to exact prompts; stale answers never become ordinary input. Approvals stay with the owner.
- OMP/OpenCode native images and text prompts use the guarded bridge when advertised (so long pastes never hit paste dialogs); slash commands stay terminal input. Other providers get explicit private-file/caption/path delivery.
- Interrupts end only a running turn: native abort for Claude/OMP/OpenCode, one Ctrl+C in the pinned pane for others; refused while idle or with a question/approval open. An uncertain one settles, unrepeated, once its process leaves the turn or exits; a new Stop supersedes it. Uncertainty blocks only its chat.
- Remove question buttons once resolved; a menu the app lost to a restart is shown again once. Keep failed/uncertain answer controls; cleanup never replays an answer or uncertain edit.
- After a confirmed Telegram answer, send a plain-text receipt of question and accepted answer (or cancellation). Never claim a rejected or uncertain answer was accepted, persist receipt text, or replay an uncertain receipt.

### Images out and app media

- Export only final-answer images/links, OMP/Claude tool-result images (no tool text, arguments, or paths; never replacing the final answer's reference), and `/photo` files the owner asks for. Never export user attachments or scan terminal output for references. Keep Markdown context across chunks, private cache bounds, and uncertain image receipts.
- The app keeps each photo and video it shows as a private copy named by hash: a message always shows what it first showed; a removed copy is gone, never replaced. A media URL serves one device one copy for an hour, ended when the device is revoked.
- Marks reach the agent only through a send's normal guards, checked whole first against media the chat showed; history reads them back from the prompt or shows plain text.
- Spoken notes are transcribed off the router thread, a few at a time within one deadline, the agent rechecked after; any failure sends nothing. Voice notes and clips are kept media (the one exception to not persisting messages).
