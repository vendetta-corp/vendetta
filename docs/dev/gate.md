# The gate

What `python3 tests/run.py --changed main --run` runs. Owner's rule: a member's check before
merging takes at most about a minute and stays light; Deploy runs a smoke, nightly ([nightly.md](nightly.md)) the heavy work. Setting up a
machine to run it: [machine-setup.md](machine-setup.md); build costs: [build-speed.md](build-speed.md).

## What it runs

- `rustfmt --check` on the changed Rust files.
- `cargo clippy --all-targets` and `tests/rust-tests --gate` on the packages holding a changed
  file and their direct dependents. A fixture folder counts for the packages whose code names it.
  Cargo.lock or the workspace manifest runs clippy over the workspace and no tests.
- `--gate` is nextest's `gate` profile (`.config/nextest.toml`): every test less those marked slow,
  which nightly runs.
- Web: `bun run check:gate` (tsc against a debug build of the kit) and `bun run test:related FILES`
  (an app-rendering `*.test.tsx` only when it changed itself, but `person-sidebar.test.tsx` with what it draws).
- `tests/agents_docs.py` and the light scripts at `tier = "gate"`. `run.py --check` refuses a gate
  entry that needs an itest or release build, a fixed port, the desktop, a container or VM, isim,
  or the e2e.

Never in the gate: the `itest` build, tests that start a worker, web e2e, website or iOS builds, Podman,
VMs. They are `tier = "nightly"`, or `"deploy"` for the smoke.

## On GitHub

`ci.yml` runs the gate on every pull request and on main, one job per `run.py` group (`lint`, `rust`,
`web`, `other`); the job `gate` is their result and replaces a run here. `macos` and `dictation-macos` are
apart: where they run they must be green too; rerun a cancelled one (no Mac was free).
`plan` names on the run's page what is left: a gate check with `hosted = false`, to run here before
merging (none today), Deploy's, and nightly's. Only main saves caches.

## Budgets

The gate fails on a new slow test:

- A Rust test the gate runs taking 2 s or more. It reruns, at most twice, and fails only if it takes
  3 s or more of its own time each time. No report of this run, or no rerun, fails too.
- A light check over 20 s, or its map entry's `budget = SECONDS`. It reruns alone first and fails only
  if its own time is over it there; one that fails only there is reported as a flake.

Own time (`tests/fixtures/own_time.py`) is wall time less waits for a CPU or the disk, so load never
fails it, but can hide a slow wait: `not judged` names the test. Without cgroups (macOS, a container:
GitHub's gate) wall time counts. A gate reruns only its failed tests, and none that were over budget.

Make it faster: wait on the event, not a fixed sleep; shorten the timer it waits out
(`VENDETTA_TEST_<NAME>_MS`); in the World, let `TIME_SCALE` pace it. Or mark it slow, moving it to
nightly, in the same change: `scripts/build-speed/gate_slow_tests.py --add BINARY TEST` for a Rust
test, `tier = "nightly"` for a check.

`tests/sleeps.py` fails on a fixed sleep a change adds to test code. A wait the test needs, such as a
window where nothing may happen, carries `sleep-ok: WHY` on its line or the line above.

`run.py --trend` prints Deploy's `slower:` lines (20% over the last five rounds' median) from `~/.local/state/vendetta-tests/runs.jsonl`.

## Slots and builds

- `tests/slot` shares the machine between checkouts and keeps checks off the desktop; its header says how.
- `tests/worktree NAME [BASE]` makes a worktree in `vendetta-wt/` with a warm `target/debug`.
- Compiles are shared between checkouts: our crates' by `tests/fixtures/crate_cache.py`, dependencies' by
  sccache. Test code reads `CARGO_MANIFEST_DIR` at runtime (`std::env::var_os`): `env!` builds the
  checkout's path in, and the unit is never shared.
- Test builds carry no debug info (`.cargo/config.toml`); a user's `~/.cargo/config.toml` profile
  overrides Cargo.toml's.
