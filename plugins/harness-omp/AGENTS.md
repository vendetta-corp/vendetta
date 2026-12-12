# omp harness

Rules for `plugins/harness-omp`.

## Files

- `src/lib.rs`: omp as a harness: its declaration (launched, transcripts, native questions, images, and reports, session profiles, live model changes, `/new` and `/queue`, its services excluded from its agents, its pane title rule), its logo (`logo/`), resume by session file, launch and profile flags, live model commands, and `install`, which writes the extension and its interactive helper into `~/.omp/agent/extensions`. `src/main.rs` is `run`, and `talk`, `src/talk.rs`: a voice call's model process, one omp in RPC mode (`--mode rpc`, no session, tools, extensions, skills or rules) per call; a new turn aborts the answer and starts once omp reports its `prompt_result` (`tests/omp_talk.py`).
- `src/blocker.rs`: what covers omp's editor (a selector or view), read off its screen as its text.
- `src/records.rs`, `src/usage.rs`, `src/commands.rs`: its transcript records (finals, blobs and images, rewrites it recovers from with `recover_offset`; what a record says of turns, tool calls, and progress is `crates/omp-records`, which the worker's fixture harness reads too), its usage, and its slash commands.
- `integrations/omp.ts`: the extension omp loads. It imports the interactive helper `install` writes beside it, `./.vendetta/interactive.ts`: the harness SDK's `install::interactive_helper`, shared with OpenCode; its `processIdentity` reads the boot and process starts from `/proc`, or where there is none (macOS) from `vendetta process-identity`, the worker's own reading. The bun tests resolve that import to the SDK's copy (`tests/interactive-helper.ts`); live tests load the extension laid out as installed (`tests/fixtures/omp_extension.py`).
- `integrations/master`: the Master's launcher, an isolated YOLO omp profile, which starts the auth broker through systemd, or launchd on macOS (`integrations/dev.vendetta.auth-broker.plist`, placed by install.sh); `master_command` writes it to Vendetta's state directory (`tests/master_launcher.py`).
- The worker's own tests do not use omp: they reach their fixture harness (`crates/layers-testing`). What omp itself reads is tested here.

## Behavior to preserve

These rules are the owner's: change them only when asked, and add new ones here, not to the root `AGENTS.md`.

- A root session's system prompt gets the `vendetta` skill line and the owner's workflows
  (`vendetta workflow mine`, read at most every 30 s, the last text kept on a failed read) in
  `before_agent_start`; a task agent's gets neither.
- A final reply whose `vendetta://` links open nothing is sent back once per turn
  from `session_stop` (`vendetta agent check-links`, 3 s in all, any failure passing);
  omp ends that loop with `willContinue`, so the turn ends once, and the reader
  skips the final sent back.
- A `vendetta.toml` a write or edit wrote is checked (`vendetta project check`, 3 s,
  any failure silent); its error is added to the tool's result.
- Every async job omp runs for the session (tasks, bash, eval) keeps a finished
  turn running until it ends (owner, 2026-12-01): the extension publishes them as
  `background` and republishes as they end. Its job snapshot names no process,
  so a server job cannot be told apart (`vendetta_harness::serving`) and counts.
- A selector or view open in omp's terminal never holds a message, which goes natively; a slash command, which is typed, is refused while one covers the editor (`/tree`'s Enter switches the session) and the chat shows its text with Dismiss. `blocker` names only omp's titled selector frame closed on the last line; any other screen holds nothing.
- omp on a host target that takes the coordinator's Claude login (owner, 2026-12-08) gets
  `VENDETTA_ANTHROPIC_UNIX_SOCKET` (the worker's `claude.sock`) and `ANTHROPIC_BASE_URL`
  `http://claude.vendetta.invalid` at launch (`src/worker/proxies.rs`
  `claude_login_environment`), never a token, with Claude's socket-mode variables, which
  omp ignores, so a `claude` its shell runs takes the same login. The extension (`sharedClaudeLogin`) routes
  that origin to the socket with Bun's `unix` fetch (omp's https transport bypasses
  `fetch`; plain http uses it) and registers an OAuth-shaped placeholder key, which wins
  over omp's own stored login; the proxy drops it and adds the real token. Its usage meter
  (owner, #310) is a `usage` provider for `anthropic`: omp's own Claude usage reader with the
  placeholder and a fetch that lets out `GET /api/oauth/usage` on the socket alone, so it
  shows the shared login's usage and never sends omp's own. omp refreshes an expiring
  stored login before its usage fetch, so the provider's `supports`, which omp asks while
  it builds each poll, puts the placeholder in the request (#312): no refresh, one read
  for all stored accounts, reported as one account. Its Anthropic model list (#319) is a
  `fetchDynamicModels` for `anthropic`, which replaces omp's own discovery (that one asks
  api.anthropic.com with a fetch taken before extensions load): omp's own Anthropic
  discovery from `@oh-my-pi/pi-catalog`, with the placeholder, the proxy's origin, and a
  fetch that lets `GET /v1/models` alone out on the socket; omp's bundled models the list
  lacks stay; a failed read throws, so omp keeps what it has. Without the
  extension the base URL resolves nowhere. With no shared login nothing changes.
- omp runs in sandboxes (#300): the image pins omp by version and checksum beside
  `vendetta-harness-omp`, keeps omp's folder in the state volume (`PI_CODING_AGENT_DIR`,
  where `install` writes the extension, at each start), and the sandbox's worker launches
  it with the same two variables on the sandbox's `claude.sock` (`/run/vendetta-link/claude`),
  in token mode too; a sandbox with its own login (`VENDETTA_CLAUDE_PROXY=own`) gives none.
  The image build runs omp through the stand-in socket (`proxy_check.rs` `check_omp`).
- Native questions need omp 18.1.14+, and permission dialogs a release with
  `tool_approval_requested`. Only the owner makes approval decisions. The owner answers
  the root session's permission dialog from an app (`answer_agent_approval`): the extension
  wraps its UI's `approve`, offers a prompt only while it is the root's one open approval
  and its `Allow tool:` line and reason are that approval's, with the call's input from
  `tool_call`, and closes omp's dialog as the answer (`once` or `deny`). Any other stays
  the terminal's.
- omp's plan review (plan mode's next step) is a native question, `plan`: its title and
  plan (first 48 KiB), an option per choice it offers but Refine, whose feedback is the
  owner's own words; answered through `resolvePlanReview`, and gone once omp closes it.
  Prompts wait while it is open.
- Its plan's limits (#326) are omp's usage reports (`authStorage.usage.reports()`) of the
  session's account (the one report of its model's provider, else the one naming its active
  account), read at each start and turn's end, written as Vendetta's limits to
  `omp-limits.json` by provider, never an email or account id; the plugin reads it for the
  transcript's provider. A turn ended on a usage limit asks again (`invalidate`) and puts
  the latest exhausted window's reset on the record (`limit_resets_ms`).
- A refused login (401, expired or revoked token, `/login`; never a usage limit) at a turn's
  end is `auth_failed` while omp sits idle, until its next turn starts.
- A deploy that rewrites the extension: `inspect` reports `replaced` (its file's digest
  differs from the one loaded, and the editor is empty), and the worker
  (`agents::restarts`) restarts the agent once idle a minute with no question open,
  once per process (`tests/omp_reload.py`). omp cannot restart itself: the worker refuses
  input from inside an agent's own terminal, and extensions get no restart call.
- A model or effort change goes natively (`choice`: `ctx.models.resolve`, `setModel`,
  `setThinkingLevel`), even mid-turn and outside tmux; refused while a question or approval is open.
- omp writes an empty title slot at its transcript's head and rewrites it in place once it
  names the conversation, after the worker first asked. An omp outside tmux has no pane title
  to fall back on and would keep its folder's name, so the worker asks its harness for the
  title of the transcript it holds open, named for its conversation (`<time>_<id>.jsonl`; omp
  declares no `open_transcript_prefix`), and again whenever that file changes, at most every
  5 s (`agents::discovery::live`). In tmux omp's pane title stands, and nothing is asked.
- A name given at launch is `--vendetta-name=NAME`, one token, which the extension registers
  and gives the new root session with `setSessionName` once, unless it has a name.
- The model picker offers what omp's root sessions could run (`ctx.models.list()` at each
  start), kept per login and source in `omp-models.json` in the state directory (512 at most
  each): `anthropic` is Claude, `openai-codex` ChatGPT, `google-*` Google, the rest omp's own
  (`native`); a provider's source is the coordinator's while its socket routes it, so a routed
  list is the coordinator account's. A session replaces only its own logins' lists, an empty
  one too. Each list names omp's default there (`DEFAULT_MODEL_PER_PROVIDER`). The plugin
  offers them merged, each tagged with its login, with its source when only one source has
  it, each login's defaults first: a start on a login with no model chosen runs that one
  (`agents::harnesses::login_model`); `native` keeps omp's own default.
- omp on the coordinator's Google login (owner, 2026-12-11): the worker gives it
  `VENDETTA_GOOGLE_UNIX_SOCKET` (`agy.sock`, the Antigravity proxy agy's bridge reaches;
  `people::proxies` `omp_google_environment`), never a token. The extension
  (`sharedGoogleLogin`) registers `google-antigravity` at `http://google.vendetta.invalid`,
  routed to the socket with the canonical Cloud Code endpoints, with a key holding a
  placeholder token and the project `loadCodeAssist` names on the socket (3 s, else empty:
  model calls then get the proxy's refusal); omp waits for it before its session starts. Its
  model list and usage are omp's own Antigravity discovery and reader on the socket. The
  proxy forwards only its allow-listed `v1internal` methods. omp's Gemini CLI and API-key
  Google providers keep their own logins.
- omp starts with `--plugin-dir` on the worker's shared tools plugin when it exists
  (`people::proxies::launch_arguments`): the shared skills and MCP servers, taken at start.

## Validation

Integration tests here run at Deploy, not in the gate; run one by hand when you change it.

`bun test tests/omp.test.ts` (after `bun install --frozen-lockfile --ignore-scripts`) for the
extension; `cargo test -p vendetta-harness-omp` for conformance and its records (`src/tests/`: usage, titles, and headers, each in process and over a socket); `cargo test -p vendetta-harness` for the shared transcript reader through omp's records (`crates/harness/tests/omp_transcripts`); live:
`python3 tests/omp_subagents.py` (its task sub-agent listed while it works), `python3 tests/tmux_omp_submit.py`, `tests/tmux_native.py`, `tests/omp_unblock.py`, `tests/tmux_native_capacity.py`, `tests/coordinator_logins.py --harness omp-claude` (the coordinator's Claude login through the worker's socket, with a stand-in API), `tests/sandbox_omp.py` (omp in a sandbox on the admin's login through the proxy).
