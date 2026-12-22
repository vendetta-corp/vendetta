//! The worker's answers as the app's wire shapes: chat bindings, history,
//! the overview's agents and projects, and references to chats.
use super::*;

pub(super) struct CachedBindings {
    pub(super) topics: std::collections::HashMap<String, Value>,
    pub(super) chats: std::collections::HashMap<String, String>,
    /// The conversations whose chats were deleted.
    deleted: Vec<String>,
}

/// The app router's bound topics and conversation-to-chat map, read again
/// only when a state file changed.
pub(super) fn cached_bindings(shared: &Shared) -> Arc<CachedBindings> {
    let stamp = state_stamp(shared);
    let mut cached = shared
        .bindings
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some((read, bindings)) = cached.as_ref()
        && *read == stamp
    {
        return Arc::clone(bindings);
    }
    let (topics, deleted) = read_bindings(shared);
    let chats = topics
        .iter()
        .filter_map(|(thread, topic)| {
            Some((
                topic["conversation_key"].as_str()?.to_owned(),
                thread.clone(),
            ))
        })
        .collect();
    let built = Arc::new(CachedBindings {
        topics,
        chats,
        deleted,
    });
    *cached = Some((stamp, Arc::clone(&built)));
    built
}

/// The app router's bound topics: each conversation's provider and key by
/// chat ID. Read again only when a state file changed.
pub(super) fn bindings(shared: &Shared) -> std::collections::HashMap<String, Value> {
    cached_bindings(shared).topics.clone()
}

/// The app routers' bound topics by chat, and the conversations of deleted ones.
fn read_bindings(shared: &Shared) -> (std::collections::HashMap<String, Value>, Vec<String>) {
    const MAX_STATE_BYTES: u64 = 16 * 1024 * 1024;
    let mut chats = std::collections::HashMap::new();
    let mut deleted = Vec::new();
    let entries = std::fs::read_dir(&shared.directory)
        .into_iter()
        .flatten()
        .flatten();
    for entry in entries {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !(name.starts_with("messaging-app-") && name.ends_with(".json"))
            || entry
                .metadata()
                .map_or(true, |meta| meta.len() > MAX_STATE_BYTES)
        {
            continue;
        }
        let Ok(state) = std::fs::read(entry.path())
            .map_err(anyhow::Error::from)
            .and_then(|bytes| Ok(serde_json::from_slice::<Value>(&bytes)?))
        else {
            continue;
        };
        for topic in state["topics"].as_array().into_iter().flatten() {
            if topic["superseded"] == true {
                continue;
            }
            if topic["deleted"] == true {
                deleted.extend(topic["conversation_key"].as_str().map(str::to_owned));
                continue;
            }
            if let Some(thread) = topic["destination"]["thread"].as_str() {
                chats.insert(thread.to_owned(), topic.clone());
            }
        }
    }
    (chats, deleted)
}

/// The chat a conversation link's `hash` opens, else why it opens none. A
/// conversation is said to be deleted only when its chat here was; one this
/// Vendetta does not list, another person's private one included, only
/// cannot be found.
pub(super) fn linked_chat(shared: &Shared, hash: &str) -> Result<wire::LinkedChat> {
    let cached = cached_bindings(shared);
    let names = |key: &str| shared.hub.lock().names(key, hash);
    let bound = shared.hub.lock().linked_chat(hash, None).cloned();
    // Until the router first reports its chats, as after a restart, its file names them.
    let topic = bound.or_else(|| {
        let mut named: Vec<(&String, &str)> = cached
            .chats
            .iter()
            .filter(|(key, _)| names(key))
            .map(|(key, chat)| (chat, key.as_str()))
            .collect();
        named.sort_unstable();
        shared.hub.lock().opened(named, None).cloned()
    });
    if topic.is_some() {
        return Ok(wire::LinkedChat {
            topic,
            reason: None,
        });
    }
    let history =
        client(shared)?.call_timeout("list_history", json!({"limit": 2000}), CALL_TIMEOUT)?;
    let listed = history["entries"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|entry| entry["conversation_key"].as_str())
        .any(names);
    let reason = if listed {
        "That conversation has no chat in the app"
    } else if cached.deleted.iter().any(|key| names(key)) {
        "That conversation was deleted"
    } else {
        "Vendetta can't find that conversation"
    };
    Ok(wire::LinkedChat {
        topic: None,
        reason: Some(reason.to_owned()),
    })
}

/// Adds `topic` to each item whose conversation has a chat in the app, from the
/// app router's own bindings, so a schedule run or history entry opens its chat.
pub(super) fn link_chats(shared: &Shared, items: &mut Value, key: impl Fn(&Value) -> &Value) {
    link_chats_of(shared, &chats(shared), items, key);
}

/// Each app chat by the conversation it is bound to, from the app routers'
/// state files: read once for every list a reply links.
pub(super) fn chats(shared: &Shared) -> std::collections::HashMap<String, String> {
    cached_bindings(shared).chats.clone()
}

/// [`link_chats`] with the chats already read.
pub(super) fn link_chats_of(
    shared: &Shared,
    chats: &std::collections::HashMap<String, String>,
    items: &mut Value,
    key: impl Fn(&Value) -> &Value,
) {
    let hub = shared.hub.lock();
    for item in items.as_array_mut().into_iter().flatten() {
        let chat = key(item)
            .as_str()
            .and_then(|key| chats.get(key))
            .filter(|thread| hub.topic(thread).is_some())
            .cloned();
        if let Some(chat) = chat {
            item["topic"] = json!(chat);
        }
    }
}

/// The message as sent: the owner's text, then a references block telling the
/// agent how to find each agent chat or hub task the text names with `@`, and
/// which of the message's own photos each `@Photo N` is.
/// Mentions are `{kind: "agent", id: chat}`, `{kind: "task", id}`, or
/// `{kind: "photo", id: "N"}`: the Nth of `attachments`, from 1, which the
/// agent gets as album member N when there are several.
pub(super) fn with_references(
    shared: &Shared,
    text: &str,
    mentions: &[wire::Mention],
    attachments: &[AttachmentKind],
) -> Result<String> {
    if mentions.is_empty() {
        return Ok(text.to_owned());
    }
    ensure!(mentions.len() <= 32, "Too many mentions");
    let chats = bindings(shared);
    let tasks = if mentions
        .iter()
        .any(|mention| mention.kind.as_deref() == Some("task"))
    {
        tasks(shared).tasks.unwrap_or_default()
    } else {
        Vec::new()
    };
    let mut lines: Vec<String> = Vec::new();
    for mention in mentions {
        let id = mention.id.as_deref().context("Invalid mention")?;
        let (name, reference) = match mention.kind.as_deref() {
            Some("agent") => {
                let hub = shared.hub.lock();
                let meta = hub.topic(id).context("A mentioned chat no longer exists")?;
                let topic = hub.wire_topic(meta);
                let project = meta
                    .group
                    .as_deref()
                    .and_then(|group| hub.group_label(group));
                let binding = chats.get(id);
                let field = |key: &str| {
                    binding
                        .and_then(|binding| binding[key].as_str())
                        .filter(|value| !value.is_empty())
                };
                let mut reference = String::from("Vendetta agent");
                if let Some(project) = project.filter(|project| !project.is_empty()) {
                    let project = project.as_ref();
                    reference.push_str(&format!(" in project {project}"));
                }
                if let Some(provider) = field("provider") {
                    reference.push_str(&format!(" ({provider})"));
                }
                if let Some(key) = field("conversation_key") {
                    // Its chat's own name, which its session's copies don't share.
                    if let Some(name) = hub.topic_fleet_key(id) {
                        let link = vendetta_protocol::reference::link(&name, None);
                        reference.push_str(&format!(", link {link}"));
                    }
                    reference.push_str(&format!(", conversation_key {key}"));
                }
                (topic.title, reference)
            }
            Some("task") => {
                let task = tasks
                    .iter()
                    .find(|task| task.get("id").and_then(Value::as_str) == Some(id))
                    .context("A mentioned task is unavailable")?;
                let mut reference = format!("personal hub task {id}");
                let projects: Vec<&str> = task
                    .get("project_ids")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .collect();
                if !projects.is_empty() {
                    reference.push_str(&format!(" in project {}", projects.join(", ")));
                }
                (
                    task.get("title")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                    reference,
                )
            }
            Some("photo") => {
                let number: usize = id.parse().context("Invalid mention")?;
                ensure!(
                    number >= 1 && attachments.get(number - 1) == Some(&AttachmentKind::Photo),
                    "A mentioned photo is not attached"
                );
                (
                    vendetta_kit::mentions::photo_name(number as u32),
                    vendetta_kit::mentions::photo_reference(number as u32, attachments.len()),
                )
            }
            _ => bail!("Invalid mention"),
        };
        let line = format!("- @{name}: {reference}");
        if !name.is_empty() && names(text, &name) && !lines.contains(&line) {
            lines.push(line);
        }
    }
    Ok(if lines.is_empty() {
        text.to_owned()
    } else {
        format!("{text}\n\nVendetta references:\n{}", lines.join("\n"))
    })
}

/// Whether the text names `@name` whole: `@Photo 1` is not in `@Photo 10`.
pub(super) fn names(text: &str, name: &str) -> bool {
    let word = format!("@{name}");
    text.match_indices(&word).any(|(at, _)| {
        !(word.ends_with(|c: char| c.is_ascii_digit())
            && text[at + word.len()..].starts_with(|c: char| c.is_ascii_digit()))
    })
}

/// History as the app lists it: clean titles, live agents first (running
/// ones, and managers whose team works, before the rest), then by recent
/// activity. Links bound chats and resolves avatars in a single pass.
pub(super) fn history_entries_for(shared: &Shared, entries: &Value) -> Vec<wire::HistoryEntry> {
    let cached = cached_bindings(shared);
    let hub = shared.hub.lock();
    history_entries_with(entries, |entry| {
        let topic = entry["conversation_key"]
            .as_str()
            .and_then(|key| cached.chats.get(key))
            .filter(|thread| hub.topic(thread).is_some())
            .cloned()
            .or_else(|| entry["topic"].as_str().map(str::to_owned));
        let avatar = hub.history_avatar(topic.as_deref(), entry["picture"].as_str());
        (topic, avatar)
    })
}

/// History as the app lists it: clean titles, live agents first (running
/// ones, and managers whose team works, before the rest), then by recent
/// activity.
pub(super) fn history_entries(entries: &Value) -> Vec<wire::HistoryEntry> {
    history_entries_with(entries, |entry| {
        (
            entry["topic"].as_str().map(str::to_owned),
            serde_json::from_value(entry["avatar"].clone()).ok(),
        )
    })
}

fn history_entries_with(
    entries: &Value,
    resolve: impl Fn(&Value) -> (Option<String>, Option<wire::Avatar>),
) -> Vec<wire::HistoryEntry> {
    let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    let mut entries: Vec<wire::HistoryEntry> = entries
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let id = entry["id"].as_str()?.to_owned();
            let provider = text(&entry["provider"]);
            let (topic, avatar) = resolve(entry);
            Some(wire::HistoryEntry {
                id,
                title: display_title(&entry["title"], &provider),
                project: entry["project"]
                    .as_str()
                    .filter(|project| !project.is_empty())
                    .or(entry["tmux_session"].as_str())
                    .unwrap_or_default()
                    .to_owned(),
                provider,
                state: match (entry["exited"].as_bool(), entry["state"].as_str()) {
                    (Some(true), _) => wire::TopicState::Exited,
                    (_, Some("running")) => wire::TopicState::Running,
                    (_, Some("idle")) if entry["team_working"] == true => {
                        wire::TopicState::TeamWorking
                    }
                    (_, Some("idle")) => wire::TopicState::Idle,
                    (_, Some("input"))
                        if !vendetta_protocol::history::asks(
                            entry["question_pending"] == true,
                            entry["detail"].as_str().unwrap_or_default(),
                        ) =>
                    {
                        wire::TopicState::Idle
                    }
                    (_, Some("input")) => wire::TopicState::Question,
                    (_, Some("approval")) => wire::TopicState::Approval,
                    _ if entry["starting"] == true => wire::TopicState::Starting,
                    _ => wire::TopicState::Unknown,
                },
                updated_ms: entry["updated_ms"].as_i64().unwrap_or_default(),
                topic,
                conversation_key: text(&entry["conversation_key"]),
                muted: entry["muted"] == true,
                kept: entry["kept"].as_bool().unwrap_or(false),
                ephemeral: entry["ephemeral"] == true,
                deletes_ms: entry["deletes_ms"].as_i64(),
                sandbox: crate::app_wire::sandbox_from_entry(entry),
                declared: crate::app_wire::declared_from_entry(entry),
                shared: None,
                avatar,
            })
        })
        .collect();
    entries.sort_by_key(|entry| {
        let exited = entry.state == wire::TopicState::Exited;
        let idle = !matches!(
            entry.state,
            wire::TopicState::Running | wire::TopicState::TeamWorking
        );
        (exited, !exited && idle, std::cmp::Reverse(entry.updated_ms))
    });
    entries
}

/// A clean title, or the provider's name when the agent has none.
pub(super) fn display_title(title: &Value, provider: &str) -> String {
    let title = wire::clean_title(title.as_str().unwrap_or_default(), None);
    if !title.is_empty() {
        return title;
    }
    let mut chars = provider.chars();
    chars.next().map_or_else(
        || "Agent".into(),
        |first| first.to_uppercase().chain(chars).collect(),
    )
}

/// An agent's state as the app names it.
pub(super) fn app_state(state: &Value) -> wire::TopicState {
    match state.as_str().unwrap_or_default() {
        "running" => wire::TopicState::Running,
        "idle" => wire::TopicState::Idle,
        "team_working" => wire::TopicState::TeamWorking,
        "question" => wire::TopicState::Question,
        "approval" => wire::TopicState::Approval,
        "exited" => wire::TopicState::Exited,
        "starting" => wire::TopicState::Starting,
        _ => wire::TopicState::Unknown,
    }
}

/// An agent's newest messages, as the overview sends them.
pub(super) fn peek(value: &Value) -> Vec<wire::OverviewMessage> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .map(|message| wire::OverviewMessage {
            owner: message["owner"] == true,
            response: message["response"] == true,
            text: message["text"].as_str().unwrap_or_default().to_owned(),
            ts_ms: message["ts_ms"].as_i64().unwrap_or_default(),
        })
        .collect()
}

/// One of the worker's overview agents as the app shows it: a clean title,
/// its app state, and the chat `link_chats` found, if any.
pub(crate) fn overview_agent(agent: &Value) -> wire::OverviewAgent {
    let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    let provider = text(&agent["provider"]);
    wire::OverviewAgent {
        id: text(&agent["id"]),
        title: display_title(&agent["title"], &provider),
        project: text(&agent["project"]),
        provider,
        state: app_state(&agent["state"]),
        detail: text(&agent["detail"]),
        updated_ms: agent["updated_ms"].as_i64().unwrap_or_default(),
        topic: agent["topic"].as_str().map(str::to_owned),
        conversation_key: text(&agent["conversation_key"]),
        kept: agent["kept"].as_bool().unwrap_or_default(),
        ephemeral: agent["ephemeral"] == true,
        deletes_ms: agent["deletes_ms"].as_i64(),
        sandbox: crate::app_wire::sandbox_from_entry(agent),
        declared: crate::app_wire::declared_from_entry(agent),
        shared: None,
        peek: peek(&agent["peek"]),
        todo: None,
        schedule: agent["schedule"].as_str().map(str::to_owned),
        muted: agent["muted"].as_bool().filter(|muted| *muted),
        last_reply_ms: agent["last_reply_ms"].as_i64(),
    }
}

/// The colours the worker keeps, as the app takes them: each a project and
/// one of the 12 colours, with its person for a shared project.
pub(super) fn project_colors(value: &Value) -> wire::ProjectColors {
    wire::ProjectColors {
        colors: value["colors"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|entry| {
                Some(wire::ProjectColor {
                    project: entry["project"].as_str()?.to_owned(),
                    person: entry["person"].as_str().map(str::to_owned),
                    color: u32::try_from(entry["color"].as_u64()?)
                        .ok()
                        .filter(|color| *color < 12)?,
                })
            })
            .collect(),
    }
}

/// The projects a new agent can start in, from `list_projects`: each record
/// with its places, `default_place` first, and a place's refusal split into
/// its code and the words for people. Entries the app cannot read are left out.
pub(super) fn projects(listed: &Value) -> wire::ProjectChoices {
    let listed: vendetta_protocol::rpc::projects::Projects =
        serde_json::from_value(listed.clone()).unwrap_or_default();
    let projects = listed
        .projects
        .into_iter()
        .map(|project| {
            let record = project.record;
            let mut places: Vec<wire::ProjectPlace> =
                project.places.into_iter().map(project_place).collect();
            // A stable sort: the default first, the rest in the worker's order.
            places.sort_by_key(|place| place.place != record.default_place);
            wire::ProjectChoice {
                id: record.id,
                name: record.name,
                color: record.color.min(11),
                default_place: record.default_place,
                chats: record.chats,
                agents: project.agents,
                places,
                checkouts: record
                    .checkouts
                    .into_iter()
                    .map(|checkout| wire::ProjectCheckout {
                        name: crate::app_wire::folder_name(&checkout.path),
                        gone: checkout.state
                            == vendetta_protocol::rpc::projects::CheckoutState::Gone,
                        place: checkout.place,
                        path: checkout.path,
                    })
                    .collect(),
            }
        })
        .collect();
    wire::ProjectChoices { projects }
}

/// On the coordinator's own app, every place by its worker: the relayed
/// worker's `host` is its name and its sandboxes `WORKER/SANDBOX`, as another
/// worker's are already named. A create names a place so, and every worker
/// takes its own name for its own places, so names hold when the relay moves.
pub(super) fn name_places(projects: &mut wire::ProjectChoices, own: &str, workers: &[String]) {
    let name = |place: &mut String| {
        if place == "host" {
            *place = own.to_owned();
        } else if !place.contains('/') && !workers.iter().any(|worker| worker == place) {
            *place = format!("{own}/{place}");
        }
    };
    for project in &mut projects.projects {
        name(&mut project.default_place);
        for place in &mut project.places {
            name(&mut place.place);
            // Its own sandboxes are on it, by its name, as another worker's are.
            if place.kind == Some(wire::PlaceKind::Sandbox) && place.on.is_none() {
                place.on = Some(own.to_owned());
            }
        }
    }
}

fn project_place(place: vendetta_protocol::rpc::projects::PlaceChoice) -> wire::ProjectPlace {
    let (refused, reason) = match place.reason.as_deref() {
        Some(reason) => {
            let (code, words) = reason.split_once(':').unwrap_or((reason, ""));
            let refused = serde_json::from_value::<wire::ProjectRefusal>(json!(code.trim())).ok();
            let words = if refused.is_some() {
                words.trim()
            } else {
                reason.trim()
            };
            let words = if words.is_empty() {
                refused.map(refusal_words).unwrap_or_default()
            } else {
                words
            };
            (
                refused,
                Some(words.to_owned()).filter(|words| !words.is_empty()),
            )
        }
        None => (None, None),
    };
    wire::ProjectPlace {
        kind: Some(match place.kind {
            vendetta_protocol::rpc::projects::PlaceKind::Host => wire::PlaceKind::Host,
            vendetta_protocol::rpc::projects::PlaceKind::Sandbox => wire::PlaceKind::Sandbox,
        }),
        on: Some(place.on).filter(|on| !on.is_empty()),
        host: place.host,
        beside_hosts: (!place.hosts.is_empty()).then_some(true),
        place: place.place,
        os: place.os,
        tags: place.tags,
        checkout: place.checkout,
        clonable: place.clonable,
        refused,
        reason,
    }
}

/// A refusal in the owner's words, for a worker that gave only its code.
pub(super) fn refusal_words(refusal: wire::ProjectRefusal) -> &'static str {
    match refusal {
        wire::ProjectRefusal::ProjectUnknown => "This project is no longer known.",
        wire::ProjectRefusal::PlaceUnknown => "This place is no longer known.",
        wire::ProjectRefusal::ProjectNoCheckout => {
            "It has no checkout there, and its repository cannot be cloned there."
        }
        wire::ProjectRefusal::ProjectUnreachable => "Its repository does not answer from there.",
        wire::ProjectRefusal::WorkerUnreachable => "That host does not answer now.",
    }
}
