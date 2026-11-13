//! Client logic shared by the web and iOS apps, built once in Rust: to
//! WebAssembly for the web client (`wasm`), and to a static library with
//! Swift bindings for the iOS kit (`ffi`). Each module is plain Rust with its
//! tests; `wasm.rs` and `ffi.rs` only expose it.

#[cfg(feature = "ffi")]
uniffi::setup_scaffolding!();

#[cfg(feature = "ffi")]
mod ffi;
#[cfg(feature = "wasm")]
mod wasm;

/// The kit's version, which both apps can show beside their own.
pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}
