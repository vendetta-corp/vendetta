use std::fmt::Write as _;

/// Length-prefixed, self-describing identity keys shared by the core and plugins.
pub fn serialized_key(kind: &str, values: &[&str]) -> String {
    let mut key = format!("muxscope:{kind}:v1");
    for value in values {
        let _ = write!(&mut key, "/{}:{}", value.len(), value);
    }
    key
}

/// A process is unique by machine boot, PID, and start time, whatever terminal shows it.
pub fn process_key(boot: &str, provider: &str, pid: u32, start: &str) -> String {
    let pid = pid.to_string();
    serialized_key("process", &[boot, provider, &pid, start])
}

/// The values of a [`serialized_key`] of `kind` with exactly `N` of them.
fn serialized_parts<'a, const N: usize>(key: &'a str, kind: &str) -> Option<[&'a str; N]> {
    let mut rest = key
        .strip_prefix("muxscope:")?
        .strip_prefix(kind)?
        .strip_prefix(":v1")?;
    let mut parts = [""; N];
    for part in &mut parts {
        let (length, value) = rest.strip_prefix('/')?.split_once(':')?;
        if length.is_empty() || (length.len() > 1 && length.starts_with('0')) {
            return None;
        }
        let (value, remaining) = value.split_at_checked(length.parse().ok()?)?;
        *part = value;
        rest = remaining;
    }
    rest.is_empty().then_some(parts)
}

/// A host process key: never a machine's, whose processes `/proc` here does
/// not describe.
pub fn process_identity(key: &str) -> Option<(&str, &str, u32, &str)> {
    let parts = serialized_parts::<4>(key, "process")?;
    let pid = parts[2].parse::<u32>().ok()?;
    let start = parts[3].parse::<u64>().ok()?;
    (!parts[1].is_empty()
        && pid > 0
        && start > 0
        && parts[2..]
            .iter()
            .all(|part| !part.starts_with('0') && part.bytes().all(|byte| byte.is_ascii_digit())))
    .then_some((parts[0], parts[1], pid, parts[3]))
}

/// A conversation is its provider session; without one, its process.
pub fn conversation_key(
    boot: &str,
    provider: &str,
    pid: u32,
    start: &str,
    session_id: &str,
) -> String {
    if session_id.is_empty() {
        process_key(boot, provider, pid, start)
    } else {
        serialized_key("conversation", &[provider, session_id])
    }
}

/// The machine name what a person typed becomes: lowercase ASCII letters,
/// digits, '_', '.', and '-' kept; every run of anything else, spaces
/// included, one '-'; trimmed of separators at either end; at most 63 bytes.
/// `None` when nothing usable is left. Clients preview it with the same
/// folding (`fixtures/machine-names.json`).
pub fn machine_name(typed: &str) -> Option<String> {
    let mut folded = String::new();
    for c in typed.chars() {
        let c = c.to_ascii_lowercase();
        if c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '.' | '-') {
            folded.push(c);
        } else if !folded.ends_with('-') {
            folded.push('-');
        }
    }
    let separator = |c: char| matches!(c, '_' | '.' | '-');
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

/// A key naming one of a machine's own process or conversation keys, which
/// the host wraps around every key that machine reports. `None` for an
/// invalid name or anything but a process or conversation key inside.
pub fn machine_key(name: &str, inner: &str) -> Option<String> {
    (valid_machine_name(name) && inner_key(inner))
        .then(|| serialized_key("machine", &[name, inner]))
}

/// The machine and its own key, for a [`machine_key`].
pub fn machine_identity(key: &str) -> Option<(&str, &str)> {
    let [name, inner] = serialized_parts::<2>(key, "machine")?;
    (valid_machine_name(name) && inner_key(inner)).then_some((name, inner))
}

fn inner_key(key: &str) -> bool {
    process_identity(key).is_some() || serialized_parts::<2>(key, "conversation").is_some()
}

/// Whether `name` can name a person: an instance's Linux user name, or the
/// admin's, as `muxscope instance` allows them.
pub fn valid_person_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 32
        && bytes[0].is_ascii_lowercase()
        && bytes.iter().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'_' | b'-')
        })
}

/// A key naming one of another person's keys, which a worker wraps around
/// every key a peer reports. The inner key is the sharer's own: a process,
/// conversation, or machine key. `None` for anything else.
pub fn peer_key(person: &str, inner: &str) -> Option<String> {
    (valid_person_name(person) && (inner_key(inner) || machine_identity(inner).is_some()))
        .then(|| serialized_key("peer", &[person, inner]))
}

/// The person and their own key, for a [`peer_key`].
pub fn peer_identity(key: &str) -> Option<(&str, &str)> {
    let [person, inner] = serialized_parts::<2>(key, "peer")?;
    (valid_person_name(person) && (inner_key(inner) || machine_identity(inner).is_some()))
        .then_some((person, inner))
}

/// The provider a process, conversation, machine, or peer key names.
pub fn key_provider(key: &str) -> Option<crate::Provider> {
    let key = peer_identity(key).map_or(key, |(_, inner)| inner);
    let key = machine_identity(key).map_or(key, |(_, inner)| inner);
    let provider = match process_identity(key) {
        Some((_, provider, _, _)) => provider,
        None => serialized_parts::<2>(key, "conversation")?[0],
    };
    crate::Provider::parse(provider)
}

#[cfg(test)]
mod tests {
    #[test]
    fn typed_names_fold_as_the_clients_preview_them() {
        let cases: Vec<serde_json::Value> =
            serde_json::from_str(include_str!("../../../fixtures/machine-names.json")).unwrap();
        assert!(cases.len() > 10);
        for case in cases {
            let typed = case["typed"].as_str().unwrap();
            assert_eq!(
                super::machine_name(typed).as_deref(),
                case["name"].as_str(),
                "{typed:?}"
            );
        }
    }

    use super::*;

    #[test]
    fn peer_keys_wrap_host_and_machine_keys_only() {
        let conversation = serialized_key("conversation", &["claude", "abc"]);
        let machine = machine_key("groceries", &conversation).unwrap();
        let key = peer_key("ana", &machine).unwrap();
        assert_eq!(peer_identity(&key), Some(("ana", machine.as_str())));
        assert_eq!(key_provider(&key), Some(crate::Provider::Claude));
        assert_eq!(process_identity(&key), None);
        assert_eq!(machine_identity(&key), None);
        assert!(peer_key("ana", &key).is_none(), "never nested");
        assert!(peer_key("Ana", &machine).is_none());
        assert!(peer_key("1ana", &machine).is_none());
        assert!(peer_key("ana", "other").is_none());
        assert!(valid_person_name("ana_b-2"));
        assert!(!valid_person_name(&"a".repeat(33)));
    }

    #[test]
    fn process_keys_round_trip_and_reject_ambiguity() {
        let key = process_key("/tmp/tmux:1", "omp", 42, "100");
        assert_eq!(
            process_identity(&key),
            Some(("/tmp/tmux:1", "omp", 42, "100"))
        );
        for bad in [
            "muxscope:process:v1/1:s/3:omp/2:04/3:100",
            "muxscope:process:v1/1:s/3:omp/1:0/3:100",
            "muxscope:process:v1/1:s/3:omp/2:42/3:100/extra",
            "muxscope:conversation:v1/3:omp/1:s",
        ] {
            assert_eq!(process_identity(bad), None, "{bad}");
        }
    }

    #[test]
    fn conversations_without_a_session_are_process_scoped() {
        assert_eq!(
            conversation_key("b", "omp", 7, "9", ""),
            process_key("b", "omp", 7, "9")
        );
        assert_eq!(
            conversation_key("b", "omp", 7, "9", "abc"),
            serialized_key("conversation", &["omp", "abc"])
        );
    }

    #[test]
    fn machine_keys_wrap_a_machines_own_keys_and_never_read_as_host_processes() {
        let process = process_key("boot", "claude", 170, "100");
        let conversation = conversation_key("boot", "claude", 170, "100", "s-1");
        for inner in [&process, &conversation] {
            let key = machine_key("groceries", inner).unwrap();
            assert!(key.starts_with("muxscope:machine:v1/9:groceries/"));
            assert_eq!(machine_identity(&key), Some(("groceries", inner.as_str())));
            assert_eq!(process_identity(&key), None);
            assert_eq!(key_provider(&key), Some(crate::Provider::Claude));
            // No nesting: a machine's key is never another machine's inner key.
            assert_eq!(machine_key("other", &key), None);
        }
        assert_eq!(key_provider(&process), Some(crate::Provider::Claude));
        assert_eq!(key_provider(&conversation), Some(crate::Provider::Claude));
        assert_eq!(key_provider("muxscope:conversation:v1/4:nope/1:s"), None);
        for name in ["", "Groceries", "-x", "a b", "a/b", &"a".repeat(64)] {
            assert_eq!(machine_key(name, &process), None, "{name:?}");
        }
        assert_eq!(machine_key("groceries", "not a key"), None);
        for bad in [
            format!(
                "muxscope:machine:v1/9:groceries/{}:{process}x",
                process.len()
            ),
            format!(
                "muxscope:machine:v1/9:Groceries/{}:{process}",
                process.len()
            ),
            format!(
                "muxscope:machine:v1/09:groceries/{}:{process}",
                process.len()
            ),
            "muxscope:machine:v1/9:groceries/6:abcdef".to_owned(),
            "muxscope:machine:v2/9:groceries/1:x".to_owned(),
        ] {
            assert_eq!(machine_identity(&bad), None, "{bad}");
        }
    }
}
