# Telegram

Rules for `plugins/telegram`. Router rules for every platform: `crates/chat-router/AGENTS.md`.

## Validation

- Router behaviour over Telegram is tested in Rust: the router's `src/router/tests/` and this crate's `src/router_tests/` (real adapter, loopback Bot API).
- `tests/tmux_telegram_lifecycle.py` (nightly) runs the crate's ignored tests as an owned worker's plugin: build first with `cargo test -p vendetta-telegram -p vendetta-chat-router --lib --locked --no-run`.
- Native image smokes need ImageMagick's `magick`.
- Pages skill changes run `tests/page_template.py`.
