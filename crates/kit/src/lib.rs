//! Client logic shared by the web and iOS apps, built once in Rust: to
//! WebAssembly for the web client (`wasm`), and to a static library with
//! Swift bindings for the iOS kit (`ffi`). Each module is plain Rust with its
//! cases in `fixtures/kit`. A function an app calls as it is carries its own
//! export; `exports.rs` exports what both apps call alike, and `wasm.rs` and
//! `ffi.rs` adapt the rest. Where the apps differed, the kit does what iOS did.

pub mod agent_jobs;
pub mod agent_toasts;
pub mod approval;
pub mod chat;
pub mod chat_list;
pub mod chat_menu;
pub mod chat_move;
pub mod chat_notes;
pub mod chat_queries;
pub mod chat_row;
pub mod clock;
pub mod colors;
pub mod command;
pub mod command_line;
pub mod commands;
pub mod connect;
pub mod constants;
pub mod declared;
pub mod deletion;
pub mod diffs;
pub mod files;
pub mod fold;
#[rustfmt::skip]
mod fold_tables;
pub mod asked;
pub mod excerpt;
pub mod group;
pub mod harnesses;
pub mod highlight;
pub mod keymap;
pub mod launch;
pub mod link;
pub mod list_state;
pub mod list_view;
pub mod live;
pub mod live_edits;
pub mod live_log;
pub mod log;
pub mod log_says;
pub mod log_view;
pub mod logins;
pub mod mark_draft;
pub mod markdown;
pub mod marks;
pub mod media;
pub mod mention_menu;
pub mod mentions;
pub mod models;
pub mod names;
pub mod new_agent;
pub mod notices;
pub mod overview;
pub mod pace;
pub mod page_links;
pub mod page_marks;
pub mod pages;
pub mod passed;
pub mod photo_edit;
pub mod pins;
pub mod place;
pub mod placement;
pub mod plan_bar;
pub mod push;
pub mod question;
pub mod queued;
pub mod references;
pub mod requests;
pub mod restart;
pub mod rich_text;
pub mod row_look;
pub mod rows;
pub mod schedule_config;
pub mod schedules;
pub mod secret_card;
pub mod sharing;
pub mod snooze;
pub mod speakable;
pub mod start;
pub mod start_defaults;
pub mod stop;
pub mod stream;
pub mod subtitles;
pub mod switcher;
pub mod tasks;
pub mod team;
mod text;
pub mod transcript;
pub mod tree;
pub mod ui;
pub mod upload;
pub mod voice;
pub mod waiting;
pub mod words;

#[cfg(feature = "ffi")]
uniffi::setup_scaffolding!();

#[cfg(any(feature = "wasm", feature = "ffi"))]
mod exports;
#[cfg(any(feature = "wasm", feature = "ffi"))]
mod exports_lists;
#[cfg(feature = "ffi")]
mod ffi;
#[cfg(any(feature = "ffi", test))]
mod ffi_c;
#[cfg(feature = "ffi")]
mod ffi_chat;
#[cfg(feature = "ffi")]
mod ffi_chat_view;
#[cfg(feature = "ffi")]
mod ffi_command;
#[cfg(feature = "ffi")]
mod ffi_link;
#[cfg(feature = "ffi")]
mod ffi_lists;
#[cfg(feature = "ffi")]
mod ffi_log;
#[cfg(feature = "ffi")]
mod ffi_mark_draft;
#[cfg(feature = "ffi")]
mod ffi_markdown;
#[cfg(feature = "ffi")]
mod ffi_media;
#[cfg(feature = "ffi")]
mod ffi_menus;
#[cfg(feature = "ffi")]
mod ffi_push;
#[cfg(feature = "ffi")]
mod ffi_upload;
#[cfg(feature = "ffi")]
mod ffi_voice;
#[cfg(feature = "wasm")]
mod wasm;
#[cfg(feature = "wasm")]
mod wasm_chat;
#[cfg(feature = "wasm")]
mod wasm_chat_view;
#[cfg(feature = "wasm")]
mod wasm_command;
#[cfg(feature = "wasm")]
mod wasm_link;
#[cfg(feature = "wasm")]
mod wasm_lists;
#[cfg(feature = "wasm")]
mod wasm_log;
#[cfg(feature = "wasm")]
mod wasm_mark_draft;
#[cfg(feature = "wasm")]
mod wasm_media;
#[cfg(feature = "wasm")]
mod wasm_push;
#[cfg(feature = "wasm")]
mod wasm_upload;
#[cfg(feature = "wasm")]
mod wasm_voice;

/// The kit's version, which both apps can show beside their own.
pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}
