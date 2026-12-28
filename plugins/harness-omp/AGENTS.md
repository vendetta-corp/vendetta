# omp harness

## Files

- `integrations/omp.ts`: the extension. It imports `./.vendetta/interactive.ts`, which `install`
  writes beside it (`install::interactive_helper`, shared with OpenCode); Bun tests use
  `tests/interactive-helper.ts`, live tests `tests/fixtures/omp_extension.py`.
- `src/log.rs`: what the message log keeps beside prompts and replies.
- `src/talk.rs`: a voice call's model, one RPC-mode omp per call.
- What records say of turns and tool calls is `crates/omp-records`, shared with the worker's
  fixture harness (`crates/layers-testing`), which its tests use instead of omp.
- `integrations/master`: the Master's launcher, an isolated YOLO omp profile that starts the
  auth broker.

## Behavior to preserve

The owner's rules: change only when asked; add new ones here.

- A root session's system prompt gets the `vendetta` skill line and the owner's workflows
  (`vendetta workflow mine`, at most every 30 s, last text kept on failure) in
  `before_agent_start`; a task agent's gets neither.
- The message log names the owner's message by omp's own stamp, never by its words: omp stamps a
  message inside the send, so the record stamped in that send's window alone is it (`storedRows`).
  A stamp that fits two sends, or none, names nothing.
- Its rows stay as first written: omp cuts old records short in place (`/shake`, pruning).
- `dialog_ends` tells how the root's permission dialogs and plan reviews ended; what the owner
  neither allowed nor denied is not told.
- omp's messages of its own are noted only when one woke the agent or ended its background work
  (`log::noted`); a new kind stays silent until listed.
- A session's files are its transcript, the folder beside it, and the pictures these name in the
  store all sessions share: never the whole store (`log::session_files`).
- omp 19's form questions are answered in its terminal.
- A final reply with dead `vendetta://` links is sent back once per turn from `session_stop`
  (`vendetta agent check-links`, 3 s, failure passes) with `willContinue`; the reader skips
  that final. A written `vendetta.toml`'s error (`vendetta project check`, 3 s, failure silent)
  joins the tool's result.
- Every async job (tasks, bash, eval) but a server (`vendetta_harness::serving`) keeps a finished
  turn running until it ends, published as `background`. A shell job names the processes
  of the commands it runs (`commands`, from omp's own `AsyncJobManager`, imported by a literal
  specifier: omp resolves no other); the worker judges them. One that names none counts.
  omp makes a job's id of its command: write only its hash.
- omp awaiting its jobs (`awaitingAsyncWork`) has ended its turn, `willContinue` or not.
- A selector or view in omp's terminal never holds a message (it goes natively); a slash
  command (typed) is refused while one covers the editor (`/tree`'s Enter switches session).
  `blocker` names only omp's titled selector frame closed on the last line.
- Send now aborts only while `hasPendingMessages()` still counts a queued message, checked and
  aborted with no await between; a turn that took it is refused as `taken`.
- Only the owner makes approval decisions. For the root's permission dialog
  (`answer_agent_approval`), the extension wraps its UI's `approve` and offers a prompt only
  while it is the root's one open approval and its `Allow tool:` line and reason match, with
  the input from `tool_call`; it closes omp's dialog as `once` or `deny`. Others stay the
  terminal's.
- Plan review is a native question, `plan`: title and plan (first 48 KiB), an option per
  choice but Refine, whose feedback is the owner's words (`resolvePlanReview`). Prompts wait
  while it is open.
- Limits: omp's `authStorage.usage.reports()` for the session's account, read at start, turn
  end, and idle once 5 minutes old, written by provider to `omp-limits.json`, never an email or
  account id. A usage-limit turn end asks again (`invalidate`) and records `limit_resets_ms`.
- A refused login (never a usage limit) at turn end reads `auth_failed` until the next turn.
- A deploy that rewrites the extension: `inspect` reports `replaced` (digest differs, editor
  empty); the worker (`agents::restarts`) restarts the agent once, idle a minute with no
  question open. omp cannot restart itself.
- Model and effort change natively (`ctx.models.resolve`, `setModel`, `setThinkingLevel`),
  even mid-turn and outside tmux; refused while a question or approval is open.
- omp tells extensions of no model or effort change, but writes each to its session file: a watch
  on that file compares the two in memory and moves `choice_ms`. A session with no file yet has none.
- Titles: in tmux the pane title stands. Outside, the worker asks the harness for the title of
  the transcript omp holds open (`<time>_<id>.jsonl`), else of the conversation by its id (omp
  also holds a lock named for it open), at most every 5 s: omp rewrites an empty title slot in
  place once it names the conversation.
- `--vendetta-name=NAME` (one token) is given to a new root session once with
  `setSessionName`, unless it has a name.
- The model picker: `ctx.models.list()` once per process, after omp's refresh behind its start,
  and from `omp models refresh` (`src/models.rs`, hourly; only that sets `as_of_ms`).
  Kept per login and source in `omp-models.json`; `anthropic` is Claude, `openai-codex`
  ChatGPT, `google-*` Google, the rest `native`. `window` is what a model holds, which omp's
  sessions don't name: the context's share is read against it. A routed provider's list is the
  coordinator's. A session replaces only its own logins' lists, an empty one too. Each names
  omp's default, run by a start with no model.

## Shared logins

The worker gives omp sockets, never a token; without a shared login nothing changes.

- Coordinator's Claude login: `VENDETTA_ANTHROPIC_UNIX_SOCKET` and `ANTHROPIC_BASE_URL`
  `http://claude.vendetta.invalid` (`claude_login_environment`); without the extension that
  URL resolves nowhere. `sharedClaudeLogin` routes it to the socket with Bun's `unix` fetch
  (omp's https transport bypasses `fetch`; plain http uses it) and registers an OAuth-shaped
  placeholder key, which beats omp's stored login.
  - Usage: a `usage` provider for `anthropic` lets only `GET /api/oauth/usage` out on the
    socket; its `supports` adds the placeholder so omp never refreshes a stored login first.
  - Models: `fetchDynamicModels` for `anthropic` replaces omp's discovery (its fetch is taken
    before extensions load) and lets only `GET /v1/models` out; bundled models stay; a failed
    read throws so omp keeps what it has.
- Coordinator's Google login: `VENDETTA_GOOGLE_UNIX_SOCKET` (`agy.sock`). `sharedGoogleLogin`
  registers `google-antigravity` at `http://google.vendetta.invalid` with a placeholder token
  and the project `loadCodeAssist` names (3 s, else empty); omp waits for it before its session
  starts. omp's Gemini CLI and API-key providers keep their own logins.
- Sandboxes: the image pins omp by version and checksum, keeps omp's folder in the state volume
  (`PI_CODING_AGENT_DIR`, installed each start), and launches it with the same variables on
  `/run/vendetta-link/claude`; `VENDETTA_CLAUDE_PROXY=own` gives none (`proxy_check.rs` checks).

## Validation

`bun install --frozen-lockfile --ignore-scripts`, then `bun test tests/omp.test.ts`;
`cargo test -p vendetta-harness-omp`.
