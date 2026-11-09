//! Explicit local deletion authority. Ordinary process exits never write this journal.
use crate::history::Entry;
use anyhow::{Result, ensure};
use muxscope_protocol::Destination;
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

pub(crate) use muxscope_protocol::{DeletionState as State, TopicRef};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Request {
    pub id: String,
    pub entry: Entry,
    pub conversation_key: String,
    pub process_key: String,
    pub topics: Vec<TopicRef>,
    pub state: State,
}

pub(crate) fn directory() -> PathBuf {
    crate::hooks::directory().join("notifications")
}

pub(crate) fn conversation(entry: &Entry) -> String {
    let key = crate::mcp_control::conversation_key(
        &entry.boot,
        &entry.provider,
        entry.pid,
        &entry.process_start,
        &entry.session_id,
    );
    in_machine(entry, key)
}

/// The entry's process key; a machine's entry's, wrapped with its name.
pub(crate) fn process(entry: &Entry) -> String {
    let key = crate::mcp_control::process_key(
        &entry.boot,
        &entry.provider,
        entry.pid,
        &entry.process_start,
    );
    in_machine(entry, key)
}

fn in_machine(entry: &Entry, key: String) -> String {
    match crate::machines::route::entry_machine(entry) {
        Some(name) => muxscope_protocol::machine_key(name, &key).unwrap_or(key),
        None => key,
    }
}

fn private_directory(path: &Path) -> Result<File> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)?;
    let metadata = fs::symlink_metadata(path)?;
    ensure!(
        metadata.is_dir()
            && metadata.uid() == muxscope_protocol::process::uid()
            && metadata.mode() & 0o077 == 0,
        "Lifecycle directory must be private and owned by you"
    );
    let file = File::open(path)?;
    file.lock()?;
    if let Some(parent) = path.parent() {
        File::open(parent)?.sync_all()?;
    }
    Ok(file)
}

fn read<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let metadata = file.metadata()?;
    ensure!(
        metadata.is_file()
            && metadata.uid() == muxscope_protocol::process::uid()
            && metadata.mode() & 0o077 == 0
            && metadata.len() <= 8 * 1024 * 1024,
        "Unsafe lifecycle state file"
    );
    let mut bytes = Vec::new();
    file.take(8 * 1024 * 1024 + 1).read_to_end(&mut bytes)?;
    Ok(serde_json::from_slice(&bytes)?)
}

fn save(path: &Path, request: &Request) -> Result<()> {
    let temporary = path.with_extension(format!("{}.tmp", std::process::id()));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temporary)?;
    let result = (|| {
        file.write_all(&serde_json::to_vec(request)?)?;
        file.sync_all()?;
        fs::rename(&temporary, path)?;
        File::open(path.parent().expect("lifecycle parent"))?.sync_all()?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}

pub(crate) fn list(directory: &Path) -> Result<Vec<Request>> {
    let path = directory.join("lifecycle");
    if !path.exists() {
        return Ok(Vec::new());
    }
    let _lock = private_directory(&path)?;
    fs::read_dir(path)?
        .map(|file| {
            let path = file?.path();
            if path
                .extension()
                .is_some_and(|extension| extension == "json")
            {
                let request: Request = read(&path)?;
                ensure!(
                    path.file_stem().and_then(|name| name.to_str()) == Some(request.id.as_str())
                        && !request.id.is_empty()
                        && request
                            .id
                            .bytes()
                            .all(|byte| byte.is_ascii_digit() || byte == b'-')
                        && request.entry.pid > 0
                        && !request.entry.boot.is_empty()
                        && !request.entry.process_start.is_empty()
                        && request.conversation_key == conversation(&request.entry)
                        // A machine's entry's keys are wrapped with its name, as `prepare` writes them.
                        && request.process_key == process(&request.entry)
                        && request.topics.len() <= 1
                        && request.topics.iter().all(|topic| !topic.account.is_empty()
                            && !topic.owner.is_empty()
                            && !topic.destination.channel.is_empty()
                            && topic
                                .destination
                                .thread
                                .as_ref()
                                .is_some_and(|thread| !thread.is_empty())),
                    "Invalid lifecycle deletion authority"
                );
                Ok(Some(request))
            } else {
                Ok(None)
            }
        })
        .filter_map(|result| result.transpose())
        .collect()
}

pub(crate) fn transition(directory: &Path, id: &str, expected: State, next: State) -> Result<()> {
    ensure!(
        !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit() || byte == b'-'),
        "Invalid deletion receipt ID"
    );
    ensure!(
        matches!(
            (expected, next),
            (State::Prepared, State::Ready | State::Blocked)
                | (
                    State::Ready,
                    State::Uncertain | State::Blocked | State::Deleted
                )
                | (State::Uncertain, State::Deleted | State::Blocked)
        ),
        "Invalid deletion receipt transition"
    );
    let path = directory.join("lifecycle");
    let _lock = private_directory(&path)?;
    let path = path.join(format!("{id}.json"));
    let mut request: Request = read(&path)?;
    ensure!(
        request.id == id && request.state == expected,
        "Deletion receipt changed; operation not replayed"
    );
    request.state = next;
    save(&path, &request)
}

/// Recover an accepted local deletion if its chooser died with the selected pane.
/// This never signals a process or infers authority without an explicit request.
pub(crate) fn recover_prepared(directory: &Path, request: &Request) -> Result<bool> {
    if request.state != State::Prepared || !request.entry.process_exited() {
        return Ok(false);
    }
    let mut entry = request.entry.clone();
    entry.exited = true;
    let history = directory
        .parent()
        .ok_or_else(|| anyhow::anyhow!("Missing state parent"))?
        .join("history");
    crate::history::delete_from(&history, &entry)?;
    match transition(directory, &request.id, State::Prepared, State::Ready) {
        Ok(()) => Ok(true),
        Err(error) => {
            if list(directory)?.iter().any(|current| {
                current.id == request.id
                    && matches!(
                        current.state,
                        State::Ready | State::Uncertain | State::Deleted
                    )
            }) {
                Ok(true)
            } else {
                Err(error)
            }
        }
    }
}

/// The messaging platforms whose router checkpoints bind conversations to
/// topics, Discord channels, and app chats.
const PLATFORMS: [&str; 3] = ["telegram", "discord", "app"];

#[derive(Deserialize)]
struct Checkpoint {
    platform: String,
    account: String,
    owner: String,
    topics: Vec<Binding>,
}
#[derive(Deserialize)]
struct Binding {
    conversation_key: String,
    process_key: String,
    destination: Option<Destination>,
    #[serde(default)]
    name: String,
    #[serde(default)]
    deleted: bool,
}

/// Where a bound topic lives and what it is called, for a confirmation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct Place {
    /// `telegram`, `discord`, or `app`.
    pub platform: String,
    /// The topic's name without its status symbol.
    pub name: String,
}

/// Read metadata only. Never read credentials or contact a messaging service.
pub(crate) fn topics(directory: &Path, entry: &Entry) -> Result<Vec<TopicRef>> {
    Ok(bound(directory, entry)?
        .into_iter()
        .map(|(topic, _)| topic)
        .collect())
}

/// Every topic, Discord channel, and app chat bound to the entry's exact
/// conversation and process, with where it lives.
pub(crate) fn bound(directory: &Path, entry: &Entry) -> Result<Vec<(TopicRef, Place)>> {
    let files = match fs::read_dir(directory) {
        Ok(files) => files,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.into()),
    };
    let conversation = conversation(entry);
    let process = process(entry);
    let mut topics = Vec::new();
    for file in files {
        let file = file?;
        let name = file.file_name();
        let name = name.to_string_lossy();
        let Some(platform) = PLATFORMS.into_iter().find(|platform| {
            name.strip_prefix("messaging-")
                .and_then(|rest| rest.strip_prefix(platform))
                .is_some_and(|rest| rest.starts_with('-'))
        }) else {
            continue;
        };
        if !name.ends_with(".json") {
            continue;
        }
        let checkpoint: Checkpoint = read(&file.path())?;
        if checkpoint.platform != platform {
            continue;
        }
        for binding in checkpoint.topics {
            // A resumed conversation with another process is not this confirmation's target.
            if !binding.deleted
                && binding.conversation_key == conversation
                && binding.process_key == process
                && let Some(destination) = binding.destination
            {
                ensure!(
                    destination.thread.is_some(),
                    "Refusing a root-chat deletion target"
                );
                let name = binding
                    .name
                    .split_once(' ')
                    .filter(|(symbol, _)| {
                        matches!(*symbol, "▶" | "✓" | "?" | "⚠" | "◌" | "○" | "■")
                    })
                    .map_or(binding.name.as_str(), |(_, body)| body)
                    .to_owned();
                topics.push((
                    TopicRef {
                        account: checkpoint.account.clone(),
                        owner: checkpoint.owner.clone(),
                        destination,
                    },
                    Place {
                        platform: platform.into(),
                        name,
                    },
                ));
            }
        }
    }
    let key = |topic: &TopicRef| {
        (
            topic.account.clone(),
            topic.owner.clone(),
            topic.destination.channel.clone(),
            topic.destination.thread.clone(),
        )
    };
    topics.sort_by_key(|(topic, _)| key(topic));
    topics.dedup_by(|(left, _), (right, _)| left == right);
    Ok(topics)
}

pub(crate) fn prepare(
    directory: &Path,
    entries: &[(Entry, Vec<TopicRef>)],
) -> Result<Vec<Request>> {
    let _parent = private_directory(directory)?;
    // Validate the whole confirmation before writing any authority.
    for (entry, confirmed) in entries {
        ensure!(
            entry.pid > 0 && !entry.boot.is_empty() && !entry.process_start.is_empty(),
            "Conversation has incomplete process identity"
        );
        ensure!(
            topics(directory, entry)? == *confirmed,
            "Topics or chats changed; review a fresh confirmation"
        );
    }
    let path = directory.join("lifecycle");
    let _lock = private_directory(&path)?;
    let nonce = chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default();
    let mut requests = Vec::new();
    for (entry, topics) in entries {
        let groups = if topics.is_empty() {
            vec![Vec::new()]
        } else {
            topics.iter().cloned().map(|topic| vec![topic]).collect()
        };
        for topics in groups {
            let request = Request {
                id: format!("{}-{nonce}-{}", std::process::id(), requests.len()),
                entry: entry.clone(),
                conversation_key: conversation(entry),
                process_key: process(entry),
                topics,
                state: State::Prepared,
            };
            let destination = path.join(format!("{}.json", request.id));
            ensure!(!destination.exists(), "Deletion request already exists");
            save(&destination, &request)?;
            requests.push(request);
        }
    }
    Ok(requests)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn entry() -> Entry {
        Entry {
            boot: muxscope_ui_common::process::boot_id().into(),
            server: "/tmp/owned-socket".into(),
            managed: false,
            pane: "%1".into(),
            tmux_session: "$1".into(),
            provider: "omp".into(),
            pid: 42_424_242,
            process_start: "100".into(),
            session_id: "owned-conversation".into(),
            session_profile_id: None,
            cwd: String::new(),
            session_file: String::new(),
            exited: true,
            state: crate::codex::State::Idle,
            activity: None,
            detail: String::new(),
            updated_ms: chrono::Utc::now().timestamp_millis(),
            title: "Owned".into(),
            project: "test".into(),
            tab: "0: test".into(),
        }
    }

    fn checkpoint(directory: &Path, entry: &Entry, thread: &str) {
        fs::create_dir_all(directory).unwrap();
        fs::set_permissions(directory, fs::Permissions::from_mode(0o700)).unwrap();
        let path = directory.join("messaging-telegram-100-200.json");
        fs::write(&path, serde_json::to_vec(&serde_json::json!({
            "platform": "telegram", "account": "100", "owner": "200", "topics": [{
                "conversation_key": conversation(entry),
                "process_key": crate::mcp_control::process_key(&entry.boot, &entry.provider, entry.pid, &entry.process_start),
                "destination": {"channel":"200", "thread":thread}, "deleted":false
            }]
        })).unwrap()).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
    }

    #[test]
    fn changed_binding_rejects_entire_confirmation_before_creating_intent() {
        let root = crate::test_support::tempdir().unwrap();
        let directory = root.path().join("notifications");
        let entry = entry();
        checkpoint(&directory, &entry, "10");
        let confirmed = topics(&directory, &entry).unwrap();
        checkpoint(&directory, &entry, "11");
        assert!(prepare(&directory, &[(entry, confirmed)]).is_err());
        assert!(list(&directory).unwrap().is_empty());
    }

    #[test]
    fn a_machines_conversation_is_a_valid_deletion_request_with_its_wrapped_keys() {
        let root = crate::test_support::tempdir().unwrap();
        let directory = root.path().join("notifications");
        let mut entry = entry();
        entry.server = format!("{}shop", crate::machines::route::ENTRY_SERVER);
        fs::create_dir_all(&directory).unwrap();
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();
        let path = directory.join("messaging-app-native-200.json");
        fs::write(
            &path,
            serde_json::to_vec(&serde_json::json!({
                "platform": "app", "account": "native", "owner": "200", "topics": [{
                    "conversation_key": conversation(&entry), "process_key": process(&entry),
                    "destination": {"channel": "200", "thread": "12"}, "name": "Shopping list"
                }]
            }))
            .unwrap(),
        )
        .unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(process(&entry).starts_with("muxscope:machine:v1/4:shop/"));
        let confirmed = topics(&directory, &entry).unwrap();
        assert_eq!(confirmed.len(), 1);
        prepare(&directory, &[(entry.clone(), confirmed)]).unwrap();
        // The messaging plugin reads it as the authority to delete the machine conversation's chat.
        let listed = list(&directory).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].process_key, process(&entry));
    }

    #[test]
    fn exact_keys_exclude_replacements_and_other_conversations() {
        let root = crate::test_support::tempdir().unwrap();
        let entry = entry();
        checkpoint(root.path(), &entry, "10");
        assert_eq!(
            topics(root.path(), &entry).unwrap()[0]
                .destination
                .thread
                .as_deref(),
            Some("10")
        );
        let mut replacement = entry.clone();
        replacement.process_start = "101".into();
        assert!(topics(root.path(), &replacement).unwrap().is_empty());
        replacement = entry;
        replacement.session_id = "other".into();
        assert!(topics(root.path(), &replacement).unwrap().is_empty());
    }

    #[test]
    fn telegram_discord_and_app_bindings_are_listed_with_their_places() {
        let root = crate::test_support::tempdir().unwrap();
        let entry = entry();
        let write = |file: &str, platform: &str, account: &str, thread: &str, name: &str| {
            let path = root.path().join(file);
            fs::write(&path, serde_json::to_vec(&serde_json::json!({
                "platform": platform, "account": account, "owner": "200", "topics": [{
                    "conversation_key": conversation(&entry),
                    "process_key": crate::mcp_control::process_key(&entry.boot, &entry.provider, entry.pid, &entry.process_start),
                    "destination": {"channel": "200", "thread": thread}, "name": name
                }]
            })).unwrap()).unwrap();
            fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
        };
        write(
            "messaging-telegram-100-200.json",
            "telegram",
            "100",
            "10",
            "■ test / Owned",
        );
        write(
            "messaging-discord-guild-200.json",
            "discord",
            "guild",
            "11",
            "owned",
        );
        write(
            "messaging-app-native-200.json",
            "app",
            "native",
            "12",
            "✓ Owned",
        );
        // A checkpoint whose contents name another platform than its file is not read.
        write(
            "messaging-app-other-200.json",
            "telegram",
            "other",
            "13",
            "x",
        );
        write("messaging-fake-x-200.json", "fake", "x", "14", "x");
        let places: Vec<_> = bound(root.path(), &entry)
            .unwrap()
            .into_iter()
            .map(|(topic, place)| {
                (
                    topic.destination.thread.unwrap(),
                    place.platform,
                    place.name,
                )
            })
            .collect();
        assert_eq!(
            places,
            [
                ("10".into(), "telegram".into(), "test / Owned".into()),
                ("11".into(), "discord".into(), "owned".into()),
                ("12".into(), "app".into(), "Owned".into()),
            ] as [(String, String, String); 3]
        );
        assert_eq!(topics(root.path(), &entry).unwrap().len(), 3);
    }

    #[test]
    fn private_resume_preserves_conversation_but_not_old_deletion_authority() {
        let root = crate::test_support::tempdir().unwrap();
        let original = entry();
        checkpoint(root.path(), &original, "10");
        let confirmed = topics(root.path(), &original).unwrap();
        let mut resumed = original.clone();
        resumed.server = "/tmp/private-socket".into();
        resumed.pid += 1;
        resumed.process_start = "200".into();
        assert_eq!(conversation(&original), conversation(&resumed));
        assert!(topics(root.path(), &resumed).unwrap().is_empty());

        checkpoint(root.path(), &resumed, "10");
        assert_eq!(topics(root.path(), &resumed).unwrap(), confirmed);
        assert!(topics(root.path(), &original).unwrap().is_empty());
        assert!(prepare(root.path(), &[(original, confirmed)]).is_err());
        assert!(list(root.path()).unwrap().is_empty());
    }

    #[test]
    fn accepted_deletion_survives_chooser_exit_and_uncertain_delivery_is_not_replayable() {
        let root = crate::test_support::tempdir().unwrap();
        let directory = root.path().join("notifications");
        let entry = entry();
        checkpoint(&directory, &entry, "10");
        let requests = prepare(
            &directory,
            &[(entry.clone(), topics(&directory, &entry).unwrap())],
        )
        .unwrap();
        assert_eq!(list(&directory).unwrap()[0].state, State::Prepared);
        assert!(recover_prepared(&directory, &requests[0]).unwrap());
        assert!(root.path().join("history/deleted.json").exists());
        transition(&directory, &requests[0].id, State::Ready, State::Uncertain).unwrap();
        assert!(transition(&directory, &requests[0].id, State::Ready, State::Uncertain).is_err());
        assert!(transition(&directory, &requests[0].id, State::Uncertain, State::Ready).is_err());
        assert_eq!(list(&directory).unwrap()[0].state, State::Uncertain);
    }

    #[test]
    fn recovery_never_deletes_a_live_process_history() {
        let root = crate::test_support::tempdir().unwrap();
        let directory = root.path().join("notifications");
        let mut entry = entry();
        entry.pid = std::process::id();
        entry.process_start = crate::codex::process_start(entry.pid);
        let requests = prepare(&directory, &[(entry, Vec::new())]).unwrap();
        assert!(!recover_prepared(&directory, &requests[0]).unwrap());
        assert_eq!(list(&directory).unwrap()[0].state, State::Prepared);
        assert!(!root.path().join("history/deleted.json").exists());
    }
}
