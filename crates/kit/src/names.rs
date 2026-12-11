//! Names people type: a project's sandbox name as the worker folds it, the
//! names a person or sandbox can have, what a display name or a person's
//! name on this host must be, a clone's name, who a chat is shared with, and
//! the icon a worker is drawn with.
//! The sandbox and person rules are `vendetta_app_wire::names`, which the
//! worker checks too.

/// The sandbox name a typed project name becomes: lowercase ASCII letters,
/// digits, `_`, `.`, and `-` kept; every run of anything else, spaces
/// included, one `-`; trimmed of separators at either end; at most 63 bytes.
/// `None` when nothing usable is left (`fixtures/sandbox-names.json`).
#[cfg_attr(feature = "ffi", uniffi::export(name = "name_sandbox"))]
#[cfg_attr(feature = "wasm", wasm_bindgen::prelude::wasm_bindgen(js_name = sandboxName))]
pub fn sandbox_name(typed: &str) -> Option<String> {
    vendetta_app_wire::names::sandbox_name(typed)
}

pub use vendetta_app_wire::names::{valid_person_name, valid_sandbox_name};

/// Why a person's name on this host will not do, as `vendetta instance
/// add` takes it: lowercase letters, digits, `-` and `_`, starting with a
/// letter, at most 31, never `root`. `None` when it is fine.
pub fn instance_name_problem(name: &str) -> Option<&'static str> {
    if name.is_empty() {
        return Some("Give a name.");
    }
    if name.chars().count() > 31 {
        return Some("At most 31 characters.");
    }
    if name == "root" {
        return Some("root is the host's own.");
    }
    if !name.starts_with(|c: char| c.is_ascii_lowercase()) {
        return Some("Start with a lowercase letter.");
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
    {
        return Some("Lowercase letters, digits, dashes, and underscores.");
    }
    None
}

/// Why a display name will not do: 1 to 40 characters, with no newline,
/// quote, or control character. `None` when it is fine.
pub fn display_name_problem(name: &str) -> Option<&'static str> {
    let trimmed = crate::text::trim_spaces(name);
    if trimmed.is_empty() {
        return Some("Give a name.");
    }
    if trimmed.chars().count() > 40 {
        return Some("At most 40 characters.");
    }
    if trimmed.chars().any(|c| c == '"' || c.is_control()) {
        return Some("No quotes or line breaks.");
    }
    None
}

/// The project a clone makes: `https://host/me/groceries.git` is `groceries`.
#[cfg_attr(feature = "ffi", uniffi::export(name = "name_clone"))]
#[cfg_attr(feature = "wasm", wasm_bindgen::prelude::wasm_bindgen(js_name = cloneName))]
pub fn clone_name(url: &str) -> String {
    let url = crate::text::trim_spaces(url).trim_end_matches('/');
    let last = url
        .rsplit(['/', ':'])
        .find(|part| !part.is_empty())
        .unwrap_or_default();
    last.strip_suffix(".git").unwrap_or(last).to_owned()
}

/// Who a chat is shared with, each name once: "Shared with Ana and Bo".
pub fn shared_with(names: &[&str]) -> Option<String> {
    let mut unique: Vec<&str> = Vec::new();
    for name in names {
        if !unique.contains(name) {
            unique.push(name);
        }
    }
    Some(match unique.as_slice() {
        [] => return None,
        [one] => format!("Shared with {one}"),
        [a, b] => format!("Shared with {a} and {b}"),
        [a, b, c] => format!("Shared with {a}, {b}, and {c}"),
        [a, b, rest @ ..] => format!("Shared with {a}, {b}, and {} others", rest.len()),
    })
}

/// The icon to draw for a worker of `os` whose owner picked `icon`: a
/// built-in icon's name (`worker_icons`) or one emoji.
#[cfg_attr(feature = "ffi", uniffi::export)]
#[cfg_attr(feature = "wasm", wasm_bindgen::prelude::wasm_bindgen(js_name = workerIcon))]
pub fn worker_icon(os: &str, icon: Option<String>) -> String {
    vendetta_app_wire::workers::worker_icon(os, icon.as_deref()).to_owned()
}

/// The built-in worker icons, in the order Settings offers them.
#[cfg_attr(feature = "ffi", uniffi::export)]
#[cfg_attr(feature = "wasm", wasm_bindgen::prelude::wasm_bindgen(js_name = workerIcons))]
pub fn worker_icons() -> Vec<String> {
    vendetta_app_wire::workers::WORKER_ICONS
        .iter()
        .map(|icon| (*icon).to_owned())
        .collect()
}

/// Whether the owner's pick is a built-in icon or one emoji, as the
/// coordinator takes it.
#[cfg_attr(feature = "ffi", uniffi::export)]
#[cfg_attr(feature = "wasm", wasm_bindgen::prelude::wasm_bindgen(js_name = workerIconValid))]
pub fn worker_icon_valid(icon: &str) -> bool {
    vendetta_app_wire::workers::worker_icon_valid(icon)
}
