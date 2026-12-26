# Machine setup

What a new Linux or macOS machine needs to build Rust and run the [gate](gate.md) quickly.

## Toolchain

- Rust stable through rustup: `rustup component add clippy rustfmt`; for the web kit,
  `rustup target add wasm32-unknown-unknown`. On Linux also a C toolchain, pkg-config and clang
  ([install.md](../install.md)).
- `cargo install cargo-nextest --locked`. Without it `tests/rust-tests` falls back to the much slower
  `cargo test`, and the gate's profile and test budget do not apply.
- `cargo install sccache --locked` (or the distro's), on PATH or in `~/.cargo/bin`.
- `python3` 3.11+ (`tomllib`).
- Web checks: [Bun](https://bun.sh) and `wasm-bindgen-cli` at the version `crates/kit/Cargo.toml`
  pins: `cargo install wasm-bindgen-cli --version VERSION --locked`.
- Linux: `bwrap` (bubblewrap), for fixed-path compiles. Without it (macOS) worktrees share finished
  units, not incremental caches.

## tests/slot

Slots are `flock`s under `$XDG_RUNTIME_DIR/vendetta-slots` (else `/tmp`), shared by every checkout;
first come, first served; counts from `VENDETTA_SLOTS`, `VENDETTA_GATE_SLOTS`, `VENDETTA_INTEGRATION_SLOTS`.

- Linux with a systemd user manager: it runs under `vendetta_tests.slice` (idle CPU priority, capped
  CPU and memory). A new integration test waits while the slice's CPU pressure is over
  `VENDETTA_MAX_CPU_PRESSURE`. `VENDETTA_SLICE=0`, or no `systemd-run`, runs bare with no cap.
- What checks and builds leave ends before the slot is free, but containers; `env -u VENDETTA_TEST_RUN CMD` stays.
- sccache: one server for every checkout; on Linux with systemd the user unit
  `vendetta-sccache.service`, else `tests/slot` starts it. Our crates compile incrementally and skip it.
  `vendetta-sccache-watch.service` ends a hung one.
- macOS runs bare: nothing caps the load, so run long work under `nice` with `CARGO_BUILD_JOBS`
  about half the cores. A new integration test waits while load is over `VENDETTA_MAX_LOAD`.
  `VENDETTA_PORTABLE=1` takes the macOS paths on Linux.

## Disk

- The seed is a reflink clone, so it needs btrfs, XFS with reflink, or APFS. Without (ext4) the
  first build starts cold; `VENDETTA_SEED_COPY=1` makes a plain copy (tens of GiB).
- sccache keeps up to `SCCACHE_CACHE_SIZE` (40G).
- Remove a merged worktree with `git worktree remove`; its `target/` goes with it.

## Which checks run where

Podman, Docker, VM, Hyprland, Kitty, PipeWire, `bwrap`, and isim checks are Linux only; `tests/run.py`
names each check it skips for a missing program.

macOS CI runs `cargo test`, all of a crate's tests in one process (Linux's nextest runs each alone).
Process-wide state (env vars, PATH, statics holding stand-ins) breaks there: use thread-local test
overrides, and reproduce on Linux with `tests/slot cargo test -p CRATE --lib`.

## Agents on another machine

With the machine joined to the coordinator:
`vendetta agent create --place NAME --cwd /path/on/NAME/checkout` (`vendetta agent options` lists places).
