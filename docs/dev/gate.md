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
- Doc caps and the map's coverage (`tests/agents_docs.rs`, `run.py --check` in 0.5 s), and the
  few light scripts left at `tier = "gate"` (`run.py --check` refuses a gate entry that needs
  an itest or release build, a fixed port, the desktop, a container or VM, isim, or the e2e).

Never in the gate: the `itest` build, python tests that start a worker, web e2e, website
builds, iOS builds, Podman, VMs. They are `tier = "deploy"`, which Deploy runs once a round
(`run.py --tier deploy`) with the gate's checks over the whole workspace.

## Slots

The gate's checks take no shared build slot. Light ones run at once in the tests slice
(`tests/slot --light`); a gate's cargo checks run one after another (they lock one target
folder anyway) in one of `VENDETTA_GATE_SLOTS` (4) gate slots (`tests/slot --gate`). Before
this, a warm gate waited 3-6 minutes behind members' builds on the two build slots.

## Numbers

2026-12-10, 32 cores, every command in the tests slice (half the cores). A one-line edit to
each file, `scripts/build-speed/gate_bench.sh` (wall time of `run.py FILE --run`). Host load
from other agents and a Deploy round as given.

Alone, warm target (load 17-22):

| change | wall | of it |
|---|---|---|
| `src/worker/alerts.rs` | 15 s* | nextest 13 s (157 tests), clippy 1.3 s |
| `crates/agents/.../annotations.rs` (5 packages) | 29 s | nextest 26 s (812 tests), clippy 5 s |
| `crates/base/src/listing.rs` (7 packages) | 29 s | nextest 17-26 s, clippy 4 s |
| `web/src/ui/AlertBanner.tsx` | 2 s | related tests 1.3 s, tsc 0.5 s |
| `docs/dev/hosts.md` | 5-13 s | agents_docs (relinks the `vendetta` test binary if stale) |
| `crates/protocol/src/agent.rs` (57 packages) | 83 s | build 38 s, 3,764 tests 40 s, clippy 16 s |

\* the measured run waited 216 s for a build slot first, before gate slots.

With three other gates started at the same moment (b1-b3: worker, agents, base edits in their
own warm worktrees):

ROUND3

A new worktree's first gate (cold target, dependencies from sccache): 110 s for the src/worker,
agents or base edit (nextest build ~110 s, clippy 40-47 s alongside).

The protocol edit is the outlier: 56 crates depend on `vendetta-protocol` directly, so its
gate builds and tests most of the workspace (83 s alone, 180-240 s beside three gates at load
50-70).

## Builds

- Profiles: dev and test already build dependencies at `opt-level = 2` without debug info and
  our crates with line tables, incrementally; dependencies come from sccache. Linking is under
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
