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
  (an app-rendering `*.test.tsx` only when it changed itself).
- The kit for iOS: `ios/scripts/kit.sh check`, in the `web` job.
- `ios/scripts/kit-test.sh`, `tests/agents_docs.py` and the light scripts at `tier = "gate"`. `run.py --check` refuses a gate
  entry that needs an itest or release build, a fixed port, the desktop, a container or VM, isim,
  or the e2e.

Never in the gate: the `itest` build, tests that start a worker, web e2e, website or iOS builds, Podman,
VMs. They are `tier = "nightly"`, or `"deploy"` for the smoke; `python3 tests/run.py --tier nightly FILE...`
lists those a change needs.

## On GitHub

`ci.yml` runs the gate on every pull request and on main, one job per `run.py` group; the job `gate` is
their result, all a merge waits for, and replaces a run here. After the merge main's run adds the Mac jobs
and the merge's nightly checks ([nightly.md](nightly.md)); `merged` names a red merge. Rerun a cancelled
Mac job (no Mac was free). `plan` names what is left. Only main saves caches.

## Budgets

The gate names what is over a limit and passes; nightly fails on it: a documentation size
(`tests/agents_docs.py`), a Rust test of 2 s or more, a light check over 20 s or its map entry's
`budget = SECONDS`. Nightly runs a slow one again and judges its own time (`tests/fixtures/own_time.py`),
a Rust test from 3 s: wall time less waits for a CPU or the disk; without cgroups (macOS, a container)
wall time.

Make it faster: wait on the event, not a fixed sleep; shorten the timer it waits out
(`VENDETTA_TEST_<NAME>_MS`); in the World, let `TIME_SCALE` pace it. Or mark it slow, moving it to
nightly, in the same change: `scripts/build-speed/gate_slow_tests.py --add BINARY TEST` for a Rust
test, `tier = "nightly"` for a check.

## Slots and builds

- `tests/slot` shares the machine between checkouts and keeps checks off the desktop; its header says how.
- `tests/worktree NAME [BASE]` makes a worktree in `vendetta-wt/` with a warm `target/debug`.
- Compiles are shared between checkouts: our crates' by `tests/fixtures/crate_cache.py`, dependencies' by
  sccache. Test code reads `CARGO_MANIFEST_DIR` at runtime (`std::env::var_os`): `env!` builds the
  checkout's path in, and the unit is never shared.
- Test builds carry no debug info (`.cargo/config.toml`); a user's `~/.cargo/config.toml` profile
  overrides Cargo.toml's.
