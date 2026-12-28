# OpenCode harness

OpenCode 2 only. Each terminal is a client of one background server that all of a user's
terminals share, so the plugin has two parts:

- `integrations/vendetta/tui.ts` runs in each terminal's own process: the conversation on
  screen, its state, questions, prompts, interrupt, and end.
- `integrations/opencode.ts`, installed as `vendetta.ts`, runs in the server: the owner's
  workflows and the central tools.

Both load `.vendetta/reporter.ts` (the status record) and `.vendetta/interactive.ts` (shared
with omp, `plugins/harness-omp/AGENTS.md`). `src/titles.rs` reads titles, read-only, from
`opencode.db` only, never an agent's `OPENCODE_DB` or `opencode-CHANNEL.db`.

`.vendetta/transcript.ts` writes each conversation a terminal shows to
`STATE/transcripts/opencode/SESSION.jsonl` (its pictures in the folder `SESSION`), which the message
log and the chats read through `src/transcript.rs`; nothing is written to OpenCode's own store.

## Behavior to preserve

The owner's rules: change only when asked; add new ones here.

- Only the owner makes approval decisions: a permission is shown, never answered.
- The terminal alone says which conversation it shows; the server cannot tell.
- A message on the start screen starts the conversation there, never over text the owner has
  not sent.
- What a conversation runs ends with the last terminal that shows it. The server and other
  conversations are never ended.
- A dialog in the terminal never holds a message (it goes natively); a slash command (typed) is
  refused while one shows. `blocker` names only a dialog's header row (`Title …… esc`).
- A root session's system prompt gets the owner's workflows (`vendetta workflow mine`, at
  most every 30 s); a subagent's gets none.
- A session begun on the start screen is created without a model: until the server's plugins are
  up the terminal shows another in place of one not listed yet. `choose` sets the terminal's once
  they are.
- `session.prompt` is never aborted: OpenCode drops a prompt it still prepares. Its `id` makes
  asking again safe.
- The transcripts hold only what the message log keeps (a tool's output cut), so none is a backup or
  goes to a coordinator. Folders 0700, files 0600; each is deleted with its chat (`message_log/own.rs`),
  and nothing of it goes to a log line or an error.
- Two terminals may write one line twice: no lock, as the log takes a record's id once. So each line is
  one appending write and has an id of its own, a call's result too (`CALL:end`). A conversation's
  history to date comes as one new file, never half of it.
- `session.step.streamed` comes before OpenCode says how a reply ended, also of one stopped, failed or
  cut off: a reply is written once it is `completed`, or waits for a tool here.
- Reverted messages stay in the transcript. A message still queued at an interrupt waits for the next
  prompt; only `session.inbox.cancelled` ends it.
- OpenCode 1 loads `vendetta.ts` through its `server` export, which only says it is too old; under
  `opencode attach` that runs in the server, and the terminal shows nothing.

## Validation

`bun test tests/opencode.test.ts`;
`cargo test -p vendetta-harness-opencode`; `tests/opencode_terminals.py` on the real program.
