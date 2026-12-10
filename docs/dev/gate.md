# The gate

What `python3 tests/run.py --changed main --run` runs, why, and what it costs. Owner's rule
(2026-12-10): a member's check before merging takes at most about a minute and stays light;
only Deploy does heavy work.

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

Never in the gate: the `itest` build, python tests that start a worker, web e2e, website
builds, iOS builds, Podman, VMs. They are `tier = "deploy"`, which Deploy runs once a round
(`run.py --tier deploy`) with the gate's checks over the whole workspace.

## Slots

The gate's checks take no shared build slot and run in `vendetta_tests-gate.slice`, a child of
the tests slice weighted ten times a check's scope, so they go ahead of Deploy's work. Light ones run at once in the tests slice
(`tests/slot --light`); a gate's cargo checks run one after another (they lock one target
folder anyway) in one of `VENDETTA_GATE_SLOTS` (4) gate slots (`tests/slot --gate`). Before
this, a warm gate waited 3-6 minutes behind members' builds on the two build slots.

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

A new worktree's first gate (cold target, dependencies from sccache): 110 s for the src/worker,
agents or base edit (test build ~110 s, clippy 40-47 s alongside).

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
- A new worktree starts cold for our crates: a reflink copy of a warm target rebuilds all of
  them (rustc's incremental caches name the checkout's and target's absolute paths;
  build-speed-measurements.md, "Worktree seeding"). A fixed build path would fix it, but
  sccache's server runs compiles at the client's paths, so a per-build mount namespace breaks
  it. The first gate in a new worktree takes about two minutes; members' own `cargo check` /
  `nextest -p` while working warm the same target.
