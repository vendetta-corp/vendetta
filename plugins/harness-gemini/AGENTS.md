# Gemini harness

Rules for `plugins/harness-gemini`.

## Files

- `src/lib.rs`: Gemini CLI as a harness Vendetta only observes: how its processes are told apart (its `gemini` executable and the Node scripts of `@google/gemini-cli`), its logo (`src/logo.svg`), and the observer hooks `install` merges into `~/.gemini/settings.json`, each running `vendetta-harness-gemini hook`. `src/main.rs` is `run`.

## Behavior to preserve

These rules are the owner's: change them only when asked, and add new ones here, not to the root `AGENTS.md`.

- Installing hooks preserves Gemini's enable and trust settings and every other hook.
- A hook records no prompt, answer, tool name, or tool argument; an unknown or malformed
  notification records `unknown`, never a writable state.

## Validation

`cargo test -p vendetta-harness-gemini`: conformance over its fixtures, the hook mapping, and the settings merge.
