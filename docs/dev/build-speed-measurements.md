# Build speed: measurements

The numbers behind [build-speed.md](build-speed.md)'s plan, taken 2026-12-09 before Phase 1.

## Cold builds (new target, dependencies from sccache)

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

## Edit rebuilds (one-line edit, warm incremental target)

Seconds, as cargo reports them; itest mean of 2.

| edited file | itest | dev tests | clippy |
|---|---|---|---|
| src/main.rs | 4.8 | 6.3 | 6.1 |
| people::sandboxes::route | 5.0 | 6.8 | 6.2 |
| src/control/methods.rs | 5.3 | 6.3 | 5.6 |
| agents::discovery | 5.9 | 6.1 | 5.1 |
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

## Worktree seeding (#347)

A warm itest target copied into a new worktree with `cp -a --reflink=always` (8.9 GB, 12 s on
btrfs): dependencies stay fresh, all 78 units of our crates rebuild, because the checkout gave
every source a newer mtime. Their CPU was 455 s against 388 s cold: rustc's incremental caches
hold absolute paths, so the copied ones are read and thrown away. Seeding as is gains nothing
over sccache.

With `-Zremap-cwd-prefix=.` on both builds (same flag in every checkout) and the sources
touched as a checkout leaves them: still all 78 units, 470 s CPU. The caches are bound to more
than the source paths (the target folder's own paths reach every crate through `--extern` and
`-L`). In the same folder, a touch-only rebuild takes ~10 s (#287).

2026-12-11, cargo 1.100: the rebuild is the checkout's new modification times, not the paths.
cargo's fingerprints hold no absolute path (a target built in place, then at a fixed path, rebuilt
only the edited crate) and do not track `CARGO_MANIFEST_DIR` (a copied test binary reads the seed's
fixtures), and a rebuilt crate's incremental cache is thrown away at another path. With rustc at one fixed path in
a mount namespace and equal files given the seed's times, a seeded worktree's first src/worker gate
took 22-27 s against 23 s warm and 134 s cold ([gate.md](gate.md), "Builds"). Running cargo and
the tests in the namespace too failed 7 of 4,183 tests: root-owned folders read as `nobody` there.

Also: any `RUSTC_BOOTSTRAP` change dirties proc-macro2, anyhow and thiserror and everything above
them (their build scripts watch it); a profile override by env does the same through sccache
misses.

## Not worth it

- Duplicate dependencies (`cargo tree -d`): syn 2+3 (clap_derive), toml 0.9+1.1 (gtk's
  system-deps), digest/getrandom pairs (tungstenite), nom/itertools/shlex (bindgen). sccache
  holds them; they only cost a cold cache.
- `debug = 0` for dev (now `line-tables-only`): the cold tests build under it was not
  comparable (dependencies missed sccache, load doubled) and wrote the same 8.5 GB; expect little.
- Linker: rustc already links with LLD; no binary links for more than 0.5 s.
- `opt-level = 1` for itest: slower than 2-3 with `lto = "off"` (44.5 vs 39.6 s).
- One test binary: the 101 are each crate's own unit tests; 10 plugin bins have an empty test
  harness (their tests are in the lib). `test = false` on those bins saves 10 links, ~1 s each.
- Feature flags per plugin: plugins are separate binaries already, and cargo builds only what a
  binary needs. JsonSchema in `protocol` behind a flag would pay only if test and plain builds
  could share it; they can't (Plan, 2.2).


## After Phase 3 (step 6, the layer crates), 2026-12-10

main `264b144be` (steps 1-5) against step 6 with its fixes. Both measured while a check run
loaded the machine (load 22-25), so walls are longer than the quiet ones above; compare the
pairs, not across sections.

| | main | step 6 |
|---|---|---|
| cold itest, wall (`--timings`) | 264 s | 192 s |
| cold itest, `vendetta` bin unit | 166 s | 67.5 s |
| cold itest, parallelism | 3.9 | 4.75 |
| `cargo build` after `nextest --workspace --no-run` | 42.9 s, 66 units | 60.4 s, 70 units; 0.1 s, 0 units with smallvec pinned |
| dev tests after a one-line edit in base (2 runs) | 7.7, 8.2 s | 8.0, 10.7 s |
| dev tests after a one-line edit in agents (2 runs) | 6.7, 8.1 s | 5.6, 5.1 s |

Critical path, step 6: `app-wire` 11.7 s → `protocol` 30.4 s → `secret-exec` → `secrets`
16.4 s → `base` 12.8 s → `agents` 24.9 s → `people` 63.2 s → `vendetta` 67.5 s. `people`
is now the longest layer on it (`people::sandboxes` is 13.5k of its 36k lines). Base waits on
`secrets` (identity, credentials).

Build after test: a workspace test run builds the HUD, whose glib turns on smallvec's `union`
and `const_generics`; a plain build (default members) did not, so resvg, everything that
depends on it (agents and every layer above, since step 6), and gtk's, pipewire's and
ratatui's dependents compiled twice. `vendetta-agents` names smallvec with those features, so
both resolve alike.

A base edit rebuilds four layer crates and their test binaries; it gains nothing in dev tests.

## base off secrets, vm, and scheduler (#405), 2026-12-10

Cold `cargo build --profile itest --timings`, main `5603921de` against `cfea7a5cc`, one run
each, other teams' builds alongside (load 15-60).

| | before | after |
|---|---|---|
| wall | 97.7 s | 103.2 s |
| `base` starts at | 47.7 s | 47.7 s |
| `vendetta` bin unit | 13.0 s | 14.8 s |

Critical path, both: `app-wire` → `protocol` (31-33 s) → `harness` (8.4-8.8 s) → `base` →
`agents` → `people` (19 s) → `projects` → `coordinator` → `vendetta`. `secrets` and
`scheduler` were beside it, not on it: `base` also waits on `harness` (`base::harnesses`, the
harness registry), which ends when they do. The cut takes three crates off `base`'s inputs but
moves no start; the next step on the path is `base` off `vendetta-harness`, or `harness` off
`protocol`'s full build.
