# Antigravity harness

Rules for `plugins/harness-agy`: the Antigravity CLI (`agy`).

## Files

- `src/lib.rs`: agy as a harness: its declaration (launched, transcripts, quota, titles, live
  model and effort, workflows through its hooks), how its processes are told apart (`agy`, its
  subcommands excluded), resume (`--conversation ID`), `--model`/`--effort` (an id naming its effort, `gemini-4-neon-medium`, takes
  no `--effort`: the effort picks the listed id at it), the unattended
  `--dangerously-skip-permissions`, and its transcript records
  (`~/.gemini/antigravity-cli/brain/ID/.system_generated/logs/transcript_full.jsonl`: `USER_INPUT`,
  `PLANNER_RESPONSE`, `SYSTEM_MESSAGE`). `src/main.rs` runs `hook` itself, else `run`.
- `src/hook.rs`: what each hook event records of the root conversation's status and what it
  prints back to agy. `src/install.rs`: the plugin `install` writes,
  `~/.gemini/config/plugins/vendetta/{plugin.json,hooks.json}` with links (`skills`,
  `mcp_config.json`) into the tools plugin's `tools/host/shared/plugin`, and the trust a launch gives its
  folder and git root in agy's `settings.json` (`trustedWorkspaces`).
- `src/index.rs`: agy's conversation index (`antigravity-cli/cache/conversation_metadata.json`),
  each conversation's workspace and title: its transcripts name neither.
- `src/blocker.rs`: a picker over agy's `↑/↓ Navigate` footer, read off its screen: numbered
  options (a question, a permission prompt) as a choice, any other as its text; a blank screen as
  "Starting", so nothing is typed before agy draws its prompt (input then is lost). Its Auto-mode
  banner ("esc to dismiss") above the prompt holds nothing.
- `src/usage.rs`, `src/cached.rs`, `src/commands.rs`: tokens from model responses, the quota
  from `agy usage --json` and models from `agy models` (each run in the background, at most
  every 5 and 10 minutes, 20 s each), and the built-ins a message may run. While agy's token
  file holds the worker's login bridge key, `cached.rs` runs them on the bridge like agy's
  agents (`people::login_bridge`, `plugins/claude-proxy/AGENTS.md`).

## Behavior to preserve

These rules are the owner's: change them only when asked, and add new ones here, not to the root `AGENTS.md`.

- A hook never fails agy: on any failure it prints nothing. PreToolUse prints nothing ever:
  agy reads any JSON there without a `decision` as a refusal of the call.
- A subagent's events (`conversationId` other than `rootConversationId`) record nothing and get
  nothing. A status names agy's tool at most, never a prompt, answer, or argument.
- A root conversation's start gets the owner's note (the `vendetta` skill line) and its
  workflows (`agent_instructions`) as a system message; each turn's first model call gets them
  again only when their digest changed, kept in the conversation's
  `scratch/.vendetta-workflows`.
- A turn's Stop with work still running (`fullyIdle` false) reads running; agy wakes the agent
  when that work ends and stops again.
- A final reply whose `vendetta://` links open nothing goes back once (`executionNum` 0;
  `continuationActive` stays false across agy's blocks); agy writes the block as a
  `SYSTEM_MESSAGE` that the reader skips the final for.
- agy runs `SessionStart` with its first prompt, not at its start, and writes its transcript
  then too: it declares `idle_until_recorded` (a process with no record reads idle, "Ready for
  a prompt", and takes a create's first prompt) and `defers_baseline`.
- Questions (`ask_question`) and permission prompts are answered from the apps off the screen
  (`blocker`), the owner alone, by the option's digit: `question_pending` stays false so the
  worker reads the dialog. agy has no event for its permission prompt, so it declares
  `screen_prompts`: a running agent quiet for a second has its tmux pane read, at most once a
  second (`agents::screen_prompts`), and reads as input, "Permission needed", while a
  numbered picker shows. An interrupt (Esc, Ctrl+C) runs no hook either: one cut short mid-step
  leaves a `CANCELED` record (`src/status.rs`); one before agy's first step leaves nothing, so the
  same pane reading makes it idle while "Interrupted · What should…" sits right above an empty
  prompt box (`blocker::screen_idle`).
- A `vendetta.toml` a write tool wrote is checked (`check_project_file`, 3 s); its error
  replaces the tool's result (agy gives hooks no result to add to).

## Validation

Integration tests here run at Deploy, not in the gate; run one by hand when you change it.

`cargo nextest run -p vendetta-harness-agy`: conformance, the hook mapping and answers, the
plugin and trust writes, transcripts, the screen reader, usage. Live, with the real `agy`:
`python3 tests/agy_live.py` (hooks laid out in its own workspace's `.agents/`, an owned worker).
