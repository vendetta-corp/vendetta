# Machine setup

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

Slots, limits and their variables: its header and comments. A new integration test waits while the slice's
CPU pressure is over `VENDETTA_MAX_CPU_PRESSURE`. Our crates compile incrementally and skip sccache.

## Disk

The seed is a reflink clone, so it needs btrfs, XFS with reflink, or APFS; `tests/fixtures/seed_target.py` says
what happens without.

## Which checks run where

Podman, Docker, VM, Hyprland, Kitty, PipeWire, `bwrap`, and isim checks are Linux only; `tests/run.py`
names each check it skips for a missing program.

macOS CI runs `cargo test`, all of a crate's tests in one process (Linux's nextest runs each alone).
Process-wide state (env vars, PATH, statics holding stand-ins) breaks there: use thread-local test
overrides, and reproduce on Linux with `tests/slot cargo test -p CRATE --lib`.

## Agents on another machine

With the machine joined to the coordinator:
`vendetta agent create --place NAME --cwd /path/on/NAME/checkout` (`vendetta agent options` lists places).
