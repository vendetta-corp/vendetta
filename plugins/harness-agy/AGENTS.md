# Antigravity harness

`plugins/harness-agy`: the Antigravity CLI (`agy`).

## Files

- Transcripts: `~/.gemini/antigravity-cli/brain/ID/.system_generated/logs/transcript_full.jsonl`.
  They name no workspace or title: those come from `src/index.rs`, agy's SQLite index
  (`conversation_summaries.db`), read-only, waiting at most 200 ms on agy's lock. A title
  lands after the last transcript write, hence `index_titles`.
- `src/log.rs`: what the message log takes. A step names no call, so `placed` finds its reply by looking
  back; a call is `agy-CREATED_AT-STEP-INDEX`, as `/rewind` goes on in the same file with step numbers
  it used. The conversation's index entry is written to `scratch/.vendetta-index.json` for the coordinator's
  copy.
- `src/saved.rs`: `conversations/ID.db`, all that agy resumes from (`brain/ID` only keeps the transcript in one
  file; agy writes the index entry again itself). What agy writes stays in the `-wal` beside it until agy
  ends. It is copied as it is while that is empty, else by SQLite's backup to `STATE/transcripts/agy/ID.db`, which goes with its chat, after a quiet
  minute or once no agy holds its presence lock. Only ever read there: `mode=ro` creates `-wal` and `-shm`
  where none are, so a header is read from the file. Changed in place, it is sent whole each time: of 100 real ones
  half have under 4 MB, the largest 48 MB, packed about 6:1. Hence the quiet minute and the limit of 128 MB.
- `user_version` in its header is its form: agy refuses a later one than it knows. A chat goes to an agy as new as its own,
  or one that has a database of that form.
- `src/install.rs`: `~/.gemini/config/plugins/vendetta/` (hooks, links to a target's tools);
  in agy's `settings.json`, `trustedWorkspaces` and no survey.
- `src/screen.rs` reads agy's screen for what hooks never say; `src/blocker.rs` reads pickers;
  `screens/` holds the captures tests read.
- `src/cached.rs`: `agy usage` and `agy models` in the background; while agy's token file holds
  the login bridge key they use the bridge (`plugins/claude-proxy/AGENTS.md`).

- agy is also called `antigravity` (Homebrew's), as the desktop app is on Linux: only one started
  through a folder `antigravity-cli` is agy (`folders`, `src/lib.rs`).

## Behavior to preserve

- A hook never fails agy: on failure it prints nothing. PreToolUse never prints: agy reads
  any JSON there without a `decision` as a refusal.
- A subagent's events (`conversationId` ≠ `rootConversationId`) record and get nothing. A
  status names agy's tool at most, never a prompt, answer or argument.
- A root conversation's start gets the `vendetta` skill line and workflows as a system
  message; a turn's first model call gets them again only when their digest changed (kept in
  `scratch/.vendetta-workflows`).
- A Stop with `fullyIdle` false ends the turn, what still runs as background work; agy wakes it as
  each ends.
- What runs beside a reply is read by `src/jobs.rs` alone: the hook's count, the keeper's and the lists go by it.
- Dead `vendetta://` links go back once (`executionNum` 0; `continuationActive` stays false
  across agy's blocks); the reader skips the final for the `SYSTEM_MESSAGE` agy writes.
- A written `vendetta.toml` is checked (`check_project_file`, 3 s); its error replaces the
  tool's result.
- agy runs `SessionStart` and writes its transcript only with its first prompt, so it
  declares `idle_until_recorded` and `defers_baseline`.
- `/clear` moves its presence lock at once and runs no hook: an agent is in the conversation whose lock it
  holds, whatever its last record says.
- A screen without agy's prompt box (blank, "Signing in") reads "Starting": nothing is typed
  before the prompt draws. The Auto-mode banner holds nothing. A view with a `Keyboard:` line
  (`/tasks`, `?`) takes keys, not text; Esc closes it.
- Questions and permission prompts are answered from the screen (`blocker`) by the owner
  alone, by the option's digit; `question_pending` stays false. agy has no permission event, so
  it declares `screen_prompts` (`docs/protocol.md`).
- A record names no message sent, and is stamped to the second: `matches_messages` ties the two by
  words, order and time (`matched`, `crates/agents/src/agents/message_log/given.rs`). Queued messages
  become one record, joined by a line break. Where two could be meant, neither is.
  Esc puts queued ones back in agy's prompt, so a stopped turn never settles one (`drop_unread`); a later
  prompt without it does.
- The log knows only the owner's refusal of a permission: an approval leaves no mark.
- A send skips its feedback survey with `0` at rest; mid-turn it holds sends; never Esc
- An interrupt runs no hook: one mid-step leaves a `CANCELED` record; otherwise the pane read
  makes it idle once the footer shows no turn or task. agy may end a turn idle with a task
  running, so a quiet idle or waiting agent's pane is read every 10 s too.
- A terminal says that it compacts by its spinner alone ("Compacting conversation…").
- Stopped in a terminal, agy puts what is queued back in its prompt, beside what the owner types: no Send
  now and no take back there.
- Never type Ctrl+C: agy then waits for a second one to exit. Interrupt keys go one at a time,
  the screen read after each (`interrupt_step`): Esc, then `/tasks`, `k` per running task, Esc.
  The call answers after the first key, the rest on their own thread; none typed refuses it.
- A typed prompt is confirmed on the screen (`typed`: the newest `>` prompt, a line of a
  joined one, or a `▸` queued one, cut with `...` in a narrow pane, counted against those
  before), or by its row in the transcript, which also has what the screen can't show: a long
  one, or one behind what Esc put back, whose row is both together. That proves it only where the
  prompt showed those words for sure (`standing`: one row, not cut). Still in the prompt it gets
  Enter once more; else the send is an error, never `submitted`. Queued prompts run joined line by line (`joins_queued`): each
  reads delivered; the apps show no extra bubble.
- The reply under way is only in the conversation's own database (`src/live.rs`), in a format of
  agy's: read while a read waits, read-only, and what doesn't fit is no text, never an error.
- A command (`/model`, `/effort`) shows its name, agy's answer under it: "Invalid …" makes it
  an error with agy's words, never `changed`. A model id naming its effort
  (`gemini-4-neon-medium`) takes no `--effort`.

## Without a terminal

`src/keep/`: `… keep` starts `agy acp` (1.6.3 or newer) and speaks ACP to it. Any keeper's rules:
`crates/keeper/AGENTS.md`.

- An `agy acp` we don't keep, an editor's, is no agent (`SERVICES`).
- `session/load` and `session/resume` cancel a running turn: the next keeper sends `initialize` alone
  and goes on from the notes and the transcript.
- A prompt sent mid-turn steers and can't be taken back: it is held until the next step boundary. The
  prompt before it then answers `end_turn` with no usage, which ends no turn.
- A background command keeps its prompt open: a turn is over at its final row, its tasks beside. Killed,
  one may get no word from agy: it is over once its own process and group are gone.
- A sub-agent's request (`:` in the call's id) outlives the turn. Any other still open at its end is
  answered as undecided: agy waits for ever on one dropped in silence.
- Pictures go beside the text only from Vendetta's own media folders; another path is words.
- A provider's fault comes as a reply's words, then `end_turn`: `faults.rs` says it in fixed sentences.
  agy's own words go to no record or error. A server's fault is gone on after, by every keeper's rule
  (`again.rs`); a failed connection is not.
- `/compact` tells no more than its end, and the usage it sends is the summary's own, never shown. agy
  gives no sign of one it makes by itself.
- **Always allow** stands only where its text quotes all it allows, agy's warning under it.
- A plan is a file and the turn ends: approving or changing it sends the next prompt.
- Model ids map both ways in `choices.rs` alone: `agy models` names the effort in the id, ACP apart.
- The hooks run here too and give the note and workflows; the keeper alone speaks for the state.

## Validation

`cargo nextest run -p vendetta-harness-agy`; without a terminal `tests/agy_headless.py`, against the
stand-in `tests/fixtures/agy.py`. Run `tests/agy_live.py` (real
`agy`) by hand after a change.
