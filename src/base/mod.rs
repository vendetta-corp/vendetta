//! What every area builds on and nothing in it calls up: the settings each area reads from
//! `config.toml`, with their checks. Phase 3 of docs/dev/build-speed.md moves it into its own
//! crate.

pub(crate) mod settings;
pub(crate) mod source;
