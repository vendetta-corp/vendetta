//! Client logic shared by the web and iOS apps, built once in Rust: to
//! WebAssembly for the web client (`wasm`), and to a static library with
//! Swift bindings for the iOS kit (`ffi`). Each module is plain Rust with its
//! cases in `fixtures/kit`. A function an app calls as it is carries its own
//! export; `exports.rs` exports what both apps call alike, and `wasm.rs` and
//! `ffi.rs` adapt the rest. Where the apps differed, the kit does what iOS did.

pub mod approval;
pub mod carry;
pub mod chat;
pub mod chat_menu;
pub mod clock;
pub mod colors;
pub mod commands;
pub mod connect;
pub mod constants;
pub mod diffs;
pub mod files;
pub mod fold;
#[rustfmt::skip]
mod fold_tables;
pub mod harnesses;
pub mod keymap;
pub mod live;
pub mod logins;
pub mod markdown;
pub mod marks;
pub mod mentions;
pub mod models;
pub mod names;
pub mod page_marks;
pub mod pages;
pub mod photo_edit;
pub mod place;
pub mod placement;
pub mod providers;
pub mod question;
pub mod restart;
pub mod rows;
pub mod schedules;
pub mod sharing;
pub mod speakable;
pub mod start;
pub mod stop;
pub mod stream;
pub mod subtitles;
pub mod switcher;
pub mod tasks;
pub mod team;
mod text;
pub mod tree;
pub mod ui;
pub mod waiting;
pub mod words;

#[cfg(feature = "ffi")]
uniffi::setup_scaffolding!();

#[cfg(any(feature = "wasm", feature = "ffi"))]
mod exports;
#[cfg(feature = "ffi")]
mod ffi;
#[cfg(any(feature = "ffi", test))]
mod ffi_c;
#[cfg(feature = "ffi")]
mod ffi_chat;
#[cfg(feature = "wasm")]
mod wasm;
#[cfg(feature = "wasm")]
mod wasm_chat;

/// The kit's version, which both apps can show beside their own.
pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}
