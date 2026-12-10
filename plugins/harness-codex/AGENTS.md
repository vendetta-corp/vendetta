# Codex harness

Rules for `plugins/harness-codex`.

## Files

- `src/lib.rs`: Codex as a harness: how its processes are told apart, its logo (`logo/`), launch, resume, and live model arguments, its title index (`session_index.jsonl` beside `sessions/`), and its transcripts' records. `src/main.rs` is `run`.
- `src/hooks.rs`: the observer hooks `install` merges into `$CODEX_HOME/hooks.json`, each running `vendetta-harness-codex hook`, and what each event records.
- `src/status.rs`: an agent's status as its rollout records it, which the plugin follows for the worker (`watch`).
- `src/subagents.rs`: the sub-agents a session runs now, from their own rollouts (their header names the parent thread), read on in memory with each progress read; never written anywhere.
- `src/blocker.rs`: what holds Codex's terminal instead of its composer, read off its screen: a numbered picker as a choice, anything else as its text.
- `src/usage.rs`, `src/models.rs`, `src/commands.rs`: usage and limits from rollouts, the model picker, slash commands.
- `src/tests/`: conformance, and the transcript, usage, title, session, and fate tests, each run against `Served` in process and over a loopback socket (`support.rs`).

## Behavior to preserve

These rules are the owner's: change them only when asked, and add new ones here, not to the root `AGENTS.md`.

- A hook records no prompt, answer, tool name, or tool argument; it never reports another thread's event.
- Installing hooks keeps every hook it did not write and replaces the Vendetta hook commands an earlier install wrote.
- install.sh points the hooks at this binary before it replaces `vendetta`: a hook Codex runs must never fail, since a PreToolUse hook that exits 2 blocks the tool call.
- While the composer does not show, nothing is typed into Codex's pane: the worker refuses typed input `terminal_prompt` and mirrors the screen to the owner as a card. `blocker` names only views Codex is known to draw (a numbered picker over its "Press enter to" footer, the `/resume` list); any other screen, a fixture's included, holds nothing.

## Validation

Integration tests here run at Deploy, not in the gate; run one by hand when you change it.

`cargo test -p vendetta-harness-codex`: conformance, transcripts paged over its socket, a watched rollout's status, hooks under a configured program, and `blocker`'s cards and keys. Nightly, `tests/codex_unblock.py` (a stand-in Codex) with the real plugin under an owned worker.
