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
  copy. agy resumes from `conversations/ID.db`, which is not copied: without it the copy only reads.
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
- A Stop with `fullyIdle` false ends the turn, its running tasks (`running_tasks`) as
  background work; agy wakes it as each ends.
- Dead `vendetta://` links go back once (`executionNum` 0; `continuationActive` stays false
  across agy's blocks); the reader skips the final for the `SYSTEM_MESSAGE` agy writes.
- A written `vendetta.toml` is checked (`check_project_file`, 3 s); its error replaces the
  tool's result.
- agy runs `SessionStart` and writes its transcript only with its first prompt, so it
  declares `idle_until_recorded` and `defers_baseline`.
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
- Never type Ctrl+C: agy then waits for a second one to exit. Interrupt keys go one at a time,
  the screen read after each (`interrupt_step`): Esc, then `/tasks`, `k` per running task, Esc.
  The call answers after the first key, the rest on their own thread; none typed refuses it.
- A typed prompt is confirmed on the screen (`typed`: the newest `>` prompt, a line of a
  joined one, or a `▸` queued one, cut with `...` in a narrow pane, counted against those
  before); still in the prompt it gets Enter once more; else the send is an error, never
  `submitted`. Queued prompts run joined line by line (`joins_queued`): each reads delivered;
  the apps show no extra bubble.
- A command (`/model`, `/effort`) shows its name, agy's answer under it: "Invalid …" makes it
  an error with agy's words, never `changed`. A model id naming its effort
  (`gemini-4-neon-medium`) takes no `--effort`.

## Validation

`cargo nextest run -p vendetta-harness-agy`. Run `tests/agy_live.py` (real
`agy`) by hand after a change.
