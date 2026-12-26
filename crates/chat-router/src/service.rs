//! A chat plugin's service, named after its platform: what the worker asks
//! of it by method name (docs/protocol.md, "Methods the worker asks for"): the app endpoint it
//! runs (`endpoint`), a pairing code for the owner's local client (`pair`), and
//! the chats bound to a conversation (`bound_topics`), read from its own
//! checkpoints, so the core never reads them.

use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    fs::{self, OpenOptions},
    io::Read,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    time::Duration,
};
use vendetta_protocol::services::{
    BOUND_TOPICS, BoundTopic, ENDED_CHATS, ENDPOINT, Endpoint, PAIR,
};
use vendetta_protocol::{Destination, Event, ServiceCall, Topic};
use vendetta_protocol_rt::{Client, Heartbeat, Kept};

use crate::router::topics::fleet_form;

/// The largest checkpoint read; the router keeps its own under this.
const MAX_CHECKPOINT: u64 = 64 * 1024 * 1024;

/// Starts a pairing in the plugin's state directory for the endpoint it runs:
/// `pair`'s answer.
pub type Pair = fn(&Path, &Endpoint) -> Result<Value>;

/// The app's chats, for the owner: `starts` lists the starting ones, failed
/// ones too, `delete_start {topic}` deletes one as the app's Delete does, and
/// `ended_chats` lists the exited ones.
pub type Chats = fn(&str, &Value) -> Result<Value>;

/// `starts`: the app's starting chats, failed ones too.
pub const STARTS: &str = "starts";
/// `delete_start {topic}`: one of them deleted, as the app's Delete does.
pub const DELETE_START: &str = "delete_start";

/// What a plugin that serves the apps adds to its service.
#[derive(Clone)]
pub struct Apps {
    pub endpoint: Endpoint,
    pub pair: Pair,
    pub chats: Chats,
}

/// `endpoint` and `pair` only where the plugin serves the apps; `bound_topics` always.
fn declaration(platform: &str, apps: bool) -> Value {
    // The owner's chooser plans a deletion with them; the worker checks them again.
    let mut methods = vec![
        json!({"name": BOUND_TOPICS, "callers": ["owner"], "deadline_ms": 5000, "max_calls": 4}),
    ];
    if apps {
        methods.insert(
            0,
            json!({"name": ENDPOINT, "callers": ["owner"], "deadline_ms": 2000, "max_calls": 4}),
        );
        // A code pairs a device with the owner's account: only the owner asks.
        methods
            .push(json!({"name": PAIR, "callers": ["owner"], "deadline_ms": 5000, "max_calls": 2}));
        // The owner cleans up a person's chats without their device.
        methods.push(
            json!({"name": STARTS, "callers": ["owner"], "deadline_ms": 5000, "max_calls": 2}),
        );
        methods.push(
            json!({"name": DELETE_START, "callers": ["owner"], "deadline_ms": 10000, "max_calls": 2}),
        );
        // What the chooser lists beside its own history.
        methods.push(
            json!({"name": ENDED_CHATS, "callers": ["owner"], "deadline_ms": 2000,
            "max_calls": 4, "max_result": 4 << 20}),
        );
    }
    json!([{"name": platform, "methods": methods}])
}

/// The service plugin `plugin` declares: its own name, or, for the
/// coordinator's own plugin, the name the worker it is relayed to serves it
/// as (`coordinator-NAME`), so it never meets that worker's plugin of the same
/// name.
pub fn name(plugin: &str) -> String {
    if vendetta_protocol_rt::on_coordinator() {
        format!("coordinator-{plugin}")
    } else {
        plugin.to_owned()
    }
}

/// Declares the service, then answers its calls on a thread of its own until
/// the plugin ends, over each connection it makes. Declared before it returns, so the worker
/// can ask for the endpoint at once.
pub fn start(
    control: &Path,
    platform: &'static str,
    apps: Option<Apps>,
    directory: PathBuf,
) -> Result<()> {
    let service = name(platform);
    // The coordinator's own declares which chats are bound alone: its
    // endpoint and pairing are the coordinator's, never the worker's.
    let apps = apps.filter(|_| service == platform);
    let declared = json!({"services": declaration(&service, apps.is_some())});
    let mut kept = Kept::start(control.to_owned(), platform, move |client| {
        client.subscribe(&[Topic::ServiceCalls])?;
        client.call("set_services", declared.clone())?;
        Ok(())
    })?;
    vendetta_instance::Builder::new()
        .name(format!("{platform}-service"))
        .spawn(move || {
            let heartbeat = Heartbeat::new(format!("{platform} service"), Duration::from_secs(120));
            // The main loop ends a plugin whose worker went.
            while kept.running(&heartbeat).unwrap_or(false) {
                let client = kept.client().clone();
                match client.next_event(Duration::from_secs(1)) {
                    Ok(Some(Event::ServiceCall {
                        call,
                        service: called,
                    })) if called == service => {
                        serve(&client, platform, call, apps.as_ref(), &directory);
                    }
                    Ok(_) => {}
                    Err(_) => std::thread::sleep(Duration::from_millis(100)),
                }
            }
        })?;
    Ok(())
}

/// The address devices use for this worker's app endpoint, where the worker
/// moved it (`app_address`); `None` without a worker or an answer, and then
/// the configured `public_url` is.
pub fn address_in_use(control: &Path, plugin: &str) -> Option<String> {
    let client = Client::connect(control, plugin).ok()?;
    let answer = client
        .call_timeout("app_address", json!({}), Duration::from_secs(3))
        .ok()?;
    client.close();
    answer["url"]
        .as_str()
        .filter(|url| url.starts_with("wss://"))
        .map(str::to_owned)
}

/// Reads one call and answers it, once.
fn serve(client: &Client, platform: &str, call: u64, apps: Option<&Apps>, directory: &Path) {
    let Ok(taken) = client
        .call("service_take", json!({"call": call}))
        .and_then(|taken| Ok(serde_json::from_value::<ServiceCall>(taken)?))
    else {
        // Cancelled before it was read.
        return;
    };
    let answer = answer(platform, &taken.method, &taken.args, apps, directory);
    let reply = match answer {
        Ok(result) => json!({"call": call, "result": result}),
        Err(error) => json!({"call": call, "error": format!("{error:#}")}),
    };
    // A late or lost answer is the caller's to report; never sent again.
    let _ = client.call("service_reply", reply);
}

/// One method's answer.
fn answer(
    platform: &str,
    method: &str,
    args: &Value,
    apps: Option<&Apps>,
    directory: &Path,
) -> Result<Value> {
    match method {
        ENDPOINT => {
            Ok(serde_json::to_value(apps.map(|apps| &apps.endpoint)).unwrap_or(Value::Null))
        }
        PAIR => {
            let apps = apps.context("No method pair")?;
            (apps.pair)(directory, &apps.endpoint)
        }
        STARTS | DELETE_START | ENDED_CHATS => {
            let apps = apps.with_context(|| format!("No method {method}"))?;
            (apps.chats)(method, args)
        }
        BOUND_TOPICS => {
            let key = |name: &str| {
                args[name]
                    .as_str()
                    .filter(|key| !key.is_empty())
                    .with_context(|| format!("bound_topics needs {name}"))
            };
            // Without a process key, every chat of the conversation.
            let process = args["process_key"].as_str().filter(|key| !key.is_empty());
            let topics = bound(
                directory,
                &[platform],
                key("conversation_key")?,
                process,
                args["worker"].as_str(),
            )?;
            Ok(json!({"topics": topics}))
        }
        other => Err(anyhow::anyhow!("No method {other}")),
    }
}

/// What a checkpoint says of its bindings; the rest is the router's.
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
    /// The fleet worker whose keys these are, while they name none.
    #[serde(default)]
    worker: Option<String>,
    destination: Option<Destination>,
    #[serde(default)]
    name: String,
    #[serde(default)]
    deleted: bool,
    /// The operation under way on it: a deletion sent to the platform
    /// (`delete_topic`) has left the chat, though `deleted` is only saved
    /// with the router's next write; it is never sent again either way.
    #[serde(default)]
    pending: Option<PendingKind>,
}

#[derive(Deserialize)]
struct PendingKind {
    kind: String,
}

impl Binding {
    /// Its process in the form `conversation` is asked by, when it is that
    /// conversation's, asked by fleet worker `asking`: one bound while the
    /// coordinator's app was relayed through another worker is held by the
    /// other form of its key.
    fn process_of(&self, conversation: &str, asking: Option<&str>) -> Option<String> {
        if self.conversation_key == conversation {
            return Some(self.process_key.clone());
        }
        let bound = |key: &str| fleet_form(key, self.worker.as_deref().or(asking));
        if bound(&self.conversation_key) != fleet_form(conversation, asking) {
            return None;
        }
        let process = bound(&self.process_key);
        Some(match vendetta_protocol::worker_identity(&process) {
            // Asked by the asking worker's own key.
            Some((_, own)) if vendetta_protocol::worker_identity(conversation).is_none() => {
                own.to_owned()
            }
            _ => process,
        })
    }

    fn gone(&self) -> bool {
        self.deleted
            || self
                .pending
                .as_ref()
                .is_some_and(|pending| pending.kind == "delete_topic")
    }
}

/// Every topic, Discord channel, and app chat bound to this exact
/// conversation and process, or with no `process`, to the conversation under
/// any process, in a stable order. Reads metadata only: never credentials,
/// and never a messaging service.
pub(crate) fn bound(
    directory: &Path,
    platforms: &[&str],
    conversation: &str,
    process: Option<&str>,
    asking: Option<&str>,
) -> Result<Vec<BoundTopic>> {
    let files = match fs::read_dir(directory) {
        Ok(files) => files,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.into()),
    };
    let mut topics = Vec::new();
    for file in files {
        let file = file?;
        let name = file.file_name();
        let name = name.to_string_lossy();
        let Some(platform) = platforms.iter().copied().find(|platform| {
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
            // A resumed conversation with another process is not this one.
            let Some(process_key) = binding
                .process_of(conversation, asking)
                .filter(|bound| process.is_none_or(|process| bound == process))
                .filter(|_| !binding.gone())
            else {
                continue;
            };
            let Some(destination) = binding.destination else {
                continue;
            };
            ensure!(
                destination.thread.is_some(),
                "Refusing a root-chat deletion target"
            );
            let name = binding
                .name
                .split_once(' ')
                .filter(|(symbol, _)| crate::router::is_status_symbol(symbol))
                .map_or(binding.name.as_str(), |(_, body)| body)
                .to_owned();
            topics.push(BoundTopic {
                account: checkpoint.account.clone(),
                owner: checkpoint.owner.clone(),
                destination,
                platform: platform.into(),
                name,
                process_key,
                service: String::new(),
            });
        }
    }
    let key = |topic: &BoundTopic| {
        (
            topic.account.clone(),
            topic.owner.clone(),
            topic.destination.channel.clone(),
            topic.destination.thread.clone(),
        )
    };
    topics.sort_by_key(key);
    topics.dedup_by(|left, right| key(left) == key(right));
    Ok(topics)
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
            && metadata.len() <= MAX_CHECKPOINT,
        "Unsafe messaging checkpoint {}",
        path.display()
    );
    let mut bytes = Vec::new();
    file.take(MAX_CHECKPOINT + 1).read_to_end(&mut bytes)?;
    Ok(serde_json::from_slice(&bytes)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    const ALL: [&str; 3] = ["telegram", "discord", "app"];

    fn write(directory: &Path, name: &str, value: Value) {
        let path = directory.join(name);
        fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    }

    #[test]
    fn bound_topics_are_the_exact_conversations_and_processes() {
        let directory = tempfile::tempdir().unwrap();
        let topic = |conversation: &str, process: &str, thread: &str, name: &str, deleted: bool| {
            json!({"conversation_key": conversation, "process_key": process,
                "destination": {"channel": "200", "thread": thread},
                "name": name, "deleted": deleted})
        };
        write(
            directory.path(),
            "messaging-telegram-100-200.json",
            json!({"platform": "telegram", "account": "100", "owner": "200", "topics": [
                topic("c", "p", "7", "✓ Owned", false),
                topic("c", "other", "8", "Resumed", false),
                topic("c", "p", "9", "Gone", true),
            ]}),
        );
        let mut deleting = topic("c", "p", "b", "Deleting", false);
        // Sent to the app, which emitted `topic_deleted`; `deleted` not saved yet.
        deleting["pending"] = json!({"kind": "delete_topic", "sequence": 0});
        let mut replying = topic("c", "p", "a", "Chat title", false);
        replying["pending"] = json!({"kind": "create"});
        write(
            directory.path(),
            "messaging-app-1-2.json",
            json!({"platform": "app", "account": "1", "owner": "2", "topics": [
                replying, deleting,
            ]}),
        );
        // Not a checkpoint of a platform that binds chats.
        write(directory.path(), "messaging-other-1-2.json", json!({}));
        let found = bound(directory.path(), &ALL, "c", Some("p"), None).unwrap();
        assert_eq!(
            found
                .iter()
                .map(|topic| (topic.platform.as_str(), topic.name.as_str()))
                .collect::<Vec<_>>(),
            [("app", "Chat title"), ("telegram", "Owned")]
        );
        assert_eq!(found[1].destination.thread.as_deref(), Some("7"));
        assert_eq!(found[1].process_key, "p");
        // Without a process: the conversation's chats under any process.
        let any = bound(directory.path(), &ALL, "c", None, None).unwrap();
        assert_eq!(
            any.iter()
                .map(|topic| (topic.name.as_str(), topic.process_key.as_str()))
                .collect::<Vec<_>>(),
            [("Chat title", "p"), ("Owned", "p"), ("Resumed", "other")]
        );
        assert!(
            bound(directory.path(), &ALL, "x", Some("p"), None)
                .unwrap()
                .is_empty()
        );
        assert!(
            bound(
                &directory.path().join("missing"),
                &ALL,
                "c",
                Some("p"),
                None
            )
            .unwrap()
            .is_empty()
        );
    }

    /// Whichever form of its key a chat was bound by, and whichever it is asked by.
    #[test]
    fn a_chat_is_found_by_either_form_of_its_conversations_key() {
        const A: &str = "00112233aabbccdd";
        const B: &str = "ffeeddccbbaa9988";
        let directory = tempfile::tempdir().unwrap();
        let conversation = vendetta_protocol::serialized_key("conversation", &["omp", "s"]);
        let process = vendetta_protocol::serialized_key("process", &["boot", "omp", "7", "1"]);
        let on_b = |key: &str| vendetta_protocol::worker_key(B, key).unwrap();
        let topic = |conversation: &str, process: &str, worker: Option<&str>, thread: &str| {
            json!({"conversation_key": conversation, "process_key": process, "worker": worker,
                "destination": {"channel": "2", "thread": thread}, "name": thread})
        };
        write(
            directory.path(),
            "messaging-app-1-2.json",
            json!({"platform": "app", "account": "1", "owner": "2", "topics": [
                topic(&conversation, &process, Some(B), "plain on B"),
                topic(&conversation, &process, None, "plain"),
                topic(&on_b(&conversation), &on_b(&process), None, "wrapped"),
            ]}),
        );
        let found = |conversation: &str, process: Option<&str>, asking: Option<&str>| {
            let found = bound(directory.path(), &ALL, conversation, process, asking).unwrap();
            found
                .into_iter()
                .map(|topic| (topic.name, topic.process_key))
                .collect::<Vec<_>>()
        };
        let all = |names: &[&str], process: &str| {
            let named = |name: &&str| (name.to_string(), process.to_owned());
            names.iter().map(named).collect::<Vec<_>>()
        };
        let own = process.clone();
        // B asks of its own: all three, their process as it names it.
        for process in [None, Some(process.as_str())] {
            assert_eq!(
                found(&conversation, process, Some(B)),
                all(&["plain", "plain on B", "wrapped"], &own)
            );
        }
        // A asks of B's: the one bound as nobody's is A's own.
        for process in [None, Some(on_b(&process))] {
            assert_eq!(
                found(&on_b(&conversation), process.as_deref(), Some(A)),
                all(&["plain on B", "wrapped"], &on_b(&own))
            );
        }
        // Outside any fleet, by the exact key.
        assert_eq!(
            found(&conversation, None, None),
            all(&["plain", "plain on B"], &own)
        );
    }

    #[test]
    fn a_root_chat_or_shared_checkpoint_is_refused() {
        let directory = tempfile::tempdir().unwrap();
        write(
            directory.path(),
            "messaging-discord-1-2.json",
            json!({"platform": "discord", "account": "1", "owner": "2", "topics": [
                {"conversation_key": "c", "process_key": "p",
                 "destination": {"channel": "200", "thread": null}, "name": "x"}]}),
        );
        assert!(bound(directory.path(), &ALL, "c", Some("p"), None).is_err());
        let path = directory.path().join("messaging-discord-1-2.json");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(bound(directory.path(), &ALL, "c", Some("p"), None).is_err());
    }

    fn paired(directory: &Path, endpoint: &Endpoint) -> Result<Value> {
        Ok(json!({"code": "ABC", "directory": directory, "listen": endpoint.listen}))
    }

    #[test]
    fn pair_is_owner_only_and_answered_by_the_plugin_that_serves_the_apps() {
        let declared = declaration("app", true);
        let pair = declared[0]["methods"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["name"] == PAIR)
            .unwrap();
        assert_eq!(pair["callers"], json!(["owner"]));
        let none = declaration("telegram", false);
        assert!(
            none[0]["methods"]
                .as_array()
                .unwrap()
                .iter()
                .all(|m| m["name"] != PAIR && m["name"] != ENDPOINT)
        );
        let directory = tempfile::tempdir().unwrap();
        let apps = Apps {
            endpoint: Endpoint {
                listen: "127.0.0.1:8790".into(),
                public_url: "wss://host.example/v1".into(),
            },
            pair: paired,
            chats: |method, args| Ok(json!({"method": method, "args": args})),
        };
        let paired = answer("app", PAIR, &json!({}), Some(&apps), directory.path()).unwrap();
        assert_eq!(
            paired,
            json!({"code": "ABC", "directory": directory.path(), "listen": "127.0.0.1:8790"})
        );
        assert!(answer_err("telegram", PAIR, directory.path()).contains("No method pair"));
        // The owner's starts, their deletion, and ended chats, the app's alone.
        let methods = declaration("app", true)[0]["methods"].clone();
        for name in [STARTS, DELETE_START, ENDED_CHATS] {
            let method = methods
                .as_array()
                .unwrap()
                .iter()
                .find(|m| m["name"] == name)
                .unwrap();
            assert_eq!(method["callers"], json!(["owner"]));
        }
        let args = json!({"topic": "t1"});
        assert_eq!(
            answer("app", DELETE_START, &args, Some(&apps), directory.path()).unwrap(),
            json!({"method": DELETE_START, "args": args})
        );
        assert!(answer_err("telegram", STARTS, directory.path()).contains("No method starts"));
        assert_eq!(
            answer("app", ENDPOINT, &json!({}), Some(&apps), directory.path()).unwrap()["public_url"],
            "wss://host.example/v1"
        );
    }

    fn answer_err(platform: &str, method: &str, directory: &Path) -> String {
        format!(
            "{:#}",
            answer(platform, method, &json!({}), None, directory).unwrap_err()
        )
    }
}
