# Telegram

Rules for `plugins/telegram`. The router and the rules every platform keeps are in `crates/chat-router/AGENTS.md`.

## Files

- `plugins/telegram`: the `vendetta-telegram` plugin: the Telegram adapter (`src/telegram.rs`, its Markdown in `src/rendering.rs`), its `[plugins.telegram]` table and `start` (`src/lib.rs`), and the offline `recovery` command for its checkpoints. `src/router_tests/` tests the router over the adapter with the crate's harness; `src/lifecycle_smoke.rs` is its owned lifecycle.

## Validation

The gate runs only fast Rust and unit tests; the integration tests below run at Deploy, and by hand (`tests/slot --integration python3 tests/X.py`) when you change what one checks.

Router behaviour over Telegram (confirmations, reactions, stale callbacks, replays)
is tested in Rust: the router's `src/router/tests/` and this crate's
`src/router_tests/`, the latter over the real adapter and a loopback Bot API.
`python3 tests/tmux_telegram_lifecycle.py` (nightly) keeps what needs a real OMP:
documents and albums split across polls, a first voice note through the speech
plugin, Master /new, and topic deletion after a real exit. Its smokes run the plugin
crate's ignored tests as the supervised plugin of an owned worker, so build the test
binary first with `cargo test -p vendetta-telegram -p vendetta-chat-router --lib --locked --no-run`.

Pages skill changes also run `python3 tests/page_template.py`, which runs the skill's
starter page in headless Chrome against a stand-in page API.

The native image smoke checks require ImageMagick's `magick` to verify image
contents and ordering after the provider's own resizing or re-encoding.
