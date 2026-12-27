# Build speed

Where Rust build time goes and the rules that keep it down. The gate's own costs: [gate.md](gate.md).

## Where time goes

- An edit in `protocol` or `app-wire` rebuilds most other crates, in each of several profiles: keep churn in those crates low.
- Every rebuild of a large crate expands its heavy macros again (`anyhow::ensure!`, `json!`, derives).

## Rules

- One feature set for `cargo build` and `cargo test`, else `protocol` and its dependents compile twice:
  no behaviour depends on a feature, and JsonSchema stays unconditional. The one exception is
  chat-router's `testing` (timings).
- A test that reaches a harness, tmux, or the plugins first calls `vendetta_layers_testing::serve()`
  (a dev-dependency only).
- `protocol` does not depend on `kit`; shared wire types (`live`, `ui`, `names`) live in `app-wire`.
- Layers are crates: `vendetta-base` < `-agents` < `-people` < `-projects` < `-coordinator` < the
  binary (`crates/NAME/src`, modules keeping their paths). Code names another layer's items by its
  crate (`vendetta_agents::agents::relay`), with no crate-root aliases or re-exports.
- What a layer asks of the ones above is a trait it names (`agents::above`, `people::above`),
  answered by `vendetta-projects` and registered from `main` (`projects::above::install`). One handle
  trait per layer, installed by `control::methods::install_handles`. A unit test that opens a handle
  or reaches a registered trait calls those installers first; a lower crate's tests use
  `agents::above::stand_in`. Tests that need the binary's registrations stay in the binary.
- `vendetta-agents` names smallvec with `union` and `const_generics` (the HUD's glib turns them on
  in workspace test runs); without that pin, `cargo build` after a test run rebuilds most crates.
- Plugin bins with no tests of their own set `test = false`.
- A changed `RUSTC_BOOTSTRAP` or profile override by env rebuilds proc-macro2, anyhow, thiserror, and all above.

## Not worth it

Linker changes, `split-debuginfo`, `opt-level = 1` for itest, deduplicating dependencies, features per
plugin, one test binary, nightly-only flags.

## Scripts

`scripts/build-speed/`: `scc.py DIR DEPTH` (module cycles), `items.py DEPTH` (items per edge),
`timings.py HTML` (cargo `--timings` summary and critical path), `edits.sh WT PROFILE OUT FILE...`
(one-line edit rebuild times). Expansion sizes: `RUSTC_BOOTSTRAP=1 cargo rustc -p CRATE --lib
-- -Zmacro-stats`; passes: `-Ztime-passes`.
