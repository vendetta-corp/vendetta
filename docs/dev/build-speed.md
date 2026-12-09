# Build speed

Where Rust build time goes and the plan to cut it. Measured 2026-12-09 on the owner's host (32
cores, rustc 1.100, LLD, sccache for dependencies, incremental for our crates) through
`tests/slot` (`CARGO_BUILD_JOBS=8`, the tests slice), load < 16 at start. Other teams' builds
ran alongside, so treat single numbers as ±15%.

## Summary

- An edit in src/ rebuilds in 5-6 s per profile; in `protocol`, `kit` or `app-wire` 13-23 s,
  because ~58 crates sit on them. A change runs 3-5 profiles (itest, dev tests, clippy, often
  debug/release), so one src/ edit costs ~17 s of builds and one protocol edit ~45 s.
- A new worktree's cold build: itest 126 s, dev tests 87 s, clippy 53 s, plus 74 s more when
  `cargo build` follows `cargo test` in the same target (features differ).
- The critical path is a chain: `app-wire` → `kit` → `protocol` (40 s) → `secrets` (16 s) →
  `vendetta` (65 s). Parallelism averages 3.8-5.8 of 8 jobs; the last 65 s run one rustc.
- The biggest cheap wins are profile and feature settings, not the crate split: itest
  `lto = "off"` (-20% CPU of our crates), JsonSchema behind a feature (-24% of protocol's
  expanded code), `kit` out of `protocol`, one feature set for build and test.
- #347 (new worktree recompiles our crates): copying a warm target doesn't help, with or
  without path remapping; rustc's incremental caches are bound to the folder. Building less is
  the fix.
- Splitting src/ is a large refactor of one 100k-line cycle. Measured upside: cold critical path
  ~65 → ~25-30 s, src/ edits ~5.5 → ~2.5-3 s per profile. Worth it after the cheap wins.

## What a Rust change builds

A diff touching Rust selects, from `tests/map.toml`: `itest` (release code, 256 CGUs),
`tests/rust-tests` (101 test binaries, then doc tests), `cargo clippy --workspace
--all-targets` (check-mode metadata of every crate and test target), and often `release` or
`debug`. Each type-checks every crate it reaches again.

## Shape of the code

| crate | lines (incl. tests) | workspace crates that depend on it |
|---|---|---|
| `vendetta` (src/, one bin crate, no lib) | 128k (101k non-test) | 0 |
| apps/tui | 68k | 0 |
| crates/chat-router | 49k | 3 |
| plugins/app | 44k | 0 |
| crates/kit | 22k | 59 (through protocol) |
| crates/protocol | 21k | 58 |
| crates/app-wire | 5k | 60 |

- `protocol` depends on `kit` for six items: `live::{Content, Update}`, `ui::{Page, Patch}`,
  `names`, `constants::CHATS`.
- `protocol` expands to ~330k lines (`-Zmacro-stats`): `derive(Deserialize)` 165k (782 uses),
  `derive(JsonSchema)` 75k (771), `derive(Serialize)` 26k, `json!` 16k. Its source is 21k.
- `vendetta` expansion: `anyhow::ensure!` 58k lines from 984 uses (its recursive parser),
  `derive(Deserialize)` 32k, `json!` 22k, clap `Subcommand` 18k. Expansion is not incremental:
  1.3 s of every src/ rebuild.

### src/ module graph

`crate::` references between modules, test code excluded (`scripts/build-speed/scc.py src 2`,
`items.py 2`):

- Top level: 20 of 23 modules form one cycle (99.7k of 101k lines). Only `listing`,
  `config_keys` and `main` are outside it.
- Two levels down: one cycle of 88 modules, 82k lines; 69 modules (18.8k lines) are acyclic.
- Largest modules: `people::sandboxes` 13.5k, `control::methods` 9.9k, `control::server` 3.5k,
  `people::peers` 3.4k, `projects::reconcile` 3.2k, `plugins::install` 3.1k, `people::sharing`
  3.1k.

What ties the cycle (distinct items referenced against the intended layering):

| edge | items | what |
|---|---|---|
| config → agents, people, worker, workflows, claude_proxy | 25 | each area's `Settings` + `validate` live in the area; `Config` aggregates them |
| * → control::methods::Control | ~10 modules | `Control` is the shared handle every area takes |
| agents → chooser::history | 15 | agent history journal lives under chooser |
| agents/scheduling/terminals → worker | `timer`, `in_worker`, `coordinator::worker_id`, `shared::*`, `proxies::launch_*` | worker utilities used as a base |
| terminals → agents::launch | 15 | launching is called from the terminal layer |
| secrets, proxies, git_proxy, hosts → people | 5-9 each | person/sharing lookups |

apps/tui is one cycle too (49k of 50k non-test lines); plugins/app has one 24.5k-line cycle;
chat-router is mostly acyclic (21k of 28k lines outside its 7k cycle).

## Measurements

### Cold builds (new target, dependencies from sccache)

| build | wall | CPU (all / our crates) | parallelism | longest units |
|---|---|---|---|---|
| itest | 126 s | 594 / 388 s | 4.7 | vendetta 65, protocol 40, chat-router 28, tui 26, app 20, secrets 16 |
| itest, `lto = "off"` | 120 s* | 640 / 312 s | 5.3 | vendetta 50, protocol 32, tui 22, chat-router 21, app 18, secrets 16 |
| dev tests (`cargo test --no-run`) | 87 s | 502 / 354 s | 5.8 | vendetta test 40 + bin 35, protocol test 24 + lib 20, tui test 18, app test 17 |
| clippy all targets | 53 s | 234 / 203 s | 4.4 | vendetta check-test 24 + check 20, protocol 17 + 16, tui 11 |
| `cargo build` after `cargo test`, same target | 74 s | | | 80 units: protocol and every dependent, gtk/pipewire/ratatui deps |

\* dependencies missed sccache under the changed profile and started 6 s later; with them
cached the wall is ~105 s.

Critical path, itest: `app-wire` 13 s → `kit` 12 s → `protocol` 40 s → `secret-exec` →
`secrets` 16 s → `vendetta` 65 s. Dev tests: `app-wire` → `kit` → `protocol` 20 s → `media` →
`harness` 8 s → `vendetta` test 40 s.

`vendetta` itest, `-Ztime-passes`, full compile 52.6 s: codegen 21 s (of it LLVM passes 13 s),
local ThinLTO across the 256 CGUs 19 s, monomorphization 6.5 s, borrow check 5.2 s, type check
4.1 s, expansion 1.3 s, link 0.4 s. `lto = "off"`: 39.6 s. `opt-level = 1` with it: 44.5 s (no
gain). Linking is not a cost anywhere (< 0.5 s per binary, LLD).

`protocol` itest, full 32.5 s: borrow check 6.7, type check 6.2, metadata 5.5, ThinLTO 4.7,
LLVM 3.1, codegen 2.8, expansion 2.4 s. Front end ~21 s: the derives.

### Edit rebuilds (one-line edit, warm incremental target)

Seconds, as cargo reports them; itest mean of 2.

| edited file | itest | dev tests | clippy |
|---|---|---|---|
| src/main.rs | 4.8 | 6.3 | 6.1 |
| src/people/sandboxes/route.rs | 5.0 | 6.8 | 6.2 |
| src/control/methods.rs | 5.3 | 6.3 | 5.6 |
| src/agents/discovery.rs | 5.9 | 6.1 | 5.1 |
| crates/secrets/src/lib.rs | 6.8 | 7.1 | 5.5 |
| crates/protocol/src/agent.rs | 13.0 | 18.3 | 13.4 |
| crates/kit/src/text.rs | 13.4 | 22.8 | 13.0 |
| crates/app-wire/src/lib.rs | 15.8 | 21.6 | 14.5 |
| apps/tui/src/ui.rs | 2.0 | 3.2 | 2.1 |
| crates/chat-router/src/router.rs | 3.4 | 3.6 | 2.8 |
| plugins/app/src/app.rs | 2.1 | 2.1 | 1.7 |

`vendetta` itest incremental after a src/main.rs edit, 5.5 s: expansion 1.3, codegen 1.3,
partition 0.6, monomorphization 0.6, saving the dep graph 0.5, ThinLTO 0.3, link 0.3, type check
0.3 s. Most of it scales with the crate's size, not the edit's.

### Worktree seeding (#347)

A warm itest target copied into a new worktree with `cp -a --reflink=always` (8.9 GB, 12 s on
btrfs): dependencies stay fresh, all 78 units of our crates rebuild, because the checkout gave
every source a newer mtime. Their CPU was 455 s against 388 s cold: rustc's incremental caches
hold absolute paths, so the copied ones are read and thrown away. Seeding as is gains nothing
over sccache.

With `-Zremap-cwd-prefix=.` on both builds (same flag in every checkout) and the sources
touched as a checkout leaves them: still all 78 units, 470 s CPU. The caches are bound to more
than the source paths (the target folder's own paths reach every crate through `--extern` and
`-L`). In the same folder, a touch-only rebuild takes ~10 s (#287).

So a new worktree's cold build can only shrink by building less (Phases 1-3) or by building at
one fixed path: a shared `CARGO_TARGET_DIR` per profile, or each build run from a fixed mount of
the checkout. Both serialize builds on cargo's lock or thrash its fingerprints between branches;
not recommended at our build concurrency.

Also: any `RUSTC_BOOTSTRAP` change dirties proc-macro2, anyhow and thiserror and everything above
them (their build scripts watch it); a profile override by env does the same through sccache
misses.

### Not worth it

- Duplicate dependencies (`cargo tree -d`): syn 2+3 (clap_derive), toml 0.9+1.1 (gtk's
  system-deps), digest/getrandom pairs (tungstenite), nom/itertools/shlex (bindgen). sccache
  holds them; they only cost a cold cache.
- `debug = 0` for dev (now `line-tables-only`): the cold tests build under it was not
  comparable (dependencies missed sccache, load doubled) and wrote the same 8.5 GB; expect little.
- Linker: rustc already links with LLD; no binary links for more than 0.5 s.
- `opt-level = 1` for itest: slower than 2-3 with `lto = "off"` (44.5 vs 39.6 s).
- One test binary: the 101 are each crate's own unit tests; 13 plugin bins have an empty test
  harness (their tests are in the lib). `test = false` on those bins saves 13 links, ~1 s each.
- Feature flags per plugin: plugins are separate binaries already, and cargo builds only what a
  binary needs. The one flag that pays is JsonSchema in `protocol` (below).

## Plan

Phases in order; each is independent and committable. Wins are per change unless stated.

### Phase 1: profiles and features (small diffs, any time)

1. itest `lto = "off"` (no local ThinLTO across CGUs). Win: -20% of our crates' itest CPU,
   vendetta 65 → 50 s and protocol 40 → 32 s cold, ~-20 s on the cold critical path. Risk:
   itest binaries a little slower at run time; measure tests/server_bench.py before/after.
2. One feature set for build and test: enable `isolated-dirs` (protocol), `samples` (secrets),
   `conformance` (harness) in normal dependencies, or gate them by a runtime env instead, so
   `cargo build` and `cargo test` share artifacts. Win: 74 s and ~1/3 of a cold target's disk
   per new worktree that runs both. Risk: test-only code ships in the binary; check each feature
   for anything it must not.
3. `test = false` on the 13 plugin bins whose tests are in the lib. Win: ~10 s CPU per cold
   tests build. Risk: none.

### Phase 2: shrink the bottom of the graph (touches protocol, kit, app-wire)

1. Move the six items `protocol` uses from `kit` into `app-wire` (or a tiny crate). Win: a
   `kit` edit rebuilds 8 crates instead of 59 (13-23 s → ~3-5 s); `kit` (12 s) leaves the cold
   critical path. Risk: low; the web and iOS bindings import those types from kit, re-export them.
2. JsonSchema derives behind a `schema` feature of `protocol`, `app-wire` and `kit`, on only for
   the worker's `schema` method and the schema checks. Win: -24% of protocol's expanded code;
   expect protocol 40 → ~30 s cold and -3-5 s per protocol edit across dependents' metadata.
   Catch: a workspace build unifies features, so if the worker enables `schema` every crate gets
   it. The worker must not need it: serve `vendetta api schema` from the committed
   `docs/schema/*.json` (`include_str!`) and generate those only in the schema test. Risk: low
   once that holds; the schema checks keep the file current.
3. Split `protocol` by audience: wire core (frames, events, client) vs. per-area rpc modules, so
   a plugin that only speaks the core rebuilds on core edits only. Win: protocol edits rebuild
   the subset of 58 crates that use the area. Risk: medium; many plugins use rpc types.

### Phase 3: break the src/ cycle (needs everyone's src/ work merged first)

Order, bottom up; each step is moves and imports, no behavior change:

1. `vendetta-core` crate: `config` types plus every area's `Settings`/`validate` (moved out of
   agents, people, worker, workflows, claude_proxy), `listing`, `config_keys`, `worker::timer`,
   `in_worker`, state paths, `worker::coordinator::worker_id`, `chooser::history` (the agent
   journal). ~6k lines. Breaks the config, terminals-, scheduling- and agents→worker ties.
2. A `Control` trait (or a narrow handle struct) in core, implemented by `control::methods`;
   areas take it instead of the concrete type. Breaks the `* → control` edges.
3. Area crates over core, each depending only downward:
   - `vendetta-agents` (agents, terminals, hosts; ~26k): needs `agents → people/projects/
     workflows` calls (≈20 items) moved behind core traits or into callers.
   - `vendetta-people` (people incl. sandboxes, proxies, git_proxy, claude_proxy, claude_login,
     secrets; ~33k): biggest; `people::sandboxes` 13.5k could be its own crate later.
   - `vendetta-projects` (projects, workflows, scheduling; ~14k).
   - `vendetta-coordinator` (coordinator, update; ~10k): already almost a leaf (its back edges
     go to worker, 12 items).
   - The binary keeps `control`, `worker`, `chooser`, `plugins`, `tools`, `main` (~25k).
4. Expected win, from the measurements above: cold `vendetta` 65 s on one rustc becomes ~5 crates
   of 10-25 s with 2-3 running at once: critical path ~25-30 s (itest cold ~126 → ~90 s with
   Phase 1). An edit in an area crate: that crate (~1-2 s) plus the binary's incremental rebuild
   on changed metadata (~1.5-2 s): ~5.5 → ~3 s per profile, ~8 s per change over 3 profiles.
   Risk: high churn on files every agent edits; merge conflicts with all open branches. Do it
   in one short window with other src/ work paused, one area per commit, tests per step.

apps/tui and plugins/app: edits already rebuild in 2-3 s; not worth a split. chat-router: 3.4 s;
its acyclic part would split cleanly, but the win is ~1-2 s. Skip unless it grows.

### Not planned

- Nightly-only flags (`-Zthreads`, `-Zshare-generics` for release-like profiles): no nightly
  toolchain here; revisit when stable.

## Appendix: scripts

`scripts/build-speed/`: `scc.py DIR DEPTH` (module cycles), `items.py DEPTH` (items per edge),
`timings.py HTML` (cargo `--timings` summary and critical path), `edits.sh WT PROFILE OUT FILE...`
(one-line edit rebuild times). Expansion sizes: `RUSTC_BOOTSTRAP=1 cargo rustc -p CRATE --lib
-- -Zmacro-stats`; passes: `-Ztime-passes`.
