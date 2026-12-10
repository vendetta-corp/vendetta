# OpenCode harness

Rules for `plugins/harness-opencode`.

## Files

- `src/lib.rs`: OpenCode as a harness: its declaration (launched, native questions and images, status from its plugin), its logo (`logo/`), resume by session, the unattended permission, and `install`, which writes the plugin and its interactive helper into OpenCode's plugins folder. `src/main.rs` is `run`.
- `src/blocker.rs`: a dialog OpenCode draws over the session, known by its header row (`Title …… esc`), read off its screen as its text.
- `integrations/opencode.ts`: the plugin OpenCode loads. It imports the interactive helper `install` writes beside it, `./.vendetta/interactive.ts`: the harness SDK's `install::interactive_helper`, shared with omp, whose `processIdentity` it reads its boot and process starts through (`/proc`, or `vendetta process-identity` on macOS). The bun tests resolve that import to the SDK's copy (`tests/interactive-helper.ts`).

## Behavior to preserve

These rules are the owner's: change them only when asked, and add new ones here, not to the root `AGENTS.md`.

- Questions need OpenCode's v2 SDK APIs; with `opencode attach` the plugin runs in the
  server, so that pane is process-only. Only the owner makes approval decisions.
- A dialog open in OpenCode's terminal never holds a message, which goes natively; a slash command, which is typed, is refused while one shows and the chat shows its text with Dismiss. `blocker` names only a dialog's header row; any other screen holds nothing.
- A root session's system prompt gets the owner's workflows (`vendetta workflow mine`, read at most every 30 s) through `experimental.chat.system.transform`; a subagent's gets none. The plugin file exports only the plugin: OpenCode calls each export as one.
- The first start after a plugin appears in a config folder waits while OpenCode installs its plugin package there from npm (about a minute, any plugin); later starts draw at once.

## Validation

The gate runs only fast Rust and unit tests; the integration tests below run at Deploy, and by hand (`tests/slot --integration python3 tests/X.py`) when you change what one checks.

`bun test tests/opencode.test.ts` (after `bun install --frozen-lockfile --ignore-scripts`)
for the plugin; `cargo test -p vendetta-harness-opencode` for conformance, resume, `install`, and `blocker`; live, `tests/opencode_unblock.py`.
