# Antigravity harness

`plugins/harness-agy`: the Antigravity CLI (`agy`).

## Files

- Transcripts: `~/.gemini/antigravity-cli/brain/ID/.system_generated/logs/transcript_full.jsonl`.
  Workspace and title come from agy's index (`src/index.rs`), waiting at most 200 ms on its lock; a
  title lands after the last transcript write, hence `index_titles`.
- `src/log.rs`: a step names no call, so `placed` finds its reply by looking back; a call is
  `agy-CREATED_AT-STEP-INDEX`, as `/rewind` reuses step numbers in the same file. The conversation's
  index entry goes to `scratch/.vendetta-index.json` for the coordinator's copy.
- `src/saved.rs`: `conversations/ID.db`, all agy resumes from, for that copy, by its header's rules.
  `mode=ro` creates `-wal` and `-shm` where none are, so its form is read from the file. Page 1
  always changes, so all of it is sent: hence the quiet minute and the 128 MB limit. The backup in
  `STATE/transcripts/agy/` goes with its chat.
- Its header's `user_version` is its form: agy refuses a later one than it knows. A chat goes to an agy as
  new as its own, or one with a database of that form.
- While agy's token file holds the login bridge key, `agy usage` and `agy models` use the bridge
  (`plugins/claude-proxy/AGENTS.md`).

- agy is also called `antigravity` (Homebrew's), as the desktop app is on Linux: only one started
  through a folder `antigravity-cli` is agy (`folders`, `src/lib.rs`).

## Behavior to preserve

- A failing hook prints nothing, so it never fails agy. PreToolUse never prints: agy reads
  any JSON there without a `decision` as a refusal.
- A subagent's events (`conversationId` ≠ `rootConversationId`) record and get nothing. A
  status names agy's tool at most, never a prompt, answer or argument.
- A root conversation's start gets the `vendetta` skill line and workflows as a system
  message; a turn's first model call gets them again only when their digest changed (kept in
  `scratch/.vendetta-workflows`).
- A Stop with `fullyIdle` false ends the turn, what still runs as background work; agy wakes it as
  each ends.
- Dead `vendetta://` links go back once (`executionNum` 0; `continuationActive` stays false
  across agy's blocks); the reader skips the final for the `SYSTEM_MESSAGE` agy writes.
- A written `vendetta.toml` is checked (`check_project_file`, 3 s); its error replaces the
  tool's result.
- agy runs `SessionStart` and writes its transcript only with its first prompt, so it
  declares `idle_until_recorded` and `defers_baseline`.
- `/clear` moves its presence lock at once and runs no hook: an agent is in the conversation whose lock it
  holds, whatever its last record says.
- A screen without agy's prompt box reads "Starting": nothing is typed there. The Auto-mode banner
  holds nothing. A view with a `Keyboard:` line (`/tasks`, `?`) takes keys, not text; Esc closes it.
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
- Stopped in a terminal, agy puts what is queued back in its prompt, beside the owner's typing: no Send
  now and no take back there.
- Never type Ctrl+C: agy then waits for a second one to exit. Interrupt keys go one at a time,
  the screen read after each (`interrupt_step`): Esc, then `/tasks`, `k` per running task, Esc.
  The call answers after the first key, the rest on their own thread; none typed refuses it.
- A typed prompt is confirmed on the screen (`typed`: the newest `>` prompt, a line of a joined one,
  or a `▸` queued one, cut with `...` in a narrow pane, counted against those before), or, where the
  screen can't show it, by its row in the transcript, which proves it only where the prompt surely
  showed those words (`standing`: one row, not cut). Still in the prompt, it gets Enter once more;
  else the send is an error, never `submitted`. Queued prompts run joined line by line
  (`joins_queued`): each reads delivered; the apps show no extra bubble.
- A command (`/model`, `/effort`) shows its name, agy's answer under it: "Invalid …" makes it
  an error with agy's words, never `changed`. Typed in a terminal, `/model` also
  becomes the owner's own default in agy: never type one to try it out.
- `agy models` and the transcript name the effort in the id (`gemini-4-neon-medium`); `split_choice`
  and `joined_choice` (`src/lib.rs`) alone turn that into a model and its effort, which are apart
  everywhere else.

## Without a terminal

`src/keep/`: `… keep` starts `agy acp` (1.6.3 or newer) and speaks ACP to it. Any keeper's rules:
`crates/keeper/AGENTS.md`.

- An `agy acp` we don't keep, an editor's, is no agent (`SERVICES`).
- The prompt before one given mid-turn answers `end_turn` with no usage, which ends no turn.
- A background command keeps its prompt open: a turn is over at its final row, its tasks beside. Killed,
  one may get no word from agy: it is over once its own process and group are gone.
- A sub-agent's request (`:` in the call's id) outlives the turn. Any other still open at its end is
  answered as undecided: agy waits for ever on one dropped in silence.
- Pictures go beside the text only from Vendetta's own media folders; another path is words.
- A provider's fault comes as a reply's words, then `end_turn`: `faults.rs` says it in fixed sentences.
  agy's own words go to no record or error. A server's fault is gone on after, by every keeper's rule
  (`again.rs`); a failed connection is not.
- `/compact` tells only its end; the usage it sends is the summary's own, never shown. agy
  gives no sign of one it makes by itself.
- **Always allow** stands only where its text quotes all it allows, agy's warning under it.
- A plan is a file and the turn ends: approving or changing it sends the next prompt.
- The hooks run here too and give the note and workflows; the keeper alone speaks for the state.

## Validation

`cargo nextest run -p vendetta-harness-agy`; without a terminal `tests/agy_headless.py`, against the
stand-in `tests/fixtures/agy.py`. Run `tests/agy_live.py` (real
`agy`) by hand after a change.
