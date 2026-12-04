//! What the kit's tests share: the fixtures the apps' tests read too.
#![allow(dead_code)]

use serde_json::Value;
use std::path::Path;

/// `fixtures/PATH` of the repository.
pub fn fixture(path: &str) -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures")
        .join(path);
    serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap()
}

/// `fixtures/kit/NAME.json`.
pub fn kit(name: &str) -> Value {
    fixture(&format!("kit/{name}.json"))
}
