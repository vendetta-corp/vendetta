//! Length-prefixed identity keys shared across core and plugins.

use vendetta_app_wire::conversation::key_parts as serialized_parts;
pub use vendetta_app_wire::conversation::serialized_key;

/// A process is unique by sandbox boot, PID, and start time, whatever terminal shows it.
pub fn process_key(boot: &str, provider: &str, pid: u32, start: &str) -> String {
    let pid = pid.to_string();
    serialized_key("process", &[boot, provider, &pid, start])
}

/// A host process key: never a sandbox's, whose processes `/proc` here does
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

/// The provider and session a host conversation key names: never a
/// process key's, a sandbox's, a peer's, or a worker's.
pub fn conversation_identity(key: &str) -> Option<(&str, &str)> {
    let [provider, session] = serialized_parts::<2>(key, "conversation")?;
    (!provider.is_empty() && !session.is_empty()).then_some((provider, session))
}

/// How the message log files the conversation `key` names: its harness, and the harness's own id
/// of it. One in a sandbox goes by its whole key: that id is the sandbox's word, and may be one of
/// this computer's or of another sandbox's.
pub fn logged_identity(key: &str) -> Option<(&str, &str)> {
    match sandbox_identity(key) {
        Some((_, inner)) => Some((conversation_identity(inner)?.0, key)),
        None => conversation_identity(key),
    }
}

/// The key of a conversation the message log files so ([`logged_identity`]).
pub fn logged_key(harness: &str, conversation: &str) -> String {
    match sandbox_identity(conversation) {
        Some(_) => conversation.to_owned(),
        None => conversation_key("", harness, 0, "", conversation),
    }
}

/// A typed project name folded to a sandbox name, as clients preview it;
/// the shared kit holds the rules (`fixtures/sandbox-names.json`).
pub use vendetta_app_wire::names::{sandbox_name, valid_person_name, valid_sandbox_name};

/// A key naming one of a sandbox's own process or conversation keys, which
/// the host wraps around every key that sandbox reports. `None` for an
/// invalid name or anything but a process or conversation key inside.
pub fn sandbox_key(name: &str, inner: &str) -> Option<String> {
    (valid_sandbox_name(name) && inner_key(inner))
        .then(|| serialized_key("machine", &[name, inner]))
}

/// The tools and proxy target of the admin's sandbox `name`: the target its
/// sockets serve, and the one its agents' [`sandbox_key`]s are confirmed for.
pub fn sandbox_target(name: &str) -> String {
    format!("sandbox:{name}")
}

/// The sandbox and its own key, for a [`sandbox_key`].
pub fn sandbox_identity(key: &str) -> Option<(&str, &str)> {
    let [name, inner] = serialized_parts::<2>(key, "machine")?;
    (valid_sandbox_name(name) && inner_key(inner)).then_some((name, inner))
}

/// The longest key taken from another worker, sandbox, or person.
const INNER_KEY: usize = 1024;

/// A process or conversation key another worker, sandbox, or person may name:
/// on one line, since keys are written into prompts as they are.
fn inner_key(key: &str) -> bool {
    key.len() <= INNER_KEY
        && !key.contains(|c: char| c.is_control() || crate::prompt_lines::LINE_BREAKS.contains(&c))
        && (process_identity(key).is_some() || serialized_parts::<2>(key, "conversation").is_some())
}

/// A key naming one of another person's keys, which a worker wraps around
/// every key a peer reports. The inner key is the sharer's own: a process,
/// conversation, or sandbox key. `None` for anything else.
pub fn peer_key(person: &str, inner: &str) -> Option<String> {
    (valid_person_name(person) && (inner_key(inner) || sandbox_identity(inner).is_some()))
        .then(|| serialized_key("peer", &[person, inner]))
}

/// The person and their own key, for a [`peer_key`].
pub fn peer_identity(key: &str) -> Option<(&str, &str)> {
    let [person, inner] = serialized_parts::<2>(key, "peer")?;
    (valid_person_name(person) && (inner_key(inner) || sandbox_identity(inner).is_some()))
        .then_some((person, inner))
}

/// A key naming one of an enrolled worker's keys, which a coordinator wraps
/// around every key that worker reports, and each linked worker around those
/// the coordinator passes on. The inner key is the worker's own: a process,
/// conversation, or sandbox key. `None` for an invalid id or anything else.
pub fn worker_key(id: &str, inner: &str) -> Option<String> {
    (crate::rpc::coordinator::valid_worker_id(id)
        && (inner_key(inner) || sandbox_identity(inner).is_some()))
    .then(|| serialized_key("worker", &[id, inner]))
}

/// [`worker_key`], and one for a key of a person who shares with that worker,
/// which it passes on to the coordinator's plugins alone ([`crate::computers`]).
pub fn relayed_key(id: &str, inner: &str) -> Option<String> {
    worker_key(id, inner).or_else(|| {
        (crate::rpc::coordinator::valid_worker_id(id) && peer_identity(inner).is_some())
            .then(|| serialized_key("worker", &[id, inner]))
    })
}

/// The worker and its own key, for a [`worker_key`] or a [`relayed_key`].
pub fn worker_identity(key: &str) -> Option<(&str, &str)> {
    let [id, inner] = serialized_parts::<2>(key, "worker")?;
    (crate::rpc::coordinator::valid_worker_id(id)
        && (inner_key(inner)
            || sandbox_identity(inner).is_some()
            || peer_identity(inner).is_some()))
    .then_some((id, inner))
}

/// `key` as its own worker has it: without the worker it names, if any.
pub fn on_its_worker(key: &str) -> &str {
    worker_identity(key).map_or(key, |(_, own)| own)
}

/// The id of prompt or secret request `id` of the worker enrolled as `worker`,
/// as the others of its fleet name it: `WORKER/id`.
pub fn worker_prompt(worker: &str, id: &str) -> String {
    format!("{worker}/{id}")
}

/// The worker and its own id, for a [`worker_prompt`].
pub fn prompt_worker(prompt: &str) -> Option<(&str, &str)> {
    prompt
        .split_once('/')
        .filter(|(worker, _)| crate::rpc::coordinator::valid_worker_id(worker))
}

/// The id of prompt `id` of sandbox `name`, as its host names it: `NAME:id`.
pub fn sandbox_prompt(name: &str, id: &str) -> String {
    format!("{name}:{id}")
}

/// The sandbox and its own id, for a [`sandbox_prompt`].
pub fn prompt_sandbox(prompt: &str) -> Option<(&str, &str)> {
    prompt
        .split_once(':')
        .filter(|(name, _)| valid_sandbox_name(name))
}

/// The provider a process, conversation, sandbox, peer, or worker key names.
pub fn key_provider(key: &str) -> Option<&str> {
    let key = worker_identity(key).map_or(key, |(_, inner)| inner);
    let key = peer_identity(key).map_or(key, |(_, inner)| inner);
    let key = sandbox_identity(key).map_or(key, |(_, inner)| inner);
    let provider = match process_identity(key) {
        Some((_, provider, _, _)) => provider,
        None => serialized_parts::<2>(key, "conversation")?[0],
    };
    crate::ProviderId::new(provider).is_ok().then_some(provider)
}

#[cfg(test)]
mod tests {
    #[test]
    fn typed_names_fold_as_the_clients_preview_them() {
        let cases: Vec<serde_json::Value> =
            serde_json::from_str(include_str!("../../../fixtures/sandbox-names.json")).unwrap();
        assert!(cases.len() > 10);
        for case in cases {
            let typed = case["typed"].as_str().unwrap();
            assert_eq!(
                super::sandbox_name(typed).as_deref(),
                case["name"].as_str(),
                "{typed:?}"
            );
        }
    }

    use super::*;

    #[test]
    fn worker_keys_wrap_a_workers_own_keys_only() {
        let conversation = serialized_key("conversation", &["claude", "abc"]);
        let sandbox = sandbox_key("groceries", &conversation).unwrap();
        let id = "00112233aabbccdd";
        let key = worker_key(id, &sandbox).unwrap();
        assert_eq!(worker_identity(&key), Some((id, sandbox.as_str())));
        assert_eq!(key_provider(&key), Some("claude"));
        let direct = worker_key(id, &conversation).unwrap();
        assert_eq!(worker_identity(&direct), Some((id, conversation.as_str())));
        assert_eq!(worker_key("arch", &conversation), None);
        assert_eq!(worker_key(id, &key), None);
        assert_eq!(
            worker_key(id, &peer_key("ana", &conversation).unwrap()),
            None
        );
        assert_eq!(worker_identity(&sandbox), None);
        // A person's comes so to the coordinator's plugins alone.
        let peer = peer_key("ana", &sandbox).unwrap();
        let relayed = relayed_key(id, &peer).unwrap();
        assert_eq!(worker_identity(&relayed), Some((id, peer.as_str())));
        assert_eq!(on_its_worker(&relayed), peer);
        assert_eq!(on_its_worker(&peer), peer);
        assert_eq!(relayed_key(id, &direct), None);
    }

    #[test]
    fn a_key_with_a_line_break_or_too_long_is_never_wrapped_nor_read() {
        let id = "00112233aabbccdd";
        let breaks = crate::prompt_lines::LINE_BREAKS.map(String::from);
        for part in breaks
            .into_iter()
            .chain(["\u{1b}".into(), "x".repeat(1024)])
        {
            for inner in [
                serialized_key("conversation", &["claude", &part]),
                process_key(&part, "claude", 7, "11"),
            ] {
                assert_eq!(worker_key(id, &inner), None, "{part:?}");
                assert_eq!(sandbox_key("shop", &inner), None, "{part:?}");
                assert_eq!(peer_key("ana", &inner), None, "{part:?}");
                let wrapped = serialized_key("worker", &[id, &inner]);
                assert_eq!(worker_identity(&wrapped), None, "{part:?}");
                let nested = serialized_key("machine", &["shop", &inner]);
                assert_eq!(worker_key(id, &nested), None, "{part:?}");
            }
        }
    }

    #[test]
    fn peer_keys_wrap_host_and_sandbox_keys_only() {
        let conversation = serialized_key("conversation", &["claude", "abc"]);
        let sandbox = sandbox_key("groceries", &conversation).unwrap();
        let key = peer_key("ana", &sandbox).unwrap();
        assert_eq!(peer_identity(&key), Some(("ana", sandbox.as_str())));
        assert_eq!(key_provider(&key), Some("claude"));
        assert_eq!(process_identity(&key), None);
        assert_eq!(sandbox_identity(&key), None);
        assert!(peer_key("ana", &key).is_none(), "never nested");
        assert!(peer_key("Ana", &sandbox).is_none());
        assert!(peer_key("1ana", &sandbox).is_none());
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
            "vendetta:process:v1/1:s/3:omp/2:04/3:100",
            "vendetta:process:v1/1:s/3:omp/1:0/3:100",
            "vendetta:process:v1/1:s/3:omp/2:42/3:100/extra",
            "vendetta:conversation:v1/3:omp/1:s",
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
    fn the_log_files_a_sandboxes_conversation_apart_from_one_here_of_the_same_id() {
        let here = conversation_key("", "claude", 0, "", "s-1");
        let inside = sandbox_key("groceries", &here).unwrap();
        assert_eq!(logged_identity(&here), Some(("claude", "s-1")));
        assert_eq!(logged_identity(&inside), Some(("claude", inside.as_str())));
        for key in [&here, &inside] {
            let (harness, conversation) = logged_identity(key).unwrap();
            assert_eq!(logged_key(harness, conversation), *key);
        }
        let process = sandbox_key("groceries", &process_key("b", "claude", 1, "2")).unwrap();
        assert_eq!(logged_identity(&process), None);
    }

    #[test]
    fn sandbox_keys_wrap_a_sandboxes_own_keys_and_never_read_as_host_processes() {
        let process = process_key("boot", "claude", 170, "100");
        let conversation = conversation_key("boot", "claude", 170, "100", "s-1");
        for inner in [&process, &conversation] {
            let key = sandbox_key("groceries", inner).unwrap();
            assert!(key.starts_with("vendetta:machine:v1/9:groceries/"));
            assert_eq!(sandbox_identity(&key), Some(("groceries", inner.as_str())));
            assert_eq!(process_identity(&key), None);
            assert_eq!(key_provider(&key), Some("claude"));
            // No nesting: a sandbox's key is never another sandbox's inner key.
            assert_eq!(sandbox_key("other", &key), None);
        }
        assert_eq!(key_provider(&process), Some("claude"));
        assert_eq!(key_provider(&conversation), Some("claude"));
        assert_eq!(
            key_provider("vendetta:conversation:v1/4:nope/1:s"),
            Some("nope")
        );
        assert_eq!(key_provider("vendetta:conversation:v1/4:No P/1:s"), None);
        for name in ["", "Groceries", "-x", "a b", "a/b", &"a".repeat(64)] {
            assert_eq!(sandbox_key(name, &process), None, "{name:?}");
        }
        assert_eq!(sandbox_key("groceries", "not a key"), None);
        for bad in [
            format!(
                "vendetta:machine:v1/9:groceries/{}:{process}x",
                process.len()
            ),
            format!(
                "vendetta:machine:v1/9:Groceries/{}:{process}",
                process.len()
            ),
            format!(
                "vendetta:machine:v1/09:groceries/{}:{process}",
                process.len()
            ),
            "vendetta:machine:v1/9:groceries/6:abcdef".to_owned(),
            "vendetta:machine:v2/9:groceries/1:x".to_owned(),
        ] {
            assert_eq!(sandbox_identity(&bad), None, "{bad}");
        }
    }
}
