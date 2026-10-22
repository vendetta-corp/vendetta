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

pub fn process_identity(key: &str) -> Option<(&str, &str, u32, &str)> {
    let mut rest = key.strip_prefix("muxscope:process:v1")?;
    let mut parts = [""; 4];
    for part in &mut parts {
        let (length, value) = rest.strip_prefix('/')?.split_once(':')?;
        let (value, remaining) = value.split_at_checked(length.parse().ok()?)?;
        *part = value;
        rest = remaining;
    }
    let pid = parts[2].parse::<u32>().ok()?;
    let start = parts[3].parse::<u64>().ok()?;
    (rest.is_empty()
        && !parts[1].is_empty()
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

#[cfg(test)]
mod tests {
    use super::*;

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
}
