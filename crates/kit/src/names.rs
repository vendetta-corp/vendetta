//! Names people type: a project's machine name as the worker folds it, the
//! names a person or machine can have, what a display name or a person's
//! name on this computer must be, a clone's name, and who a chat is shared with.
//! The worker (`vendetta_protocol`) uses these same rules.

fn separator(c: char) -> bool {
    matches!(c, '_' | '.' | '-')
}

/// The machine name a typed project name becomes: lowercase ASCII letters,
/// digits, `_`, `.`, and `-` kept; every run of anything else, spaces
/// included, one `-`; trimmed of separators at either end; at most 63 bytes.
/// `None` when nothing usable is left (`fixtures/machine-names.json`).
#[cfg_attr(feature = "ffi", uniffi::export(name = "name_machine"))]
#[cfg_attr(feature = "wasm", wasm_bindgen::prelude::wasm_bindgen(js_name = machineName))]
pub fn machine_name(typed: &str) -> Option<String> {
    let mut folded = String::new();
    for c in typed.chars() {
        let c = c.to_ascii_lowercase();
        if c.is_ascii_lowercase() || c.is_ascii_digit() || separator(c) {
            folded.push(c);
        } else if !folded.ends_with('-') {
            folded.push('-');
        }
    }
    let mut name = folded.trim_matches(separator).to_owned();
    name.truncate(63);
    let name = name.trim_end_matches(separator).to_owned();
    valid_machine_name(&name).then_some(name)
}

/// Whether `name` can name a project machine: what a container name allows,
/// lowercase, at most 63 bytes.
pub fn valid_machine_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 63
        && (bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit())
        && bytes.iter().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'_' | b'.' | b'-')
        })
}

/// Whether `name` can name a person: an instance's Linux user name, or the
/// admin's, as `vendetta instance` allows them.
pub fn valid_person_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 32
        && bytes[0].is_ascii_lowercase()
        && bytes.iter().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'_' | b'-')
        })
}

/// Why a person's name on this computer will not do, as `vendetta instance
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
        return Some("root is the computer's own.");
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
