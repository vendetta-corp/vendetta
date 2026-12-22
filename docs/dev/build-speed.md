# Build speed

Where Rust build time goes and the rules that keep it down. The gate's own costs: [gate.md](gate.md).

## Where time goes

- An edit in `protocol` or `app-wire` rebuilds ~58 dependent crates (13-23 s per profile, against
  ~2-6 s for a layer or plugin), in each of several profiles: keep churn in those crates low.
- The cold critical path is `app-wire` → `protocol` → `harness` → `base` → `agents` → `people` →
  `projects` → `coordinator` → `vendetta`. `protocol`'s cost is its front end: serde and
  JsonSchema derives.
- Macro expansion is not incremental; heavy macros (`anyhow::ensure!`, `json!`, derives) cost
  every rebuild of a large crate.

## Rules

- One feature set for build and test. No behaviour depends on a feature: a feature that differs
  between `cargo build` and `cargo test` compiles `protocol` and its dependents twice. So
  JsonSchema stays unconditional; chat-router's `testing` is the one exception (it changes timings).
- A test that reaches a harness, tmux, or the plugins first calls `vendetta_layers_testing::serve()`
  (a dev-dependency only).
- `protocol` does not depend on `kit`; shared wire types (`live`, `ui`, `names`) live in `app-wire`.
- Layers are crates: `vendetta-base` < `-agents` < `-people` < `-projects` < `-coordinator` < the
  binary (`crates/NAME/src`, modules keeping their paths). Code names another layer's items by its
  crate (`vendetta_agents::agents::relay`), with no crate-root aliases or re-exports. The bottom
  layer is `base` (`core` clashes with Rust's).
- What a layer asks of the ones above is a trait it names (`agents::above`, `people::above`),
  answered by `vendetta-projects` and registered from `main` (`projects::above::install`). One handle
  trait per layer, installed by `control::methods::install_handles`. A unit test that opens a handle
  or reaches a registered trait calls those installers first; a lower crate's tests use
  `agents::above::stand_in`. Tests that need the binary's registrations stay in the binary.
- `vendetta-agents` names smallvec with `union` and `const_generics` (the HUD's glib turns them on
  in workspace test runs); without that pin, `cargo build` after a test run rebuilds most crates.
- Plugin bins with no tests of their own set `test = false`.
- Any `RUSTC_BOOTSTRAP` change, or a profile override by env, dirties proc-macro2, anyhow, thiserror,
  and everything above them.

## Not worth it

Linker changes, `split-debuginfo`, `opt-level = 1` for itest, deduplicating dependencies, features per
plugin, one test binary, nightly-only flags.

## Scripts

`scripts/build-speed/`: `scc.py DIR DEPTH` (module cycles), `items.py DEPTH` (items per edge),
`timings.py HTML` (cargo `--timings` summary and critical path), `edits.sh WT PROFILE OUT FILE...`
(one-line edit rebuild times). Expansion sizes: `RUSTC_BOOTSTRAP=1 cargo rustc -p CRATE --lib
-- -Zmacro-stats`; passes: `-Ztime-passes`.
