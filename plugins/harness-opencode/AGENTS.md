# OpenCode harness

Rules for `plugins/harness-opencode`.

## Files

- `src/lib.rs`: OpenCode as a harness: its declaration (launched, native questions and images, status from its plugin), its logo (`logo/`), resume by session, the unattended permission, and `install`, which writes the plugin and its interactive helper into OpenCode's plugins folder. `src/main.rs` is `run`.
- `integrations/opencode.ts`: the plugin OpenCode loads. It imports the interactive helper `install` writes beside it, `./.vendetta/interactive.ts`: the harness SDK's `install::interactive_helper`, shared with omp, whose `processIdentity` it reads its boot and process starts through (`/proc`, or `vendetta process-identity` on macOS). The bun tests resolve that import to the SDK's copy (`tests/interactive-helper.ts`).

## Behavior to preserve

These rules are the owner's: change them only when asked, and add new ones here, not to the root `AGENTS.md`.

- Questions need OpenCode's v2 SDK APIs; with `opencode attach` the plugin runs in the
  server, so that pane is process-only. Only the owner makes approval decisions.

## Validation

`bun test tests/opencode.test.ts` (after `bun install --frozen-lockfile --ignore-scripts`)
for the plugin; `cargo test -p vendetta-harness-opencode` for conformance, resume, and `install`.
