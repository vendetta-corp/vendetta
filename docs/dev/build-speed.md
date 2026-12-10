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
  `lto = "off"` (-20% CPU of our crates), `kit` out of `protocol`, one feature set for build
  and test. Phases 1 and 2.1 do these (Plan).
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

[build-speed-measurements.md](build-speed-measurements.md): cold builds, edit rebuilds, worktree
seeding, and what was tried and not worth it.

## Plan

Phases in order; each is independent and committable. Wins are per change unless stated.

### Phase 1: profiles and features (done)

1. itest `lto = "off"`. Measured: our crates' itest CPU 388 → 317 s, all-units CPU 1207 →
   856 s user. tests/server_bench.py (60 s windows) before/after: list_agents 16.6 / 16.4 ms,
   list_history 23.7 / 24.5 ms, app history 11.7 / 14.0 ms, idle CPU 2.6 / 2.8% of a core: the
   same within run-to-run noise (a third run under load read 15-50% slower, then didn't repeat).
2. One feature set for build and test: `isolated-dirs` (protocol), `samples` (secrets) and
   `conformance` (harness) removed; their code is always compiled. Isolation still applies only to
   executables cargo names as tests (`NAME-HASH`). `cargo build` after `cargo test` in one
   target: 80 units / 74 s → 66 units / 58 s. What remains: the bins only `cargo build` makes,
   chat-router's `testing` feature (it changes timings and visibility, so it stays), and
   `--workspace` also building `hud`/`hyprland-ui`/`dictation-hyprland` (not default members),
   whose GTK deps add features to smallvec, itertools and toml_datetime, rebuilding ratatui,
   pipewire and resvg's chains.
3. `test = false` on the 10 plugin bins with no tests of their own (app, discord, telegram,
   tools, harness-{agy,codex,opencode}, provision-{docker,microvm,vm}); harness-claude,
   harness-omp and claude-proxy keep theirs.

### Phase 2: shrink the bottom of the graph

1. Done: `protocol` no longer depends on `kit`. The Live Activity types (`live::Content`,
   `Update` and their parts), `ui::{Page, Patch}` and the sandbox/person name rules moved to
   `app-wire` (`live`, `ui`, `names`); `kit` re-exports them and keeps the logic (limits,
   merge, diff/apply, its FFI wrappers). kit's `schema` feature is gone.
2. Dropped: JsonSchema behind a feature. The schema checks need the feature in test builds and
   `cargo build` must not have it, which is the build/test feature split Phase 1.2 removed: every
   test build would compile protocol and its ~58 dependents a second time (~60 s per worktree)
   to save ~8 s of protocol's front end. Serving the schema from JSON doesn't change that.
3. Not started: split `protocol` by area (medium risk, many plugins use rpc types).

### Phase 3: break the src/ cycle (needs everyone's src/ work merged first)

Layers, bottom up, chosen by which direction has fewer references
(`scripts/build-speed/items.py 1`): base (config, listing, config_keys) < agents (agents,
terminals, ~26k lines) < people (people, hosts, proxies, git_proxy, claude_proxy, claude_login,
secrets, ~33k) < projects (projects, workflows, scheduling, ~14k) < coordinator (coordinator,
update, ~10k) < the binary (control, worker, chooser, plugins, tools, main, ~25k). Upward
references to remove: base 27 items, agents 73, people 66, projects 35, coordinator 27.

First untangle inside the one crate (each commit compiles, tests pass, `items.py` shows the
edge gone), then cut crates. The bottom layer is `crates/base/src/` (`core` clashes with Rust's).

1. Done: each area's `Settings`/`validate` that `config` aggregates is in `base::settings`;
   the plugin source in `base::source`. Left: `config` → `agents::harnesses::validate`
   (needs the harness registry; a check `agents` registers, at step 6).
2. Done: `base::{enrollment, identity, file_wake, link, proxies, credentials}` (the link handle,
   the proxies' word, sealed credentials' reads); `worker::shared` → `agents::shared`.
   `worker::timer` is `vendetta_protocol::timer`.
3. Done: `chooser::{history, titles}` → `agents::{history, titles}`.
4. Done: one handle trait per layer, as no type of a higher layer can be named lower:
   `agents::handle::Handle` < `people::handle::Handle` (and, per caller, the sandbox and peer
   routes' own `Handle`s) and `projects::handle::Handle`, each with
   an `open` the control installs at startup (`control::methods::install_handles`, from
   `main`). `Control` implements all three (`control/methods/handles.rs`). `owner` moved to
   `agents::owner`, `while_connected` to `base::peer`, `Stale`/`MASTER`/`quits`/
   `listed_quiet`/`stale_long_enough`/`Listing`/`SharedScan` to `agents::handle`.
   A unit test that opens a handle calls `install_handles` first; such tests stay in the
   binary when their area is cut, or get a stand-in opener.
5. Done: the layers are base < agents (agents, terminals) < people (people, hosts, proxies,
   git_proxy, claude_proxy, claude_login, secrets) < projects (projects, workflows, scheduling)
   < coordinator (coordinator, update) < the binary. What a layer asks of the ones above is a
   trait it names, which `vendetta-projects` answers and `main` registers
   (`projects::above::install`): `agents::above`, `people::above`. Moved down: the harness registry and its fixture
   (`base::harnesses`), project identity, the install index and fetch
   (`base::install`), coordinator.toml (`base::settings::coordinator_file`); `tools::shared`
   → `people::sharing::reported`, `plugins::tailnet` → `people::tailnet`; the worker's own UI
   loop to `worker::own_ui`; `vendetta coordinator join|leave` run from `main`. A unit test
   that reaches a registered trait calls `vendetta_projects::above::install` first.
6. Done: the layers are crates, `vendetta-base`, `-agents`, `-people`, `-projects`,
   `-coordinator` (`crates/NAME/src`), each keeping its modules' paths (`agents::relay` is
   `crates/agents/src/agents/relay.rs`); code names another layer's items by its crate
   (`vendetta_agents::agents::relay`), with no crate-root aliases or re-exports. No behaviour depends on a feature: a test that
   reaches a harness, tmux, or the plugins first calls `vendetta_layers_testing::serve()`
   (`crates/layers-testing`, a dev-dependency only), which serves the fixture harnesses over
   loopback sockets and keeps terminals to in-process tmux. A lower crate's own tests
   answer for the areas above with `agents::above::stand_in`; a test that needs the binary's
   registered handles or areas sits in the binary (`control::dispatch_tests`,
   `worker::{link_tests, team_choice_tests}`). Area docs name layer code by module.
   Cold itest critical path 264 → 192 s and build after test 43 → 0.1 s (smallvec's features
   pinned in agents), both under load: [measurements](build-speed-measurements.md).
   One-line edit, seconds before → after (cargo's time, mean of 2, load 4-25):

   | edited layer | itest | dev tests | clippy |
   |---|---|---|---|
   | base | 6.8 → 5.3 | 6.9 → 6.4 | 4.8 → 4.8 |
   | agents | 9.1 → 4.5 | 7.4 → 7.5 | 5.0 → 4.0 |
   | people | 5.8 → 3.7 | 13.7 → 7.7 | 4.9 → 3.3 |
   | projects | 4.5 → 2.6 | 6.5 → 6.2 | 4.8 → 2.3 |
   | coordinator | 9.6 → 2.2 | 7.3 → 5.1 | 4.8 → 1.8 |
   | binary (`src/`) | 7.0 → 1.6 | 6.8 → 4.1 | 4.8 → 1.4 |

Steps 1-4 conflict with almost any open src/ branch (they move items others import) and should
land in one window with src/ work held, merged one by one. Step 5 can go area by area alongside
other work. Expected win, from the measurements: cold `vendetta` 50 s (with phase 1) on one rustc becomes ~5
crates of 10-20 s, 2-3 at once; area edits ~5.5 → ~3 s per profile.

### Not planned

- Nightly-only flags (`-Zthreads`, `-Zshare-generics` for release-like profiles): no nightly
  toolchain here; revisit when stable.

## Appendix: scripts

`scripts/build-speed/`: `scc.py DIR DEPTH` (module cycles), `items.py DEPTH` (items per edge),
`timings.py HTML` (cargo `--timings` summary and critical path), `edits.sh WT PROFILE OUT FILE...`
(one-line edit rebuild times). Expansion sizes: `RUSTC_BOOTSTRAP=1 cargo rustc -p CRATE --lib
-- -Zmacro-stats`; passes: `-Ztime-passes`.
