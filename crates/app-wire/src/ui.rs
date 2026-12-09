//! A plugin page and the patch between two of its versions
//! (docs/dev/plugin-ui.md); diffing, applying, and filtering are `vendetta_kit::ui`'s.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;

/// A page: its title, its root's key, and every node by key. A node's
/// fields are its kind's (docs/dev/plugin-ui.md).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Page {
    #[serde(default)]
    pub rev: u64,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub root: String,
    #[serde(default)]
    pub nodes: BTreeMap<String, Value>,
}

/// What changed between two revisions: each node set, or removed (`null`),
/// and the root and title when they changed.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Patch {
    pub rev: u64,
    #[serde(default)]
    pub set: Map<String, Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}
