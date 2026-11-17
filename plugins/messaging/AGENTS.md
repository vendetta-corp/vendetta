# Messaging

Rules for `plugins/messaging` (Telegram, Discord, and the app over `crates/chat-router`). The router and the rules every platform keeps are in `crates/chat-router/AGENTS.md`; the app transport's files and tests are in `docs/dev/apps.md`.

## Files

- `plugins/messaging`: the `vendetta-messaging` plugin: the Telegram and Discord adapters, the app transport, and the offline `recovery` command. `src/lib.rs` starts the router (`crates/chat-router`) for each configured platform. `src/router_tests/` tests the router over these transports with the crate's harness; `src/lifecycle_smoke.rs` is Telegram's owned lifecycle.

## Validation

Lifecycle changes also run `python3 tests/tmux_telegram_lifecycle.py`, which uses
owned OMP processes and synthetic loopback model/Bot API endpoints to exercise
Telegram confirmation, stop/resume, and chooser-to-worker topic deletion. Its
messaging smokes run the plugin crate's ignored tests as the supervised plugin of an
owned worker, so build the test binary first with `cargo test --workspace --locked --no-run`.

Pages skill changes also run `python3 tests/page_template.py`, which runs the skill's
starter page in headless Chrome against a stand-in page API.

The native image smoke checks require ImageMagick's `magick` to verify image
contents and ordering after the provider's own resizing or re-encoding.
