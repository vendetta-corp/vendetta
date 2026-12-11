# Machine setup

What a new Linux or macOS machine needs so agents build Rust and run the gate quickly. The gate
itself: [gate.md](gate.md); build costs: [build-speed.md](build-speed.md).

## Toolchain

- Rust stable through rustup (no `rust-toolchain` file pins one):
  `rustup component add clippy rustfmt`; for the web kit, `rustup target add wasm32-unknown-unknown`.
  On Linux also a C toolchain, pkg-config and clang ([install.md](../install.md)).
- `cargo install cargo-nextest --locked`. Without it `tests/rust-tests` falls back to `cargo test`
  (2,600 tests: ~13 s against 76 s) and the gate's `--gate` profile and test budget do not apply.
- `cargo install sccache --locked` (or the distro's). `tests/slot` finds it on PATH or in
  `~/.cargo/bin`.
- Linker: nothing to set. On x86_64 Linux rustc already links with LLD (under 0.5 s per binary);
  macOS keeps its default linker.
- `python3` 3.11+ (`tests/run.py` imports `tomllib`).
- Web checks: [Bun](https://bun.sh) (CI pins 1.4.5) and `wasm-bindgen-cli` at the version
  `crates/kit/Cargo.toml` pins: `cargo install wasm-bindgen-cli --version VERSION --locked`.
  `web/scripts/kit.sh` takes the first one of that version on PATH or in `~/.cargo/bin` and names
  the install command when none is.
- Linux: `bwrap` (bubblewrap), for fixed-path compiles below.

## tests/slot

Every build and test runs through it. It waits for a free `flock` slot under
`$XDG_RUNTIME_DIR/vendetta-slots` (else `/tmp`), shared by every checkout: 2 build slots, 4 gate
slots, 6 integration slots (`VENDETTA_SLOTS`, `VENDETTA_GATE_SLOTS`, `VENDETTA_INTEGRATION_SLOTS`).
`CARGO_BUILD_JOBS` defaults to a quarter of the cores, `NEXTEST_TEST_THREADS` to half.

Linux with a systemd user manager: it re-runs itself under `systemd-run --user --scope` in
`vendetta_tests.slice` (idle CPU priority, IO weight 1, at most a quarter of the cores, memory capped at 80%); gate
checks go to its child `vendetta_tests-gate.slice`, weighted ten times higher. A new integration
test waits up to 2 min while the slice's CPU pressure is over `VENDETTA_MAX_CPU_PRESSURE` (30%).
Without `systemd-run` (or with `VENDETTA_SLICE=0`) it runs bare: no slice, no CPU or memory cap.

sccache: one server serves every checkout. On Linux with systemd it is the user unit
`vendetta-sccache.service` (in the slice, nice 19, never idle-stopped, port 4226); otherwise
`tests/slot` starts it with `sccache --start-server`. Cache size `SCCACHE_CACHE_SIZE` (40G).
`tests/slot` sets `RUSTC_WRAPPER` to `tests/fixtures/rustc-wrapper`, which hands dependencies to
sccache. Our crates compile incrementally and skip sccache.

macOS needs nothing extra: without systemd, `/proc` or util-linux, `tests/slot` runs bare, counts
cores with `getconf`/`sysctl`, takes its locks through `tests/fixtures/portable/flock` (flock(2),
the same locks as util-linux's) when no `flock` is on PATH, and holds a new integration test while
the 1-minute load average is over `VENDETTA_MAX_LOAD` (the core count). Nothing caps the load
there: run long work under `nice`, with `CARGO_BUILD_JOBS` about half the cores.
`VENDETTA_PORTABLE=1` takes these paths on Linux (`tests/portable_tools.py`).

## Worktrees and warm targets

`tests/worktree NAME [BASE]` makes `vendetta-wt/NAME` beside the main checkout, on a new branch,
with `target/debug` a reflink copy of the closest warm checkout's (`tests/fixtures/seed_target.py`);
`tests/slot` seeds a checkout without `target/debug` the same way before its first build.

The copy is only worth it because `tests/fixtures/rustc-wrapper` compiles our crates with the
checkout bind-mounted at one path, `~/.cache/vendetta/checkout`, through `bwrap`: rustc's
incremental caches then stay valid in another checkout. Seeded, a first gate took 22 s against
134 s cold. Without `bwrap` (macOS, or `VENDETTA_FIXED_ROOT=0`) our crates compile in place and a
copy's caches would be thrown away (132 s, about as slow as cold): nothing is seeded, and the first
build starts cold.

## Disk

- Each checkout has its own `target/`; the seed is a clone (`cp --reflink=always`; macOS `cp -c`),
  so it needs a filesystem with reflinks (btrfs, XFS with reflink, APFS). Without (ext4) the first
  build starts cold; `VENDETTA_SEED_COPY=1` makes it a plain copy, the whole target written (52 GiB
  for a well-used checkout).
- A cold first gate writes ~3.2 GiB, a warm one 0.15-1 GiB.
- sccache keeps up to 40 GiB in its cache folder.
- Remove a merged worktree with `git worktree remove`; its `target/` goes with it.

## Which checks run where

`tests/run.py` skips a check whose `needs` (in `tests/map.toml`) names one program that is not
installed, and a check exiting 77 is skipped, not failed. Linux only: Podman and Docker checks,
VM and container checks (`/dev/kvm`, cloud-hypervisor, qemu, libvirt), the Hyprland HUD and
Kitty checks, PipeWire, `bwrap` checks, and isim (iOS) checks. The gate itself runs none of these.

macOS: the Mac CI runs `cargo test`, every test of a crate in one process, where Linux's nextest
runs each test in its own. Process-wide state (env vars, PATH, statics holding stand-ins) breaks
there; use thread-local test overrides, and reproduce on Linux with
`tests/slot cargo test -p CRATE --lib`. Without `/proc`, `tests/run.py`'s reaper and
`tests/fixtures/own_folders.py` read processes through `ps` (`tests/fixtures/procs.py`).

## Agents on another machine

With the machine joined to the coordinator, start an agent there:
`vendetta agent create --place NAME --cwd /path/on/NAME/checkout` (`vendetta agent options` lists
places; `--cwd` is that machine's folder).

## The gate

```sh
python3 tests/run.py --changed main --run
```
