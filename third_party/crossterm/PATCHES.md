# crossterm 0.29.0, patched

The published crate's `src/`, `Cargo.toml`, and `LICENSE`, with two changes. In
`src/event/source/unix/{mio,tty}.rs`, `Parser::advance` keeps the second ESC of an
ESC ESC read in one chunk, so it is an Esc (or starts the next sequence) instead of
being dropped; upstream parses `ESC ESC` as one Esc. In
`src/event/sys/unix/parse.rs`, `parse_csi_special_key_code` reads xterm's
modifyOtherKeys form, `CSI 27 ; mod ; code ~` (`test_parse_csi_modify_other_keys`),
which tmux sends under `extended-keys-format xterm` (Shift+Enter, Alt+Enter, Ctrl+J);
upstream drops it. `Cargo.toml` also allows
warnings, so the workspace's clippy does not lint upstream code. Drop this copy and the
`[patch.crates-io]` entry once a release fixes both.
