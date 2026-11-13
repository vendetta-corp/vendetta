//! The web client's bindings (`web/src/kit/rust.ts` loads them).
use wasm_bindgen::prelude::*;

#[wasm_bindgen(js_name = kitVersion)]
pub fn kit_version() -> String {
    crate::version().to_owned()
}
