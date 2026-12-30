//! Explicit local deletion authority. Ordinary process exits never write this journal.
use crate::agents::history::Entry;
use crate::agents::history::Recorded as _;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

use vendetta_protocol::services::{BOUND_TOPICS, BoundTopic};
pub use vendetta_protocol::{DeletionState as State, TopicRef};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Request {
    pub id: String,
    pub entry: Entry,
    pub conversation_key: String,
    pub process_key: String,
    pub topics: Vec<TopicRef>,
    pub state: State,
    /// Another process ran the conversation since: this says nothing of it any
    /// more, for good ([`ran_again`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ran_again: bool,
}

pub fn directory() -> PathBuf {
    crate::agents::hooks::directory().join("notifications")
}

pub fn conversation(entry: &Entry) -> String {
    entry.conversation()
}

/// The entry's process key; a sandbox's entry's, wrapped with its name.
pub(super) fn process(entry: &Entry) -> String {
    entry.process()
}

fn private_directory(path: &Path) -> Result<File> {
    vendetta_protocol_rt::private_directory(
        path,
        "Lifecycle directory must be private and owned by you",
    )?;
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
            && metadata.uid() == vendetta_protocol_rt::process::uid()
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

/// What the lifecycle folder was when last listed: its inode, change and
/// modification times. A request is saved by renaming a file into it and
/// removed by unlinking one, so any change to its requests changes this.
pub type FolderStamp = (u64, i64, i64, i64, i64);

impl Request {
    /// When it was made, which its ID holds ([`prepare`]).
    fn made_ms(&self) -> i64 {
        let nanos = self.id.split('-').nth(1).and_then(|at| at.parse().ok());
        nanos.map_or(i64::MAX, |nanos: i64| nanos / 1_000_000)
    }

    /// Whether `entry` is of a later run of its conversation. A process that had
    /// left the conversation before the deletion can have an older record of it.
    pub(super) fn is_before(&self, entry: &Entry) -> bool {
        self.conversation_key == conversation(entry)
            && self.process_key != process(entry)
            && self.made_ms() < entry.updated_ms
    }
}

/// Voids for good each receipt of the conversation `entry` that this run of it
/// followed: whoever ran it again uses it, whatever becomes of its journal.
pub(super) fn ran_again(directory: &Path, entry: &Entry) -> Result<()> {
    let followed = |request: &Request| !request.ran_again && request.is_before(entry);
    let requests = list(directory)?;
    if !requests.iter().any(followed) {
        return Ok(());
    }
    let path = directory.join("lifecycle");
    let _lock = private_directory(&path)?;
    for request in requests.iter().filter(|request| followed(request)) {
        let path = path.join(format!("{}.json", request.id));
        // Its state may have changed since it was listed.
        let mut request: Request = read(&path)?;
        request.ran_again = true;
        save(&path, &request)?;
    }
    Ok(())
}

/// The receipts of `conversation` whose deletion was carried out: none stands
/// once every one of them is [`Request::ran_again`].
pub(super) fn carried_out<'a>(
    requests: &'a [Request],
    conversation: &'a str,
) -> impl Iterator<Item = &'a Request> {
    requests.iter().filter(move |request| {
        request.conversation_key == conversation
            && matches!(
                request.state,
                State::Ready | State::Uncertain | State::Deleted
            )
    })
}

fn folder_stamp(path: &Path) -> Option<FolderStamp> {
    let meta = fs::symlink_metadata(path).ok()?;
    Some((
        meta.ino(),
        meta.mtime(),
        meta.mtime_nsec(),
        meta.ctime(),
        meta.ctime_nsec(),
    ))
}

/// How recent a folder change may be and its listing still be kept: a
/// change within one timestamp tick of the last can leave the stamp as it
/// was, so a listing that young is read again next time.
const SETTLED: std::time::Duration = std::time::Duration::from_secs(1);

/// Whether each request's process has exited, each process read once: many
/// requests can name one process, whose every conversation was deleted.
pub fn processes_exited(requests: &[Request]) -> Vec<bool> {
    let mut read = std::collections::HashMap::new();
    requests
        .iter()
        .map(|request| {
            let entry = &request.entry;
            *read
                .entry((
                    entry.elsewhere(),
                    entry.boot.as_str(),
                    entry.pid,
                    entry.process_start.as_str(),
                ))
                .or_insert_with(|| entry.process_exited())
        })
        .collect()
}

/// The requests, read again only after the folder changes: listings, the
/// overview, and auto-delete ask several times a second, and a worker can
/// hold a thousand requests. Shared with the kept listing, never copied.
pub fn list(directory: &Path) -> Result<std::sync::Arc<Vec<Request>>> {
    Ok(list_stamped(directory)?.1)
}

/// Like [`list`], also returning the settled
/// folder stamp when the folder exists and has settled past [`SETTLED`].
pub fn list_stamped(
    directory: &Path,
) -> Result<(Option<FolderStamp>, std::sync::Arc<Vec<Request>>)> {
    type Listed = Option<(PathBuf, FolderStamp, std::sync::Arc<Vec<Request>>)>;
    vendetta_instance::instance_local! {
        static LISTED: std::sync::Mutex<Listed> = std::sync::Mutex::new(None);
    }
    let path = directory.join("lifecycle");
    let stamp = folder_stamp(&path);
    if let Some(stamp) = stamp
        && let Some((listed_path, listed, requests)) = LISTED
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .as_ref()
        && *listed_path == path
        && *listed == stamp
    {
        return Ok((Some(stamp), requests.clone()));
    }
    let requests = std::sync::Arc::new(list_afresh(&path)?);
    let settled = stamp.is_some_and(|(_, seconds, nanos, _, _)| {
        let changed = std::time::UNIX_EPOCH
            + std::time::Duration::new(seconds.max(0) as u64, nanos.clamp(0, 999_999_999) as u32);
        changed.elapsed().is_ok_and(|age| age >= SETTLED)
    });
    // Stamped before the read: a change during it is a newer stamp.
    let settled_stamp = stamp.filter(|_| settled);
    if let Some(stamp) = settled_stamp {
        *LISTED
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) =
            Some((path, stamp, requests.clone()));
    }
    Ok((settled_stamp, requests))
}

fn list_afresh(path: &Path) -> Result<Vec<Request>> {
    if !path.exists() {
        return Ok(Vec::new());
    }
    let _lock = private_directory(path)?;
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
                        // A sandbox's entry's keys are wrapped with its name, as `prepare` writes them.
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

pub fn transition(directory: &Path, id: &str, expected: State, next: State) -> Result<()> {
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
                | (State::Blocked, State::Uncertain)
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
    ensure!(
        !(request.ran_again && next == State::Uncertain),
        "The conversation ran again since; its chat stays"
    );
    request.state = next;
    save(&path, &request)
}

/// Recover an accepted local deletion if its chooser died with the selected pane.
/// This never signals a process or infers authority without an explicit request.
pub fn recover_prepared(directory: &Path, request: &Request) -> Result<bool> {
    if request.state != State::Prepared || !request.entry.process_exited() {
        return Ok(false);
    }
    let mut entry = request.entry.clone();
    entry.exited = true;
    let history = directory
        .parent()
        .ok_or_else(|| anyhow::anyhow!("Missing state parent"))?
        .join("history");
    // Used again since it was asked for, as after a crash cut it off: it stays.
    let used = (list(directory)?.iter())
        .any(|current| current.id == request.id && current.ran_again)
        || crate::agents::history::ran_since(&history, request);
    if used {
        return Ok(false);
    }
    crate::agents::history::delete_from(&history, &entry)?;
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

pub(super) use vendetta_protocol::deletion::Place;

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
pub(super) fn bound(entry: &Entry) -> Result<Vec<(TopicRef, Place)>> {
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
                    service: topic.service,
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
            topic.service.clone(),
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

/// Exited entries for the processes chats are still bound to under
/// `conversation`, which no live agent or history entry knows any more: each
/// built from its process key, so the normal deletion path deletes its chats.
/// A process still running or a sandbox's is left out. Another worker's
/// conversation (a `worker:` key) is that worker's to delete: once it did,
/// its chats here go the same way, its process taken as exited.
pub fn orphaned(conversation: &str) -> Result<Vec<Entry>> {
    orphaned_from(conversation, &|conversation| {
        ask_services_for(conversation, None)
    })
}

fn orphaned_from(
    conversation: &str,
    source: &dyn Fn(&str) -> Result<Vec<BoundTopic>>,
) -> Result<Vec<Entry>> {
    if session_of(conversation).is_none() {
        return Ok(Vec::new());
    }
    let mut processes: Vec<String> = source(conversation)?
        .into_iter()
        .map(|topic| topic.process_key)
        .collect();
    processes.sort();
    processes.dedup();
    Ok(processes
        .iter()
        .filter_map(|process| exited_entry(conversation, process))
        .collect())
}

/// Whose `key` is: `server` as an entry of that worker or sandbox, or of
/// another worker's sandbox, has it (empty: this worker's own), and the key there.
fn origin(key: &str) -> (String, &str) {
    use vendetta_protocol::history::{SANDBOX_SERVER, WORKER_SERVER};
    if let Some((worker, inner)) = vendetta_protocol::worker_identity(key) {
        return match origin(inner) {
            (sandbox, own) if sandbox.is_empty() => (format!("{WORKER_SERVER}{worker}"), own),
            (sandbox, own) => (format!("{WORKER_SERVER}{worker}/{sandbox}"), own),
        };
    }
    match vendetta_protocol::sandbox_identity(key) {
        Some((sandbox, inner)) => (format!("{SANDBOX_SERVER}{sandbox}"), inner),
        None => (String::new(), key),
    }
}

/// A conversation key's session: none in one that is its process.
fn session_of(conversation: &str) -> Option<&str> {
    let (_, own) = origin(conversation);
    match vendetta_protocol::conversation_identity(own) {
        Some((_, session)) => Some(session),
        None => vendetta_protocol::process_identity(own).map(|_| ""),
    }
}

/// The exited entry of `conversation` in `process`, from their keys alone:
/// none while that process runs here, or when it is not one of that
/// conversation's worker or sandbox.
pub fn exited_entry(conversation: &str, process: &str) -> Option<Entry> {
    let session = session_of(conversation)?;
    let (server, own) = origin(process);
    if server != origin(conversation).0 {
        return None;
    }
    let (boot, provider, pid, start) = vendetta_protocol::process_identity(own)?;
    let entry = Entry {
        boot: boot.into(),
        server,
        managed: false,
        pane: String::new(),
        tmux_session: String::new(),
        provider: provider.into(),
        pid,
        process_start: start.into(),
        session_id: session.into(),
        cwd: String::new(),
        session_file: String::new(),
        session_profile_id: None,
        exited: true,
        state: crate::agents::discovery::State::Unknown,
        activity: None,
        detail: String::new(),
        updated_ms: 0,
        title: String::new(),
        project: String::new(),
        tab: String::new(),
        background: Vec::new(),
        turn: None,
    };
    (entry.conversation() == conversation && entry.process_exited()).then_some(entry)
}

/// How long a plugin has to say what it bound.
const BOUND_DEADLINE: std::time::Duration = std::time::Duration::from_secs(5);

/// Asks each service that serves `bound_topics`, as the worker, which alone
/// plans deletions. A service that fails fails the plan, so no chat is left
/// out unseen.
fn ask_services(conversation: &str, process: &str) -> Result<Vec<BoundTopic>> {
    ask_services_for(conversation, Some(process))
}

/// [`ask_services`], or without a process, the conversation's chats under any.
fn ask_services_for(conversation: &str, process: Option<&str>) -> Result<Vec<BoundTopic>> {
    let mut args = serde_json::json!({"conversation_key": conversation});
    if let Some(process) = process {
        args["process_key"] = process.into();
    }
    let parse = |service: &str, answer: serde_json::Value| -> Result<Vec<BoundTopic>> {
        serde_json::from_value(answer["topics"].clone())
            .with_context(|| format!("{service} answered bound_topics with an unknown shape"))
    };
    let mut topics = Vec::new();
    let serving = binders();
    if serving.is_empty() && vendetta_base::harnesses::in_process() {
        // Tests have no plugins, and keep out of the state folder.
        return Ok(topics);
    }
    // A binder that is enabled but not serving now stops the plan.
    binders_running(&serving)?;
    for (service, _) in serving {
        let answer = vendetta_plugins::services::call_as_worker(
            &service,
            BOUND_TOPICS,
            args.clone(),
            None,
            Some(BOUND_DEADLINE),
            &std::sync::atomic::AtomicBool::new(false),
        )
        .with_context(|| format!("Ask {service} which chats are bound"))?;
        topics.extend(parse(&service, answer)?.into_iter().map(|mut topic| {
            topic.service.clone_from(&service);
            topic
        }));
    }
    Ok(topics)
}

/// The services that say now which chats are bound (`bound_topics`), each with
/// its plugin.
fn binders() -> Vec<(String, String)> {
    vendetta_plugins::services::list()["services"]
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
}

/// Whether `plugin` says now which of its chats are bound.
pub fn binds_chats(plugin: &str) -> bool {
    binders().iter().any(|(_, binder)| binder == plugin)
}

/// The topics a deletion already on its way deletes, of conversation `of` alone
/// when it is named; none does for one whose conversation ran again since.
pub fn on_their_way(of: Option<&str>) -> Result<Vec<TopicRef>> {
    Ok(list(&directory())?
        .iter()
        .filter(|request| of.is_none_or(|of| conversation(&request.entry) == of))
        .filter(|request| {
            !request.ran_again
                && matches!(
                    request.state,
                    State::Prepared | State::Ready | State::Uncertain
                )
        })
        .flat_map(|request| request.topics.iter().cloned())
        .collect())
}

/// The plugins that served `bound_topics`, remembered in the state folder:
/// one still enabled that does not serve it now (restarting, say) stops the
/// plan, so no deletion leaves its chats behind unseen.
fn binders_running(serving: &[(String, String)]) -> Result<()> {
    let path = vendetta_protocol_rt::state_directory().join("bound-topics.json");
    let mut known: std::collections::BTreeSet<String> = std::fs::read(&path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    let config = vendetta_base::config::load_current()?;
    let enabled: Vec<&String> = vendetta_plugins::enabled_plugins(&config.plugins)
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
        vendetta_protocol_rt::private_state_directory(path.parent().context("state folder")?)?;
        vendetta_base::files::write_replacing(&path, &serde_json::to_string(&known)?, 0o600)?;
    }
    Ok(())
}

/// Refused as other chats are bound to a conversation of the plan by now; nothing was written.
#[derive(Debug)]
pub struct ChatsChanged {
    /// Every chat confirmed is still there, beside others.
    pub added: bool,
    /// Those bound now, each with its process.
    pub now: Vec<crate::agents::deletion::SeenChat>,
}

impl std::fmt::Display for ChatsChanged {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str(vendetta_protocol::rpc::deletions::CHATS_CHANGED)
    }
}

impl std::error::Error for ChatsChanged {}

/// Whether the chats bound `now` are those `confirmed`, entry by entry.
pub(super) fn chats_unchanged(
    now: &[Vec<TopicRef>],
    confirmed: &[(Entry, Vec<TopicRef>)],
) -> std::result::Result<(), ChatsChanged> {
    let mut pairs = now.iter().zip(confirmed.iter().map(|(_, bound)| bound));
    if pairs.clone().all(|(now, confirmed)| now == confirmed) {
        return Ok(());
    }
    // One gone from any of them may be with a process the conversation runs in again.
    let added = pairs.all(|(now, confirmed)| confirmed.iter().all(|chat| now.contains(chat)));
    let now = now.iter().zip(confirmed).flat_map(|(now, (entry, _))| {
        let process = process(entry);
        now.iter().map(move |chat| (process.clone(), chat.clone()))
    });
    Err(ChatsChanged {
        added,
        now: now.collect(),
    })
}

pub fn prepare(directory: &Path, entries: &[(Entry, Vec<TopicRef>)]) -> Result<Vec<Request>> {
    prepare_from(directory, entries, &ask_services)
}

fn prepare_from(
    directory: &Path,
    entries: &[(Entry, Vec<TopicRef>)],
    source: Source,
) -> Result<Vec<Request>> {
    let _parent = private_directory(directory)?;
    // Validate the whole confirmation before writing any authority.
    let mut now = Vec::with_capacity(entries.len());
    for (entry, _) in entries {
        ensure!(
            entry.pid > 0 && !entry.boot.is_empty() && !entry.process_start.is_empty(),
            "Conversation has incomplete process identity"
        );
        now.push(topics_from(entry, source)?);
    }
    chats_unchanged(&now, entries)?;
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
                ran_again: false,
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
            boot: vendetta_ui_common::process::boot_id().into(),
            server: "/tmp/owned-socket".into(),
            managed: false,
            pane: "%1".into(),
            tmux_session: "$1".into(),
            provider: "fixture".into(),
            pid: 42_424_242,
            process_start: "100".into(),
            session_id: "owned-conversation".into(),
            session_profile_id: None,
            cwd: String::new(),
            session_file: String::new(),
            exited: true,
            state: crate::agents::discovery::State::Idle,
            activity: None,
            detail: String::new(),
            updated_ms: chrono::Utc::now().timestamp_millis(),
            title: "Owned".into(),
            project: "test".into(),
            tab: "0: test".into(),
            background: Vec::new(),
            turn: None,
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
            destination: vendetta_protocol::Destination {
                channel: "200".into(),
                thread: Some(thread.into()),
                group: None,
            },
            platform: platform.into(),
            name: name.into(),
            process_key: String::new(),
            service: String::new(),
        }
    }

    #[test]
    fn requests_of_one_process_read_it_once() {
        let request = |entry: Entry, n: usize| Request {
            id: format!("{}-{n}", entry.pid),
            conversation_key: format!("conversation-{n}"),
            process_key: process(&entry),
            entry,
            topics: Vec::new(),
            state: State::Deleted,
            ran_again: false,
        };
        let mut running = entry();
        running.pid = std::process::id();
        running.process_start = vendetta_protocol_rt::process::process_start(running.pid);
        // Its every earlier conversation deleted while it still runs, and one
        // of a process long gone.
        let mut requests: Vec<_> = (0..200).map(|n| request(running.clone(), n)).collect();
        requests.push(request(entry(), 200));
        let before = vendetta_protocol_rt::process::opens();
        let exited = processes_exited(&requests);
        let opens = vendetta_protocol_rt::process::opens() - before;
        assert!(exited[..200].iter().all(|exited| !exited));
        assert!(exited[200]);
        // Before, each request read its process's `stat` twice: 400 opens.
        eprintln!("201 requests of 2 processes: {opens} /proc opens");
        assert!(opens <= 2, "{opens} opens");
    }

    #[test]
    fn chats_of_a_conversation_no_record_knows_become_exited_entries() {
        let gone = entry();
        let mut running = entry();
        running.pid = std::process::id();
        running.process_start = vendetta_protocol_rt::process::process_start(running.pid);
        let conversation = conversation(&gone);
        let bound = |process: String, thread: &str| BoundTopic {
            process_key: process,
            ..topic(thread, "app", "Owned")
        };
        let chats = vec![
            bound(process(&gone), "a"),
            bound(process(&gone), "b"),
            // A process still running keeps its chat.
            bound(process(&running), "c"),
            // Not a host process key.
            bound("garbage".into(), "d"),
        ];
        let source = |asked: &str| {
            assert_eq!(asked, conversation);
            Ok(chats.clone())
        };
        let found = orphaned_from(&conversation, &source).unwrap();
        assert_eq!(found.len(), 1);
        assert!(found[0].exited && found[0].same_agent(&gone));
        assert_eq!(super::conversation(&found[0]), conversation);
        assert_eq!(super::process(&found[0]), process(&gone));
        // Not a conversation or process key: nothing is asked.
        assert!(orphaned_from("x", &|_| panic!("asked")).unwrap().is_empty());
    }

    /// A person's Master that ended before its first turn: its sandbox knows
    /// nothing of it, and the chats bound to it here are its exited entries,
    /// for the owner's `delete_agent` (#530).
    #[test]
    fn chats_of_a_sandboxs_gone_conversation_become_its_exited_entries() {
        let mut gone = entry();
        gone.pid = std::process::id();
        gone.process_start = vendetta_protocol_rt::process::process_start(gone.pid);
        let wrap = |key: String| vendetta_protocol::sandbox_key("chats", &key).unwrap();
        let conversation = wrap(conversation(&gone));
        let bound = |process: String, thread: &str| BoundTopic {
            process_key: process,
            ..topic(thread, "app", "Owned")
        };
        let chats = vec![
            bound(wrap(process(&gone)), "a"),
            // Another sandbox's process under the same name is not its.
            bound(
                vendetta_protocol::sandbox_key("other", &process(&gone)).unwrap(),
                "b",
            ),
        ];
        let found = orphaned_from(&conversation, &|asked| {
            assert_eq!(asked, conversation);
            Ok(chats.clone())
        })
        .unwrap();
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].sandbox(), Some("chats"));
        assert_eq!(super::conversation(&found[0]), conversation);
        assert_eq!(super::process(&found[0]), wrap(process(&gone)));
    }

    #[test]
    fn chats_of_another_workers_conversation_become_its_exited_entries() {
        // Its process runs there, even one whose pid runs here.
        let mut theirs = entry();
        theirs.pid = std::process::id();
        theirs.process_start = vendetta_protocol_rt::process::process_start(theirs.pid);
        let wrap = |key: String| vendetta_protocol::worker_key("00112233aabbccdd", &key).unwrap();
        let conversation = wrap(conversation(&theirs));
        let bound = |process: String, thread: &str| BoundTopic {
            process_key: process,
            ..topic(thread, "app", "Owned")
        };
        let chats = vec![
            bound(wrap(process(&theirs)), "a"),
            // Another worker's process under the same name is not its.
            bound(
                vendetta_protocol::worker_key("99112233aabbccdd", &process(&theirs)).unwrap(),
                "b",
            ),
        ];
        let source = |asked: &str| {
            assert_eq!(asked, conversation);
            Ok(chats.clone())
        };
        let found = orphaned_from(&conversation, &source).unwrap();
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].exited && found[0].process_exited());
        assert_eq!(found[0].worker(), Some("00112233aabbccdd"));
        assert_eq!(super::conversation(&found[0]), conversation);
        assert_eq!(super::process(&found[0]), wrap(process(&theirs)));
        // Its deletion request carries the wrapped keys the chat was bound by.
        let root = vendetta_layers_testing::tempdir().unwrap();
        let directory = root.path().join("notifications");
        let keyed = |asked: &str, process: &str| {
            Ok(source(asked)?
                .into_iter()
                .filter(|topic| topic.process_key == process)
                .collect())
        };
        let confirmed = topics_from(&found[0], &keyed).unwrap();
        assert_eq!(confirmed.len(), 1);
        let requests = prepare_from(&directory, &[(found[0].clone(), confirmed)], &keyed).unwrap();
        assert_eq!(requests[0].conversation_key, conversation);
        assert!(processes_exited(&requests)[0]);
    }

    #[test]
    fn chats_of_another_workers_sandboxs_conversation_become_its_exited_entries() {
        let theirs = entry();
        let wrap = |key: String| {
            let inside = vendetta_protocol::sandbox_key("shop", &key).unwrap();
            vendetta_protocol::worker_key("00112233aabbccdd", &inside).unwrap()
        };
        let conversation = wrap(conversation(&theirs));
        let bound = |process_key: String, thread: &str| BoundTopic {
            process_key,
            ..topic(thread, "app", "Owned")
        };
        let found = orphaned_from(&conversation, &|asked| {
            assert_eq!(asked, conversation);
            // The second is that worker's own, in no sandbox.
            let outside = vendetta_protocol::worker_key("00112233aabbccdd", &process(&theirs));
            Ok(vec![
                bound(wrap(process(&theirs)), "a"),
                bound(outside.unwrap(), "b"),
            ])
        })
        .unwrap();
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].exited && found[0].process_exited());
        assert_eq!(found[0].worker(), Some("00112233aabbccdd"));
        assert_eq!(found[0].sandbox(), None, "no sandbox of this worker's");
        assert_eq!(super::conversation(&found[0]), conversation);
        assert_eq!(super::process(&found[0]), wrap(process(&theirs)));
    }

    #[test]
    fn changed_binding_rejects_entire_confirmation_before_creating_intent() {
        let root = vendetta_layers_testing::tempdir().unwrap();
        let directory = root.path().join("notifications");
        let entry = entry();
        let confirmed = topics_from(&entry, &binding(&entry, "10")).unwrap();
        assert_eq!(confirmed.len(), 1);
        let moved = binding(&entry, "11");
        assert!(prepare_from(&directory, &[(entry, confirmed)], &moved).is_err());
        assert!(list(&directory).unwrap().is_empty());
    }

    #[test]
    fn a_sandboxes_conversation_is_a_valid_deletion_request_with_its_wrapped_keys() {
        let root = vendetta_layers_testing::tempdir().unwrap();
        let directory = root.path().join("notifications");
        let mut entry = entry();
        entry.server = format!("{}shop", vendetta_protocol::history::SANDBOX_SERVER);
        assert!(process(&entry).starts_with("vendetta:machine:v1/4:shop/"));
        // The plugin is asked with the wrapped keys it bound.
        let source = binding(&entry, "12");
        let confirmed = topics_from(&entry, &source).unwrap();
        assert_eq!(confirmed.len(), 1);
        prepare_from(&directory, &[(entry.clone(), confirmed)], &source).unwrap();
        // A plugin with chats reads it as the authority to delete the sandbox conversation's chat.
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
        let root = vendetta_layers_testing::tempdir().unwrap();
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
        let added = |entries: &[(Entry, Vec<TopicRef>)]| {
            let refused = prepare_from(root.path(), entries, &rebound).unwrap_err();
            assert!(list(root.path()).unwrap().is_empty());
            refused.downcast::<ChatsChanged>().unwrap().added
        };
        assert!(!added(&[(original.clone(), confirmed.clone())]));
        // One bound since is told apart, but never hides one that is gone.
        assert!(added(&[(resumed.clone(), Vec::new())]));
        assert!(!added(&[(resumed, Vec::new()), (original, confirmed)]));
    }

    #[test]
    fn accepted_deletion_survives_chooser_exit_and_uncertain_delivery_is_not_replayable() {
        let root = vendetta_layers_testing::tempdir().unwrap();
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

    /// The receipt stays for good; it says nothing of what ran after it.
    #[test]
    fn a_conversation_that_ran_again_after_its_deletion_is_listed_and_deleted_as_any_other() {
        use crate::agents::history::{Recorded as _, conversation_deleted, refresh};
        vendetta_layers_testing::serve();
        let mut first = entry();
        first.updated_ms = chrono::Utc::now().timestamp_millis();
        let journal = crate::agents::history::directory();
        std::fs::create_dir_all(&journal).unwrap();
        let record = |entry: &Entry| {
            let raw = serde_json::to_vec(&[entry]).unwrap();
            std::fs::write(journal.join(format!("hook-{}.json", entry.pid)), raw).unwrap();
        };
        let listed = || -> Vec<u32> {
            let entries = refresh(&[], &[], 10).into_iter();
            entries.map(|entry| entry.pid).collect()
        };
        let deleted = || conversation_deleted(&first.provider, &first.session_id).unwrap();
        let delete = |entry: &Entry| {
            let requests = prepare(&directory(), &[(entry.clone(), Vec::new())]).unwrap();
            assert!(recover_prepared(&directory(), requests.last().unwrap()).unwrap());
        };
        record(&first);
        assert_eq!(listed(), [first.pid]);
        delete(&first);
        assert!(listed().is_empty() && deleted());
        // A late record of the process that was deleted brings nothing back.
        record(&first);
        assert!(listed().is_empty() && deleted());
        let mut again = first.clone();
        again.pid += 1;
        again.process_start = "200".into();
        again.updated_ms = chrono::Utc::now().timestamp_millis() + 1;
        assert!(again.process_exited());
        record(&again);
        assert_eq!(listed(), [again.pid]);
        assert!(!deleted());
        // Auto-delete takes it for unfinished only while the receipt stands.
        let asked = || crate::agents::auto_delete::requested().unwrap();
        assert_eq!(asked(), [conversation(&first)].into());
        ran_again(&directory(), &again).unwrap();
        assert!(asked().is_empty());
        delete(&again);
        assert!(listed().is_empty() && deleted());
    }

    /// Cut off before it was carried out, as by a crash, and the conversation used
    /// again meanwhile: the owner asked for what was there then.
    #[test]
    fn a_deletion_cut_off_leaves_a_conversation_that_ran_again() {
        use crate::agents::history::recorded;
        vendetta_layers_testing::serve();
        let journal = crate::agents::history::directory();
        std::fs::create_dir_all(&journal).unwrap();
        let first = entry();
        for marked in [false, true] {
            let made = prepare(&directory(), &[(first.clone(), Vec::new())]).unwrap();
            let mut again = first.clone();
            again.process_start = "200".into();
            again.updated_ms = chrono::Utc::now().timestamp_millis() + 1000;
            let path = journal.join("hook-again.json");
            std::fs::write(&path, serde_json::to_vec(&[&again]).unwrap()).unwrap();
            if marked {
                ran_again(&directory(), &again).unwrap();
                std::fs::remove_file(&path).unwrap();
            }
            assert!(!recover_prepared(&directory(), &made[0]).unwrap());
            assert_eq!(recorded(&conversation(&first)).is_empty(), marked);
            let listed = list(&directory()).unwrap();
            let kept = listed.iter().find(|one| one.id == made[0].id).unwrap();
            assert_eq!((kept.state, kept.ran_again), (State::Prepared, marked));
        }
    }

    /// The chat of one that ran again is not deleted for the old request.
    #[test]
    fn a_router_does_not_take_up_a_deletion_whose_conversation_ran_again() {
        vendetta_layers_testing::serve();
        let first = entry();
        let bound = |_: &str, _: &str| Ok(vec![topic("55", "app", "Owned")]);
        let topics = topics_from(&first, &bound).unwrap();
        let plan = [(first.clone(), topics.clone())];
        let made = prepare_from(&directory(), &plan, &bound).unwrap();
        let step = |from, to| transition(&directory(), &made[0].id, from, to);
        step(State::Prepared, State::Ready).unwrap();
        assert_eq!(on_their_way(None).unwrap(), topics);
        let mut again = first;
        again.process_start = "200".into();
        again.updated_ms = chrono::Utc::now().timestamp_millis() + 1000;
        ran_again(&directory(), &again).unwrap();
        assert!(step(State::Ready, State::Uncertain).is_err());
        // Deleted once more, its topic goes with that request, not with this one.
        assert!(on_their_way(None).unwrap().is_empty());
    }

    /// Sets `path`'s times `seconds` back, as a folder last changed then.
    fn age(path: &Path, seconds: i64) {
        use std::os::unix::ffi::OsStrExt;
        let then = chrono::Utc::now().timestamp() - seconds;
        let times = [libc::timespec {
            tv_sec: then,
            tv_nsec: 0,
        }; 2];
        let path = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
        assert_eq!(
            unsafe { libc::utimensat(libc::AT_FDCWD, path.as_ptr(), times.as_ptr(), 0) },
            0
        );
    }

    #[test]
    fn a_kept_listing_is_read_again_once_a_request_is_saved_or_added() {
        vendetta_layers_testing::serve();
        let root = vendetta_layers_testing::tempdir().unwrap();
        let directory = root.path().join("notifications");
        let entry = entry();
        let source = binding(&entry, "10");
        let requests = prepare_from(
            &directory,
            &[(entry.clone(), topics_from(&entry, &source).unwrap())],
            &source,
        )
        .unwrap();
        // Settled: this listing is kept.
        age(&directory.join("lifecycle"), 10);
        assert_eq!(list(&directory).unwrap()[0].state, State::Prepared);
        assert_eq!(list(&directory).unwrap()[0].state, State::Prepared);
        // A save renames a file in: read again at once.
        transition(&directory, &requests[0].id, State::Prepared, State::Ready).unwrap();
        assert_eq!(list(&directory).unwrap()[0].state, State::Ready);
        age(&directory.join("lifecycle"), 10);
        assert_eq!(list(&directory).unwrap()[0].state, State::Ready);
        let mut other = entry.clone();
        other.session_id = "another-conversation".into();
        prepare(&directory, &[(other, Vec::new())]).unwrap();
        assert_eq!(list(&directory).unwrap().len(), 2);
    }

    #[test]
    fn recovery_never_deletes_a_live_process_history() {
        vendetta_layers_testing::serve();
        let root = vendetta_layers_testing::tempdir().unwrap();
        let directory = root.path().join("notifications");
        let mut entry = entry();
        entry.pid = std::process::id();
        entry.process_start = crate::agents::discovery::process_start(entry.pid);
        let requests = prepare(&directory, &[(entry, Vec::new())]).unwrap();
        assert!(!recover_prepared(&directory, &requests[0]).unwrap());
        assert_eq!(list(&directory).unwrap()[0].state, State::Prepared);
        assert!(!root.path().join("history/deleted.json").exists());
    }
}
