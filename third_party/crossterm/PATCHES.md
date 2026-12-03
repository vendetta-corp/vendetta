# crossterm 0.29.0, patched

The published crate's `src/`, `Cargo.toml`, and `LICENSE`, with one change: in
`src/event/source/unix/{mio,tty}.rs`, `Parser::advance` keeps the second ESC of an
ESC ESC read in one chunk, so it is an Esc (or starts the next sequence) instead of
being dropped. Upstream parses `ESC ESC` as one Esc. `Cargo.toml` also allows
warnings, so the workspace's clippy does not lint upstream code. Drop this copy and the
`[patch.crates-io]` entry once a release fixes it.
