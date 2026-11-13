//! Explicit local deletion authority. Ordinary process exits never write this journal.
use crate::history::Entry;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

use muxscope_protocol::services::{BOUND_TOPICS, BoundTopic};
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

/// Where a bound topic lives and what it is called, for a confirmation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct Place {
    /// Where it lives, such as `telegram`, as the plugin that bound it says.
    pub platform: String,
    /// The topic's name without its status symbol.
    pub name: String,
}

/// What answers which chats are bound to a conversation and process.
type Source<'a> = &'a dyn Fn(&str, &str) -> Result<Vec<BoundTopic>>;

fn topics_from(entry: &Entry, source: Source) -> Result<Vec<TopicRef>> {
    Ok(bound_from(entry, source)?
        .into_iter()
        .map(|(topic, _)| topic)
        .collect())
}

/// Every topic, Discord channel, and app chat bound to the entry's exact
/// conversation and process, with where it lives: what each service that
/// serves `bound_topics` answers. Without one, none.
pub(crate) fn bound(entry: &Entry) -> Result<Vec<(TopicRef, Place)>> {
    bound_from(entry, &ask_services)
}

fn bound_from(entry: &Entry, source: Source) -> Result<Vec<(TopicRef, Place)>> {
    let mut topics: Vec<(TopicRef, Place)> = source(&conversation(entry), &process(entry))?
        .into_iter()
        .map(|topic| {
            ensure!(
                topic.destination.thread.is_some(),
                "Refusing a root-chat deletion target"
            );
            Ok((
                TopicRef {
                    account: topic.account,
                    owner: topic.owner,
                    destination: topic.destination,
                },
                Place {
                    platform: topic.platform,
                    name: topic.name,
                },
            ))
        })
        .collect::<Result<_>>()?;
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

/// How long a plugin has to say what it bound.
const BOUND_DEADLINE: std::time::Duration = std::time::Duration::from_secs(5);

/// Asks each service that serves `bound_topics`: in the worker, as the
/// worker; elsewhere (the owner's chooser), through the worker. A service
/// that fails fails the plan, so no chat is left out unseen.
fn ask_services(conversation: &str, process: &str) -> Result<Vec<BoundTopic>> {
    let args = serde_json::json!({"conversation_key": conversation, "process_key": process});
    let serving = |listed: &serde_json::Value| -> Vec<(String, String)> {
        listed["services"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|service| {
                service["methods"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|method| method["name"] == BOUND_TOPICS)
            })
            .filter_map(|service| {
                Some((
                    service["name"].as_str()?.to_owned(),
                    service["plugin"].as_str()?.to_owned(),
                ))
            })
            .collect()
    };
    let parse = |service: &str, answer: serde_json::Value| -> Result<Vec<BoundTopic>> {
        serde_json::from_value(answer["topics"].clone())
            .with_context(|| format!("{service} answered bound_topics with an unknown shape"))
    };
    let mut topics = Vec::new();
    // In the worker, its own registry has them.
    let local = serving(&crate::services::list());
    if !local.is_empty() {
        binders_running(&local)?;
        for (service, _) in local {
            let answer = crate::services::call_as_worker(
                &service,
                BOUND_TOPICS,
                args.clone(),
                None,
                Some(BOUND_DEADLINE),
                &std::sync::atomic::AtomicBool::new(false),
            )
            .with_context(|| format!("Ask {service} which chats are bound"))?;
            topics.extend(parse(&service, answer)?);
        }
        return Ok(topics);
    }
    if cfg!(test) {
        // Unit tests never reach a worker.
        return Ok(topics);
    }
    // Without a worker there is no plugin to ask: nothing it bound is deleted,
    // and the worker plans again before carrying a deletion out.
    let Ok(client) = muxscope_protocol::socket_path()
        .and_then(|socket| muxscope_protocol::Client::connect(&socket, "deletion"))
    else {
        return Ok(topics);
    };
    let listed = serving(&client.call("services", serde_json::json!({}))?);
    binders_running(&listed)?;
    for (service, _) in listed {
        let answer = client
            .call_timeout(
                "service_call",
                serde_json::json!({"service": service, "method": BOUND_TOPICS, "args": args}),
                BOUND_DEADLINE + std::time::Duration::from_secs(1),
            )
            .with_context(|| format!("Ask {service} which chats are bound"))?;
        topics.extend(parse(&service, answer)?);
    }
    client.close();
    Ok(topics)
}

/// The plugins that served `bound_topics`, remembered in the state folder:
/// one still enabled that does not serve it now (restarting, say) stops the
/// plan, so no deletion leaves its chats behind unseen.
fn binders_running(serving: &[(String, String)]) -> Result<()> {
    let path = muxscope_protocol::state_directory().join("bound-topics.json");
    let mut known: std::collections::BTreeSet<String> = std::fs::read(&path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    let config = crate::config::load_current()?;
    let enabled: Vec<&String> = crate::plugins::enabled_plugins(&config)
        .map(|(name, _)| name)
        .collect();
    known.retain(|plugin| enabled.contains(&plugin));
    if let Some(missing) = known
        .iter()
        .find(|plugin| !serving.iter().any(|(_, serving)| serving == *plugin))
    {
        anyhow::bail!(
            "The {missing} plugin binds chats to conversations and is not running; nothing was \
             deleted. Try again once it runs, or turn it off."
        );
    }
    let before = known.len();
    known.extend(serving.iter().map(|(_, plugin)| plugin.clone()));
    if known.len() != before || !path.exists() {
        muxscope_protocol::private_state_directory(path.parent().context("state folder")?)?;
        crate::instances::setup::write_replacing(&path, &serde_json::to_string(&known)?, 0o600)?;
    }
    Ok(())
}

pub(crate) fn prepare(
    directory: &Path,
    entries: &[(Entry, Vec<TopicRef>)],
) -> Result<Vec<Request>> {
    prepare_from(directory, entries, &ask_services)
}

fn prepare_from(
    directory: &Path,
    entries: &[(Entry, Vec<TopicRef>)],
    source: Source,
) -> Result<Vec<Request>> {
    let _parent = private_directory(directory)?;
    // Validate the whole confirmation before writing any authority.
    for (entry, confirmed) in entries {
        ensure!(
            entry.pid > 0 && !entry.boot.is_empty() && !entry.process_start.is_empty(),
            "Conversation has incomplete process identity"
        );
        ensure!(
            topics_from(entry, source)? == *confirmed,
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

    /// A plugin that bound `entry`'s exact conversation and process to `thread`.
    fn binding(
        entry: &Entry,
        thread: &str,
    ) -> impl Fn(&str, &str) -> Result<Vec<BoundTopic>> + use<> {
        let keys = (conversation(entry), process(entry));
        let thread = thread.to_owned();
        move |conversation: &str, process: &str| {
            Ok(
                if (conversation, process) == (keys.0.as_str(), keys.1.as_str()) {
                    vec![topic(&thread, "telegram", "Owned")]
                } else {
                    Vec::new()
                },
            )
        }
    }

    fn topic(thread: &str, platform: &str, name: &str) -> BoundTopic {
        BoundTopic {
            account: "100".into(),
            owner: "200".into(),
            destination: muxscope_protocol::Destination {
                channel: "200".into(),
                thread: Some(thread.into()),
                group: None,
            },
            platform: platform.into(),
            name: name.into(),
        }
    }

    #[test]
    fn changed_binding_rejects_entire_confirmation_before_creating_intent() {
        let root = crate::test_support::tempdir().unwrap();
        let directory = root.path().join("notifications");
        let entry = entry();
        let confirmed = topics_from(&entry, &binding(&entry, "10")).unwrap();
        assert_eq!(confirmed.len(), 1);
        let moved = binding(&entry, "11");
        assert!(prepare_from(&directory, &[(entry, confirmed)], &moved).is_err());
        assert!(list(&directory).unwrap().is_empty());
    }

    #[test]
    fn a_machines_conversation_is_a_valid_deletion_request_with_its_wrapped_keys() {
        let root = crate::test_support::tempdir().unwrap();
        let directory = root.path().join("notifications");
        let mut entry = entry();
        entry.server = format!("{}shop", crate::machines::route::ENTRY_SERVER);
        assert!(process(&entry).starts_with("muxscope:machine:v1/4:shop/"));
        // The plugin is asked with the wrapped keys it bound.
        let source = binding(&entry, "12");
        let confirmed = topics_from(&entry, &source).unwrap();
        assert_eq!(confirmed.len(), 1);
        prepare_from(&directory, &[(entry.clone(), confirmed)], &source).unwrap();
        // The messaging plugin reads it as the authority to delete the machine conversation's chat.
        let listed = list(&directory).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].process_key, process(&entry));
    }

    #[test]
    fn exact_keys_exclude_replacements_and_other_conversations() {
        let entry = entry();
        let source = binding(&entry, "10");
        assert_eq!(
            topics_from(&entry, &source).unwrap()[0]
                .destination
                .thread
                .as_deref(),
            Some("10")
        );
        let mut replacement = entry.clone();
        replacement.process_start = "101".into();
        assert!(topics_from(&replacement, &source).unwrap().is_empty());
        replacement = entry.clone();
        replacement.session_id = "other".into();
        assert!(topics_from(&replacement, &source).unwrap().is_empty());
    }

    #[test]
    fn every_plugins_bindings_are_listed_once_with_their_places_and_never_a_root_chat() {
        let entry = entry();
        let source = |_: &str, _: &str| {
            let mut discord = topic("11", "discord", "owned");
            discord.account = "guild".into();
            Ok(vec![
                topic("12", "app", "Owned"),
                discord,
                topic("10", "telegram", "test / Owned"),
                topic("10", "telegram", "test / Owned"),
            ])
        };
        let places: Vec<_> = bound_from(&entry, &source)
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
                ("12".into(), "app".into(), "Owned".into()),
                ("11".into(), "discord".into(), "owned".into()),
            ] as [(String, String, String); 3]
        );
        let root = |_: &str, _: &str| {
            let mut root = topic("1", "telegram", "x");
            root.destination.thread = None;
            Ok(vec![root])
        };
        assert!(bound_from(&entry, &root).is_err());
        let failing = |_: &str, _: &str| -> Result<Vec<BoundTopic>> { anyhow::bail!("down") };
        assert!(bound_from(&entry, &failing).is_err());
    }

    #[test]
    fn private_resume_preserves_conversation_but_not_old_deletion_authority() {
        let root = crate::test_support::tempdir().unwrap();
        let original = entry();
        let confirmed = topics_from(&original, &binding(&original, "10")).unwrap();
        let mut resumed = original.clone();
        resumed.server = "/tmp/private-socket".into();
        resumed.pid += 1;
        resumed.process_start = "200".into();
        assert_eq!(conversation(&original), conversation(&resumed));
        // The plugin now binds the resumed process instead.
        let rebound = binding(&resumed, "10");
        assert_eq!(topics_from(&resumed, &rebound).unwrap(), confirmed);
        assert!(topics_from(&original, &rebound).unwrap().is_empty());
        assert!(prepare_from(root.path(), &[(original, confirmed)], &rebound).is_err());
        assert!(list(root.path()).unwrap().is_empty());
    }

    #[test]
    fn accepted_deletion_survives_chooser_exit_and_uncertain_delivery_is_not_replayable() {
        let root = crate::test_support::tempdir().unwrap();
        let directory = root.path().join("notifications");
        let entry = entry();
        let source = binding(&entry, "10");
        let requests = prepare_from(
            &directory,
            &[(entry.clone(), topics_from(&entry, &source).unwrap())],
            &source,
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
