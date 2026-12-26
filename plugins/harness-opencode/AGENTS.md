# OpenCode harness

Rules for `plugins/harness-opencode`. `integrations/opencode.ts` is the plugin; it imports
`./.vendetta/interactive.ts`, which `install` writes beside it (shared with omp,
`plugins/harness-omp/AGENTS.md`). `src/titles.rs` reads titles, read-only, from
`opencode.db` only, never an agent's `OPENCODE_DB` or `opencode-CHANNEL.db`.

## Behavior to preserve

The owner's rules: change them only when asked; add new ones here.

- Questions need OpenCode's v2 SDK APIs; under `opencode attach` the plugin runs in the
  server, so that pane is process-only. Only the owner makes approval decisions.
- A dialog in OpenCode's terminal never holds a message (it goes natively); a slash command
  (typed) is refused while one shows. `blocker` names only a dialog's header row
  (`Title …… esc`).
- A root session's system prompt gets the owner's workflows (`vendetta workflow mine`, at
  most every 30 s) through `experimental.chat.system.transform`; a subagent's gets none.
- The plugin file exports only the plugin: OpenCode calls each export as one.
- The first start after a plugin appears in a config folder waits about a minute while
  OpenCode installs it from npm.

## Validation

`bun install --frozen-lockfile --ignore-scripts`, then `bun test tests/opencode.test.ts`;
`cargo test -p vendetta-harness-opencode`.
