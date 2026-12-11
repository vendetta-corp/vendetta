# The gate

What `python3 tests/run.py --changed main --run` runs, why, and what it costs. Owner's rule
(2026-12-10): a member's check before merging takes at most about a minute and stays light;
only Deploy does heavy work. Setting up a machine to run it: [machine-setup.md](machine-setup.md).

## What it runs

- `rustfmt --check` on the changed Rust files.
- `cargo clippy --all-targets` and `tests/rust-tests --gate` on the packages holding a changed
  file and their direct dependents (cargo metadata), not the whole reverse closure. A fixture
  folder counts for the packages whose code names it. Cargo.lock or the workspace manifest
  runs clippy over the workspace and no tests.
- `--gate` is nextest's `gate` profile (`.config/nextest.toml`): every test less those that
  took 2 s or more, which Deploy runs. `python3 scripts/build-speed/gate_slow_tests.py LOG...`
  rewrites the list from nextest output.
- Web: `bun run check:gate` (tsc, incremental, against a debug build of the kit) and
  `bun run test:related FILES` (the Node unit tests importing a changed `web/src` file, four
  workers; an app-rendering `*.test.tsx`, ~12 s each, only when it changed itself).
- Doc caps and the map's coverage (`tests/agents_docs.py`, 1 s, builds nothing), and the
  few light scripts left at `tier = "gate"` (`run.py --check` refuses a gate entry that needs
  an itest or release build, a fixed port, the desktop, a container or VM, isim, or the e2e).

## Budgets

A new slow test slows every member's gate, so the gate fails on one:

- A Rust test the gate runs taking 2 s or more (`tests/fixtures/gate_budget.py`, from nextest's
  JUnit report). It runs again alone, twice at most; it fails only if 3 s (1.5x) or more each
  time. Alone means one test thread, beside other gates and Deploy: the margin keeps a 1.8 s
  test from failing changes that never touched it under load, where waiting for the exclusive
  slot would hold the gate behind Deploy's integration tests. A test between 2 and 3 s alone
  passes; Deploy's trend reports it as it grows. A gate whose nextest passed without writing
  this run's report, or a rerun that did not run (a build error, a bad filter), fails.
- A light check (not cargo's) taking over 20 s, or its map entry's `budget = SECONDS`; it runs
  again alone first, in the exclusive slot. One that fails there is reported as a flake.

Make it faster: wait on the event, not a fixed sleep; shorten the timer it waits out
(`VENDETTA_TEST_<NAME>_MS`); in the World, let `TIME_SCALE` pace it. Or mark it slow, which
moves it to Deploy, in the same change, where review sees it: a Rust test's line in
`.config/nextest.toml`'s gate filter (`scripts/build-speed/gate_slow_tests.py --add BINARY
TEST`), a check's `tier = "deploy"`.

`tests/sleeps.py` fails on a fixed sleep a change adds to test code (`#[cfg(test)]` modules and
test files: `thread::sleep`, tokio's `sleep`, `time.sleep`, `waitForTimeout`, a `setTimeout`
promise). A sleep in a loop that checks a condition each step (a `while`, or one that breaks or
returns) is polling, and fine. A wait the test needs, such as a window in which nothing may happen,
carries `sleep-ok: WHY` on its line or the line above. What it cannot tell, by design: a `while`
loop, or a C-style `for` whose condition checks more than its counter, counts as polling whatever
it checks; a `break` or `return` anywhere in a loop's body, even
in an inner loop, does too; the loop is found by indentation, so a sleep on a line of its own
inside a one-line loop is read alone; a sleep behind a helper of another name is not seen.

Each `run.py --run` is kept in `~/.local/state/vendetta-tests/runs.jsonl`
(`tests/fixtures/trend.py`, under a lock beside it), each check's time in the run itself, not in
a rerun. After a Deploy round, run.py prints `slower:` lines for what is 20% or
more over the median of the last five rounds, past a floor for noise: the deploy tier and its
checks, the gate's Rust tests as the round's whole run timed them, and the members' gates since
the last round by kind of check. `run.py --trend` prints the last round's again.

Never in the gate: the `itest` build, python tests that start a worker, web e2e, website
builds, iOS builds, Podman, VMs. They are `tier = "deploy"`, which Deploy runs once a round
(`run.py --tier deploy`) with the gate's checks over the whole workspace.

## Slots

The gate's checks take no shared build slot and run in `vendetta_tests-gate.slice`, a child of
the tests slice weighted ten times a check's scope, so they go ahead of Deploy's work. Light ones run at once in the tests slice
(`tests/slot --light`); a gate's cargo checks run one after another (they lock one target
folder anyway) in one of `VENDETTA_GATE_SLOTS` (4) gate slots (`tests/slot --gate`). Before
this, a warm gate waited 3-6 minutes behind members' builds on the two build slots.
A command already in a build or gate slot that runs `tests/slot` again (`tests/config_docs.py
--write`'s cargo test) runs in place (`VENDETTA_SLOT_HELD`): two such held both build slots,
each waiting for a third.

## Numbers

2026-12-10, 32 cores, every command in the tests slice (half the cores). A one-line edit to
each file, `scripts/build-speed/gate_bench.sh` (wall time of `run.py FILE --run`), bytes written
by the gate slice and sccache from `scripts/build-speed/gate_io.sh`. Other agents' builds ran
throughout (load as given).

Alone, warm target, final settings (load 37-55):

| change | wall | written | of it |
|---|---|---|---|
| `src/worker/alerts.rs` (1 package) | 18 s | 168 MiB | nextest 158 tests, clippy |
| `crates/agents/.../annotations.rs` (5 packages) | 34-39 s | 0.9 GiB | nextest ~810 tests, clippy 5 s |
| `crates/base/src/listing.rs` (7 packages) | 28 s | 1.0 GiB | nextest ~830 tests, clippy 4 s |
| `web/src/ui/AlertBanner.tsx` | 2.6 s | 6 MiB | related tests 1.3 s, tsc 0.5 s |
| `docs/dev/hosts.md` | 1.1 s | 0 | `tests/agents_docs.py` |
| `crates/protocol/src/agent.rs` (57 packages) | 83 s* | | build 38 s, 3,764 tests 40 s, clippy 16 s |

\* before the test-profile and slow-test changes.

What a warm Rust gate writes, after them: each recompiled crate's incremental state
(`dep-graph.bin` 25-64 MiB and `query-cache.bin` 20-33 MiB, per profile: test lib, test
harness, clippy lib, clippy tests), the relinked test binaries (30-100 MiB) and rlibs. Before:
the src/worker gate wrote 388 MiB in 29 s and the agents gate 1.2 GiB, with test binaries ~40%
DWARF and the 192 MiB `vendetta` binary relinked for the doc caps test.

With three other gates started at the same moment (their own warm worktrees, edits to
src/worker, agents, base):

| change | gate slots, load 20-55 | + slow tests out, cargo serialized; a Deploy round, load 42-70 | + gate slice weighted, load 76 |
|---|---|---|---|
| src/worker | 59 s (clippy re-checked a rebase) | 93 s | 47 s |
| agents | 56 s | 129 s | |
| base | 46 s | 84 s | |
| protocol | 237 s | | |
| web | 7 s | 4 s | |
| docs | 31 s (Rust doc test) | 18 s | |

The others' gates took 19-104 s in the same rounds. With a Deploy round in the same slice the
gates competed with its integration tests at equal weight; the gate slice's weight (last
column) puts them first. Under that load the long poles are tests that stretch with CPU
contention (#421: `world::auto_delete` and `world::ephemeral`, 0.7-1.6 s alone, 35-65 s there).

A new worktree's first gate, 2026-12-11, src/worker edit, alone (load 13-21):

| target | wall | CPU | written |
|---|---|---|---|
| cold (dependencies from sccache) | 134 s | 465 s | 3.2 GiB |
| reflink copy of a warm target, built at its own path | 132 s | 387 s | 3.3 GiB |
| seeded by `tests/worktree` | 22 s | 133 s | 157 MiB |
| the same worktree's second gate (warm) | 20 s | 126 s | 157 MiB |

Seeded, the edit recompiles `vendetta` alone (test build 4 s, its test binary rebuilt for the new
checkout's path); the rest is its tests. A
seed whose commit differs in a widely used crate (`protocol`) costs what a warm worktree pays to
build that change: 116 s for ten merges.

The protocol edit is the outlier: 56 crates depend on `vendetta-protocol` directly, so its
gate builds and tests most of the workspace.

## Builds

- Test builds carry no debug info (`.cargo/config.toml`; a user's `~/.cargo/config.toml`
  profile would override Cargo.toml's): test binaries ~40% smaller, a failing test still names
  its file and line. Builds to run (dev) and clippy keep line tables. Dependencies build at
  `opt-level = 2` without debug info and come from sccache; our crates build incrementally,
  whose state is most of what a warm gate writes (4-10x faster rebuilds). Linking is under
  0.5 s per binary with LLD ([build-speed-measurements.md](build-speed-measurements.md)), so
  linker or `split-debuginfo` changes have nothing to win. The gate's gain is building less:
  no `itest` (release code), no release or wasm-profile builds, the packages a change reaches.
- Feature unification differs with the `-p` set (`resolver.feature-unification = "workspace"`
  is still unstable on cargo 1.100); dependencies a different set needs come from sccache.
- A new worktree gets a warm `target/debug`: `tests/worktree NAME [BASE]` (BASE main) makes it
  in `vendetta-wt/` with a reflink copy of the closest warm checkout's (under that one's cargo
  build lock, about a second; one a build holds is passed over), and `tests/slot` seeds a
  checkout with no `target/debug` the same way before its first build. Files equal in both take
  the seed's times, so cargo finds what was built from them fresh.
- Our crates compile (`tests/fixtures/rustc-wrapper`, which `tests/slot` sets as cargo's
  `RUSTC_WRAPPER`) with the checkout bound at one path, `~/.cache/vendetta/checkout`, in a bwrap
  mount namespace of their own: rustc's incremental caches hold the absolute paths of the sources,
  the target and the working folder, so a copy's would otherwise be thrown away. Only rustc's
  arguments and working folder move: cargo, nextest and the tests run outside (in a user namespace
  root's files read as `nobody`, which ownership checks refuse), and the environment keeps the
  real paths, so `CARGO_MANIFEST_DIR` and `CARGO_BIN_EXE_*` name the real checkout. Cargo does
  not track `CARGO_MANIFEST_DIR`: the copy leaves out every unit whose dep-info records a value
  naming the seed's checkout (tests reading fixtures), and those rebuild, incrementally.
  Dependencies go to sccache as before. `VENDETTA_FIXED_ROOT=0` compiles in place.
