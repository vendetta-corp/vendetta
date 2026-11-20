# Aider harness

Rules for `plugins/harness-aider`.

## Files

- `src/lib.rs`: Aider as a harness Vendetta only observes: how its processes are told apart, its logo (`src/logo.svg`), the hook events its launcher records, and `install`, which writes the launcher to `~/.local/bin/vendetta-aider`. `src/main.rs` is `run`.
- `integrations/vendetta-aider`: the launcher. It runs Aider in the Python of the owner's own `aider-chat` and reports its lifecycle through `vendetta-harness-aider hook`, found beside it, on `PATH`, or at `VENDETTA_AIDER_HOOK`.

## Behavior to preserve

These rules are the owner's: change them only when asked, and add new ones here, not to the root `AGENTS.md`.

- The launcher is an opt-in, version-gated in-process observer: keep provider answers
  unchanged, nested prompts in approval, unsupported versions unknown, and session IDs
  empty. Only an agent running the launcher records hooks.

## Validation

Launcher changes use `python3 tests/aider_launcher.py` and an owned real
`aider-chat==0.86.2` smoke run; keep model traffic on a synthetic loopback fixture.
`cargo test -p vendetta-harness-aider` covers conformance, the hook mapping, and `install`.
