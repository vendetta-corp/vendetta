# OpenCode harness

Rules for `plugins/harness-opencode`. `src/titles.rs` reads titles, read-only, from
`opencode.db` only, never an agent's `OPENCODE_DB` or `opencode-CHANNEL.db`.

OpenCode 1 runs `integrations/opencode.ts`'s `server` in the terminal; 2 runs its `setup` in
the background server its terminals share, and `vendetta/tui.ts` in each terminal.

## Behavior to preserve

The owner's rules: change them only when asked; add new ones here.

- An OpenCode 2 terminal's session is only the one its own route shows; nothing in the
  server guesses. A subagent's commands are no agent's, and never the owner's.
- Under OpenCode 1's `opencode attach` the pane is process-only. Only the owner makes
  approval decisions.
- A dialog in the terminal never holds a message (it goes natively); a slash command
  (typed; run natively in 2) is refused while one shows.
- A root session's system prompt gets the owner's workflows; a subagent's gets none.
- OpenCode 2's terminal exits on `--model`: the plugin gives a launch's model to the first
  session (`src/flags.rs`).
- `opencode.ts` exports only its default: OpenCode 1 calls each export as a plugin.

## Validation

`bun install --frozen-lockfile --ignore-scripts`, then `bun test tests/opencode*.test.ts`;
`cargo test -p vendetta-harness-opencode`. By hand when you change this:
`tests/opencode_unblock.py` (OpenCode 1), `tests/opencode2_service.py` (2).
