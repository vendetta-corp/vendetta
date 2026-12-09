//! The names a project's sandbox and a person can have, which the worker,
//! messaging, and the apps (through `vendetta_kit::names`) all check alike.

fn separator(c: char) -> bool {
    matches!(c, '_' | '.' | '-')
}

/// The sandbox name a typed project name becomes: lowercase ASCII letters,
/// digits, `_`, `.`, and `-` kept; every run of anything else, spaces
/// included, one `-`; trimmed of separators at either end; at most 63 bytes.
/// `None` when nothing usable is left (`fixtures/sandbox-names.json`).
pub fn sandbox_name(typed: &str) -> Option<String> {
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
    valid_sandbox_name(&name).then_some(name)
}

/// Whether `name` can name a project sandbox: what a container name allows,
/// lowercase, at most 63 bytes.
pub fn valid_sandbox_name(name: &str) -> bool {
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
