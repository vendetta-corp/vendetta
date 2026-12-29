//! Plugin UI on the app transport (docs/dev/plugin-ui.md): the worker's
//! contributions as the `ui` frame, plugin pages to the connections that
//! open them, as a page and then patches, and actions back to the plugin.
//! Messaging keeps each open page once, as the worker's text, and a hash of
//! each node as devices were sent it, made the app's (`agent` nodes' clean
//! title, app state, chat, todo), so devices get a patch when a chat changes
//! too: the nodes that follow a chat are made again on every pass, any other
//! only when the worker changes it.
// Unit tests run no watcher: their stand-in workers record every call.
#![cfg_attr(test, allow(dead_code))]

use super::{
    CALL_TIMEOUT, Lane, Shared, cached_bindings, chat_conversation, client, overview_agent,
    put_away, resubscribe, spawn_in, spawn_reply,
};
use crate::app_wire as wire;
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, atomic::Ordering},
    thread,
    time::{Duration, Instant},
};
use vendetta_kit::ui::{Page, Patch};

/// How often open pages are made the app's again, for chats that changed.
const RELINK: Duration = Duration::from_secs(2);
/// A page read for a device waits at most this long.
const READ_TIMEOUT: Duration = Duration::from_secs(10);
const WATCH: Duration = Duration::from_secs(120);

type PageId = (String, String);

/// A page as the worker has it, once, each node as its JSON text, and only a
/// hash of each node as devices were last sent it. Value trees take ~640
/// bytes for every JSON object; a busy owner's open pages are thousands.
struct Held {
    /// The worker's revision these nodes are of.
    rev: u64,
    title: String,
    root: String,
    nodes: std::collections::BTreeMap<Box<str>, Box<str>>,
    /// The revision devices hold, messaging's own.
    shown_rev: u64,
    /// Each node as devices were last sent it, by hash of its text.
    shown: std::collections::BTreeMap<Box<str>, u64>,
    /// The nodes whose shown form follows the chats (`chat_key`, `agent`, `awake`):
    /// made again on every pass; any other only when the worker's changes.
    chatty: std::collections::BTreeSet<Box<str>>,
}

impl Held {
    fn of(page: &Page) -> Self {
        let mut held = Self {
            rev: page.rev,
            title: page.title.clone(),
            root: page.root.clone(),
            nodes: Default::default(),
            shown_rev: 0,
            shown: Default::default(),
            chatty: Default::default(),
        };
        for (key, node) in &page.nodes {
            held.set(key, node);
        }
        held
    }

    fn set(&mut self, key: &str, node: &Value) {
        if follows_chats(node) {
            self.chatty.insert(key.into());
        } else {
            self.chatty.remove(key);
        }
        self.nodes.insert(key.into(), text_of(node));
    }

    fn remove(&mut self, key: &str) {
        self.nodes.remove(key);
        self.chatty.remove(key);
    }
}

/// Whether a node's shown form depends on the chats, not on it alone.
fn follows_chats(node: &Value) -> bool {
    node.get("chat_key").is_some()
        || (node["kind"] == "agent" && node["agent"].is_object())
        || put_away::counts(node)
}

fn text_of(node: &Value) -> Box<str> {
    serde_json::to_string(node)
        .unwrap_or_default()
        .into_boxed_str()
}

fn hash_of(text: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

#[derive(Default)]
pub(crate) struct Ui {
    /// The `ui` frame devices hold.
    frame: Value,
    /// The contributions it is of, as the worker lists them.
    listed: Value,
    pages: HashMap<PageId, Held>,
    open: HashMap<u64, HashSet<PageId>>,
    /// Pages a device is opening: kept, though no one has them open yet.
    opening: HashMap<PageId, usize>,
    /// Messaging's own revisions, for every page.
    rev: u64,
}

impl Ui {
    fn next(&mut self) -> u64 {
        self.rev += 1;
        self.rev
    }

    fn viewers(&self, id: &PageId) -> Vec<u64> {
        self.open
            .iter()
            .filter(|(_, pages)| pages.contains(id))
            .map(|(connection, _)| *connection)
            .collect()
    }
}

/// The `ui` frame a connection gets after its snapshot or welcome.
pub(crate) fn frame(shared: &Shared) -> Value {
    let ui = shared.ui.lock().unwrap_or_else(|p| p.into_inner());
    if ui.frame.is_null() {
        json!({"type": "ui", "version": vendetta_kit::ui::VERSION, "contributions": []})
    } else {
        ui.frame.clone()
    }
}

/// A connection ended: its pages close.
pub(crate) fn forget(shared: &Shared, connection: u64) {
    shared
        .ui
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .open
        .remove(&connection);
}

/// Nodes made the app's in place: their chats' topics, and agents as the
/// app shows them.
fn show_nodes(shared: &Shared, nodes: &mut [(Box<str>, Value)]) {
    let saved = cached_bindings(shared);
    let chats = &saved.chats;
    let hub = shared.hub.lock();
    if nodes.iter().any(|(_, node)| put_away::counts(node)) {
        let away = hub.chats_put_away(chats, crate::app_devices::now_ms());
        let mut held: Vec<(&str, &mut Value)> =
            nodes.iter_mut().map(|(key, node)| (&**key, node)).collect();
        put_away::apply(&mut held, &away);
    }
    for (_, node) in nodes {
        // A node naming a conversation's chat (`chat_key`) gets its topic.
        if let Some(key) = node["chat_key"].as_str() {
            let topic = chats
                .get(key)
                .filter(|thread| hub.topic(thread).is_some())
                .cloned();
            open_chat(node, topic.as_deref());
            node["chat"] = json!(topic);
        } else {
            // Only messaging names a page's chat, from the node's own `chat_key`.
            unnamed(node);
        }
        if node["kind"] != "agent" || !node["agent"].is_object() {
            continue;
        }
        let mut agent = overview_agent(&node["agent"]);
        agent.topic = chats
            .get(&agent.conversation_key)
            .filter(|thread| hub.topic(thread).is_some())
            .cloned();
        if agent.state != crate::app_wire::TopicState::Exited {
            agent.todo = agent.topic.as_deref().and_then(|topic| hub.todo(topic));
        }
        node["agent"] = json!(agent);
    }
}

/// A node naming its chat: its own and its actions' `{navigate: {chat: {}}}`
/// open that chat, and are left out while it has none here.
fn open_chat(node: &mut Value, topic: Option<&str>) {
    /// Whether `on` opens a chat it does not name, filling it in. A `page_view`
    /// gets the chat as `topic`, the page's chat when the page was never sent in
    /// one (an app in use), and opens without one while it has none.
    fn fill(on: &mut Value, topic: Option<&str>) -> bool {
        if let Some(view) = on
            .pointer_mut("/navigate/page_view")
            .and_then(Value::as_object_mut)
        {
            match topic {
                Some(topic) => drop(view.insert("topic".into(), json!(topic))),
                None => drop(view.remove("topic")),
            }
            return true;
        }
        let Some(chat) = on.pointer_mut("/navigate/chat") else {
            return true;
        };
        if !chat.is_object() || chat.get("topic").is_some() {
            return true;
        }
        match topic {
            Some(topic) => {
                *chat = json!({"topic": topic});
                true
            }
            None => false,
        }
    }
    if let Some(on) = node.get_mut("on")
        && !fill(on, topic)
        && let Some(node) = node.as_object_mut()
    {
        node.remove("on");
    }
    if let Some(actions) = node.get_mut("actions").and_then(Value::as_array_mut) {
        actions.retain_mut(|action| action.get_mut("on").is_none_or(|on| fill(on, topic)));
    }
}

/// A node without `chat_key`: its `page_view`s, its own `on`'s and its actions',
/// lose any `topic` the plugin wrote.
fn unnamed(node: &mut Value) {
    let strip = |on: &mut Value| {
        if let Some(view) = on
            .pointer_mut("/navigate/page_view")
            .and_then(Value::as_object_mut)
        {
            view.remove("topic");
        }
    };
    if let Some(on) = node.get_mut("on") {
        strip(on);
    }
    for action in node
        .get_mut("actions")
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
    {
        if let Some(on) = action.get_mut("on") {
            strip(on);
        }
    }
}

/// What a device typed into an `ask`'s fields: up to 4 `{ID: text}`, each a
/// lowercase word and one line of at most 2,000 characters, or, for a field
/// the ask declares `multiline`, at most 16,384 with its newlines.
fn typed_fields(
    fields: Option<&BTreeMap<String, String>>,
    multiline: &HashSet<String>,
) -> Result<Option<Value>> {
    let Some(fields) = fields else {
        return Ok(None);
    };
    ensure!(fields.len() <= 4, "context.fields: at most 4");
    for (id, text) in fields {
        ensure!(
            !id.is_empty()
                && id.len() <= 32
                && id.chars().all(|c| c.is_ascii_lowercase() || c == '_'),
            "context.fields: ids are lowercase words"
        );
        if multiline.contains(id) {
            ensure!(
                vendetta_kit::ui::field_text(text, true),
                "context.fields.{id}: at most 16384 characters"
            );
        } else {
            ensure!(
                vendetta_kit::ui::field_text(text, false),
                "context.fields.{id}: at most 2000 characters, one line"
            );
        }
    }
    Ok(Some(json!(fields)))
}

/// The ids of the `multiline` fields of the ask a device answers: the node's,
/// or its action `item`'s, as messaging holds it (a page open here, else a
/// contribution); none for a node it does not hold.
fn multiline_asked(
    ui: &Ui,
    plugin: &str,
    page: Option<&str>,
    node: &str,
    item: Option<u64>,
) -> HashSet<String> {
    let found = match page {
        Some(page) => ui
            .pages
            .get(&(plugin.to_owned(), page.to_owned()))
            .and_then(|held| held.nodes.get(node))
            .and_then(|text| serde_json::from_str::<Value>(text).ok()),
        None => ui.frame["contributions"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|c| c["plugin"] == plugin && c["id"] == node)
            .cloned(),
    };
    let Some(found) = found else {
        return HashSet::new();
    };
    let picked = match item.and_then(|item| usize::try_from(item).ok()) {
        Some(item) => &found["actions"][item],
        None => &found,
    };
    vendetta_kit::ui::multiline_fields(&picked["ask"])
}

fn page_frame(
    plugin: &str,
    page: &str,
    held: &Held,
    nodes: serde_json::Map<String, Value>,
    request: Option<&str>,
) -> Value {
    wire::tagged(
        "ui_page",
        &wire::UiPage {
            plugin: plugin.to_owned(),
            page: page.to_owned(),
            rev: Some(held.shown_rev),
            title: Some(held.title.clone()),
            root: Some(held.root.clone()),
            nodes: Some(nodes),
            gone: None,
            request: request.map(str::to_owned),
        },
    )
}

/// Nodes made the app's from the worker's text: each with its text's hash.
fn made(shared: &Shared, texts: Vec<(Box<str>, Box<str>)>) -> Vec<(Box<str>, Value, u64)> {
    let mut nodes: Vec<(Box<str>, Value)> = texts
        .into_iter()
        .filter_map(|(key, text)| Some((key, serde_json::from_str(&text).ok()?)))
        .collect();
    show_nodes(shared, &mut nodes);
    nodes
        .into_iter()
        .map(|(key, node)| {
            let hash = hash_of(&text_of(&node));
            (key, node, hash)
        })
        .collect()
}

/// Sends a page's viewers what changed of it as they hold it: each made node
/// whose hash differs, each removed one, and its root or title when they
/// changed; whether anything did.
fn send_changes(
    shared: &Shared,
    ui: &mut Ui,
    id: &PageId,
    made: &[(Box<str>, Value, u64)],
    removed: &[Box<str>],
    head: Option<(String, String)>,
) -> bool {
    let Some(held) = ui.pages.get_mut(id) else {
        return false;
    };
    let mut set = serde_json::Map::new();
    for (key, node, hash) in made {
        // A node removed again since it was made is not shown.
        if !held.nodes.contains_key(key) {
            continue;
        }
        if held.shown.get(key) != Some(hash) {
            held.shown.insert(key.clone(), *hash);
            set.insert(key.to_string(), node.clone());
        }
    }
    for key in removed {
        // Removed, then set again by a later patch: made above.
        if held.nodes.contains_key(key) {
            continue;
        }
        if held.shown.remove(key).is_some() {
            set.insert(key.to_string(), Value::Null);
        }
    }
    let (root, title) = match head {
        Some((root, title)) => (Some(root), Some(title)),
        None => (None, None),
    };
    if set.is_empty() && root.is_none() && title.is_none() {
        return false;
    }
    // Each page's patches follow on from its own revision, whatever other
    // pages are open.
    let next = held.shown_rev + 1;
    held.shown_rev = next;
    ui.rev = ui.rev.max(next);
    let patch = Patch {
        rev: next,
        set,
        root,
        title,
    };
    let mut frame = json!(patch);
    frame["type"] = json!("ui_patch");
    frame["plugin"] = json!(id.0);
    frame["page"] = json!(id.1);
    let viewers = ui.viewers(id);
    let mut hub = shared.hub.lock();
    for connection in viewers {
        hub.reply(connection, frame.clone());
    }
    drop(hub);
    shared.hub.changed.notify_all();
    true
}

fn gone_frame(plugin: &str, page: &str, request: Option<&str>) -> Value {
    wire::tagged(
        "ui_page",
        &wire::UiPage {
            plugin: plugin.to_owned(),
            page: page.to_owned(),
            gone: Some(true),
            request: request.map(str::to_owned),
            ..Default::default()
        },
    )
}

fn word(value: Option<&str>, field: &str) -> Result<String> {
    let limit = if field == "page" { 96 } else { 64 };
    value
        .filter(|text| !text.is_empty() && text.len() <= limit)
        .map(str::to_owned)
        .with_context(|| format!("Missing {field}"))
}

/// Reads a whole page from the worker.
fn read(shared: &Shared, plugin: &str, page: &str) -> Result<Page> {
    let value = client(shared)?.call_timeout(
        "ui_page",
        json!({"plugin": plugin, "page": page}),
        READ_TIMEOUT,
    )?;
    Ok(serde_json::from_value(value)?)
}

/// `ui_open`: the page, then its patches while open.
pub(crate) fn open(shared: &Arc<Shared>, connection: u64, frame: wire::UiOpen) -> Result<()> {
    let request = word(frame.request.as_deref(), "request")?;
    let plugin = word(frame.plugin.as_deref(), "plugin")?;
    let page = word(frame.page.as_deref(), "page")?;
    spawn_reply(shared, connection, move |shared| {
        let id = (plugin.clone(), page.clone());
        // Kept from the first look to the frame, as an open page is.
        struct Opening<'a>(&'a Shared, PageId);
        impl Drop for Opening<'_> {
            fn drop(&mut self) {
                let mut ui = self.0.ui.lock().unwrap_or_else(|p| p.into_inner());
                if let Some(count) = ui.opening.get_mut(&self.1) {
                    *count -= 1;
                    if *count == 0 {
                        ui.opening.remove(&self.1);
                    }
                }
            }
        }
        let held = {
            let mut ui = shared.ui.lock().unwrap_or_else(|p| p.into_inner());
            *ui.opening.entry(id.clone()).or_default() += 1;
            ui.pages.contains_key(&id)
        };
        let _opening = Opening(shared, id.clone());
        if !held {
            let Ok(worker) = read(shared, &plugin, &page) else {
                return gone_frame(&plugin, &page, Some(&request));
            };
            let mut ui = shared.ui.lock().unwrap_or_else(|p| p.into_inner());
            if !ui.pages.contains_key(&id) {
                let mut held = Held::of(&worker);
                held.shown_rev = ui.next();
                ui.pages.insert(id.clone(), held);
            }
        }
        // Every node made the app's now; viewers that hold the page get what
        // changed first, so the new one and they hold the same.
        let Some(texts) = shared
            .ui
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .pages
            .get(&id)
            .map(|held| {
                held.nodes
                    .iter()
                    .map(|(k, t)| (k.clone(), t.clone()))
                    .collect()
            })
        else {
            return gone_frame(&plugin, &page, Some(&request));
        };
        let made = made(shared, texts);
        let mut ui = shared.ui.lock().unwrap_or_else(|p| p.into_inner());
        send_changes(shared, &mut ui, &id, &made, &[], None);
        let Some(held) = ui.pages.get(&id) else {
            return gone_frame(&plugin, &page, Some(&request));
        };
        let nodes = made
            .into_iter()
            .filter(|(key, _, _)| held.nodes.contains_key(key))
            .map(|(key, node, _)| (key.to_string(), node))
            .collect();
        let frame = page_frame(&plugin, &page, held, nodes, Some(&request));
        ui.open.entry(connection).or_default().insert(id);
        // Queued while the page is held, so no patch can pass it.
        shared.hub.lock().reply(connection, frame);
        shared.hub.changed.notify_all();
        Value::Null
    })
}

/// `ui_close`: no more patches of that page for this connection.
pub(crate) fn close(shared: &Shared, connection: u64, frame: wire::UiClose) -> Result<()> {
    let id = (
        word(frame.plugin.as_deref(), "plugin")?,
        word(frame.page.as_deref(), "page")?,
    );
    let mut ui = shared.ui.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(pages) = ui.open.get_mut(&connection) {
        pages.remove(&id);
    }
    Ok(())
}

/// The reply a device may follow: a page or an app route, nothing else.
fn followable(on: &Value) -> Option<Value> {
    let on = on.as_object()?;
    (on.len() == 1 && (on.contains_key("page") || on.contains_key("navigate")))
        .then(|| Value::Object(on.clone()))
}

/// `ui_action`: the node's action, sent to its plugin by the worker with
/// the arguments the plugin published, and the chat it was chosen on, after
/// the device's earlier ones to that plugin.
pub(crate) fn action(
    shared: &Arc<Shared>,
    connection: u64,
    device: &str,
    frame: wire::UiAction,
) -> Result<()> {
    let request = word(frame.request.as_deref(), "request")?;
    let plugin = word(frame.plugin.as_deref(), "plugin")?;
    let node = frame
        .node
        .filter(|node| !node.is_empty() && node.len() <= 200)
        .context("Missing node")?;
    let page = frame.page;
    let item = frame.item.as_ref().and_then(serde_json::Number::as_u64);
    let choice = frame.choice.as_ref().and_then(serde_json::Number::as_u64);
    let context = frame.context;
    let topic = context.topic;
    // What a device types for a plugin: a secret a connect asks for, and a
    // source's search; bounded, never kept or logged here.
    let mut typed = serde_json::Map::new();
    for (field, text, max) in [
        ("secret", &context.secret, 4096),
        ("query", &context.query, 200),
        ("cursor", &context.cursor, 1024),
    ] {
        if let Some(text) = text {
            ensure!(
                text.chars().count() <= max && !text.chars().any(char::is_control),
                "context.{field}: at most {max} characters, one line"
            );
            typed.insert(field.into(), json!(text));
        }
    }
    let multiline = context
        .fields
        .as_ref()
        .map(|_| {
            let ui = shared.ui.lock().unwrap_or_else(|p| p.into_inner());
            multiline_asked(&ui, &plugin, page.as_deref(), &node, item)
        })
        .unwrap_or_default();
    if let Some(fields) = typed_fields(context.fields.as_ref(), &multiline)? {
        typed.insert("fields".into(), fields);
    }
    let lane = Some(Lane::of(format!("{device} {plugin}")));
    spawn_in(shared, connection, lane, true, move |shared| {
        let mut reply = wire::UiActionResult {
            request,
            ..Default::default()
        };
        let outcome = (|| -> Result<Value> {
            let mut context = Value::Object(typed);
            if let Some(topic) = &topic {
                let visible = {
                    let hub = shared.hub.lock();
                    hub.topic(topic).is_some()
                };
                ensure!(visible, "No such chat");
                context["topic"] = json!(topic);
                if let Some(key) = chat_conversation(shared, topic)? {
                    context["conversation_key"] = json!(key);
                }
            }
            let mut params = json!({"plugin": plugin, "node": node, "context": context});
            if let Some(page) = &page {
                params["page"] = json!(page);
            }
            if let Some(item) = item {
                params["item"] = json!(item);
            }
            if let Some(choice) = choice {
                params["choice"] = json!(choice);
            }
            client(shared)?.call_timeout("ui_call", params, CALL_TIMEOUT)
        })();
        match outcome {
            Ok(result) => {
                reply.ok = true;
                reply.notice = result["notice"]
                    .as_str()
                    .map(|notice| notice.chars().take(200).collect());
                reply.on = followable(&result["on"]);
                // A `new_project` source's list: its items and where the next page starts.
                reply.items = result["items"]
                    .as_array()
                    .map(|items| items.iter().take(500).cloned().collect());
                reply.cursor = result["cursor"].as_str().map(str::to_owned);
            }
            Err(error) => {
                reply.ok = false;
                reply.message = Some(vendetta_kit::agent_toasts::without_cut_code(
                    &error.to_string(),
                ));
            }
        }
        wire::tagged("ui_action_result", &reply)
    })
}

/// Sends what changed in each held page to its viewers, the page read
/// again from the worker when `fetch` names its plugin; drops pages no one
/// has open.
fn refresh(
    shared: &Shared,
    fetch: &HashSet<String>,
    all: bool,
    heartbeat: &vendetta_protocol_rt::Heartbeat,
) {
    let held: Vec<(PageId, u64)> = {
        let mut ui = shared.ui.lock().unwrap_or_else(|p| p.into_inner());
        let mut open: HashSet<PageId> = ui.open.values().flatten().cloned().collect();
        open.extend(ui.opening.keys().cloned());
        ui.pages.retain(|id, _| open.contains(id));
        ui.pages
            .iter()
            .map(|(id, held)| (id.clone(), held.rev))
            .collect()
    };
    for ((plugin, page), rev) in held {
        heartbeat.beat();
        let id = (plugin.clone(), page.clone());
        let worker = if all || fetch.contains(&plugin) {
            let read = client(shared).and_then(|worker| {
                worker.call_timeout(
                    "ui_page",
                    json!({"plugin": plugin, "page": page, "since": rev}),
                    READ_TIMEOUT,
                )
            });
            match read {
                Ok(value) => Some(Some(value)),
                Err(error) if error.to_string().starts_with("ui_page_unknown") => Some(None),
                // The worker is away: try again on the next pass.
                Err(_) => continue,
            }
        } else {
            None
        };
        // The worker's changes, kept as text; what to make again.
        let (texts, removed, head) = {
            let mut ui = shared.ui.lock().unwrap_or_else(|p| p.into_inner());
            if matches!(worker, Some(None)) {
                ui.pages.remove(&id);
                let viewers = ui.viewers(&id);
                for pages in ui.open.values_mut() {
                    pages.remove(&id);
                }
                let mut hub = shared.hub.lock();
                for connection in viewers {
                    hub.reply(connection, gone_frame(&plugin, &page, None));
                }
                drop(hub);
                shared.hub.changed.notify_all();
                continue;
            }
            let Some(held) = ui.pages.get_mut(&id) else {
                continue;
            };
            let mut changed: std::collections::BTreeSet<Box<str>> = Default::default();
            let mut removed: Vec<Box<str>> = Vec::new();
            let before = (held.root.clone(), held.title.clone());
            if let Some(Some(value)) = worker {
                match value.get("patches").and_then(Value::as_array) {
                    Some(patches) => {
                        for patch in patches {
                            let Ok(patch) = serde_json::from_value::<Patch>(patch.clone()) else {
                                continue;
                            };
                            for (key, node) in &patch.set {
                                if node.is_null() {
                                    held.remove(key);
                                    removed.push(key.as_str().into());
                                } else {
                                    held.set(key, node);
                                    changed.insert(key.as_str().into());
                                }
                            }
                            if let Some(root) = patch.root {
                                held.root = root;
                            }
                            if let Some(title) = patch.title {
                                held.title = title;
                            }
                            held.rev = patch.rev;
                        }
                    }
                    None => match serde_json::from_value::<Page>(value) {
                        Ok(page) => {
                            let fresh = Held::of(&page);
                            removed.extend(
                                held.nodes
                                    .keys()
                                    .filter(|key| !fresh.nodes.contains_key(*key))
                                    .cloned(),
                            );
                            changed.extend(fresh.nodes.keys().cloned());
                            held.nodes = fresh.nodes;
                            held.chatty = fresh.chatty;
                            held.root = fresh.root;
                            held.title = fresh.title;
                            held.rev = fresh.rev;
                        }
                        Err(_) => continue,
                    },
                }
            }
            changed.extend(held.chatty.iter().cloned());
            let texts: Vec<(Box<str>, Box<str>)> = changed
                .into_iter()
                .filter_map(|key| Some((key.clone(), held.nodes.get(&key)?.clone())))
                .collect();
            let head = (before != (held.root.clone(), held.title.clone()))
                .then(|| (held.root.clone(), held.title.clone()));
            (texts, removed, head)
        };
        let made = made(shared, texts);
        let mut ui = shared.ui.lock().unwrap_or_else(|p| p.into_inner());
        send_changes(shared, &mut ui, &id, &made, &removed, head);
    }
}

/// `ui_keys`: the worker gives pages' letters clear of the letters a web
/// client's keys bind; the contributions it then announces carry them.
pub(crate) fn keys(shared: &Arc<Shared>, connection: u64, frame: wire::UiKeys) -> Result<()> {
    ensure!(frame.taken.len() <= 64, "Too many keys");
    spawn_reply(shared, connection, move |shared| {
        let taken = json!({"taken": frame.taken});
        if let Err(error) =
            client(shared).and_then(|c| c.call_timeout("ui_page_keys", taken, READ_TIMEOUT))
        {
            eprintln!("The web's keys could not reach the worker: {error:#}");
        }
        Value::Null
    })
}

/// Reads the contributions; announces them when they changed.
fn contributions(shared: &Shared) -> Result<()> {
    let mut listed = client(shared)?.call_timeout("ui_contributions", json!({}), READ_TIMEOUT)?;
    listed["type"] = json!("ui");
    shared.ui.lock().unwrap_or_else(|p| p.into_inner()).listed = listed;
    Ok(())
}

/// Announces the contributions as the chats have them, when that changed.
fn announce(shared: &Shared) {
    let saved = cached_bindings(shared);
    let mut ui = shared.ui.lock().unwrap_or_else(|p| p.into_inner());
    if ui.listed.is_null() {
        return;
    }
    let mut frame = ui.listed.clone();
    let mut hub = shared.hub.lock();
    put_away::badges(
        &mut frame,
        &hub.chats_put_away(&saved.chats, crate::app_devices::now_ms()),
    );
    if ui.frame != frame {
        ui.frame = frame.clone();
        hub.emit(frame);
        drop(hub);
        shared.hub.changed.notify_all();
    }
}

/// Follows the worker's `ui` events: contributions, and the pages devices
/// have open.
pub(crate) fn watch(shared: Arc<Shared>) -> Result<()> {
    thread::Builder::new()
        .name("app-ui".into())
        .spawn(move || {
            let heartbeat = vendetta_protocol_rt::Heartbeat::new("App plugin UI", WATCH);
            let mut events: Option<vendetta_protocol_rt::Client> = None;
            let mut fetch: HashSet<String> = HashSet::new();
            let mut all = true;
            let mut relinked = Instant::now();
            // The chats put away as the pages last had them.
            let mut put = 0;
            while !shared.stop.load(Ordering::Acquire) {
                heartbeat.beat();
                let Some(fresh) =
                    resubscribe(&shared, &mut events, &[vendetta_protocol::Topic::Ui])
                else {
                    continue;
                };
                if fresh {
                    // A change while unsubscribed went unannounced.
                    all = true;
                    if let Some(client) = &events {
                        shared.hub.lock().put_away_told.follow(client);
                    }
                }
                if all {
                    if contributions(&shared).is_err() {
                        events = None;
                        continue;
                    }
                } else {
                    match events
                        .as_ref()
                        .map(|client| client.next_event(RELINK.saturating_sub(relinked.elapsed())))
                    {
                        Some(Ok(Some(vendetta_protocol::Event::Ui { plugin }))) => {
                            fetch.insert(plugin);
                            let _ = contributions(&shared);
                        }
                        Some(Ok(Some(vendetta_protocol::Event::Resync))) => {
                            all = true;
                            continue;
                        }
                        Some(Ok(_)) => {}
                        _ => {
                            events = None;
                            continue;
                        }
                    }
                }
                let now = shared.hub.lock().put_away_changes();
                let news = all || !fetch.is_empty() || now != put;
                if news {
                    put = now;
                    announce(&shared);
                }
                if news || relinked.elapsed() >= RELINK {
                    refresh(&shared, &fetch, all, &heartbeat);
                    fetch.clear();
                    all = false;
                    relinked = Instant::now();
                }
            }
        })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chat_key_node_s_open_chat_actions_get_its_topic_or_go() {
        let mut node = json!({"kind": "row", "chat_key": "k", "actions": [
            {"label": "Open chat", "on": {"navigate": {"chat": {}}}},
            {"label": "Close", "on": {"action": "close"}}]});
        let mut gone = node.clone();
        open_chat(&mut node, Some("t1"));
        assert_eq!(
            node["actions"][0]["on"],
            json!({"navigate": {"chat": {"topic": "t1"}}})
        );
        open_chat(&mut gone, None);
        let mut row = json!({"kind": "row", "on": {"navigate": {"chat": {}}}});
        let mut ended = row.clone();
        open_chat(&mut row, Some("t2"));
        assert_eq!(row["on"], json!({"navigate": {"chat": {"topic": "t2"}}}));
        open_chat(&mut ended, None);
        assert!(ended.get("on").is_none());
        assert_eq!(
            gone["actions"],
            json!([{"label": "Close", "on": {"action": "close"}}])
        );
        // An app in use opens in the viewer with its chat; a plugin cannot name another chat.
        let mut used = json!({"kind": "row", "chat_key": "k",
            "on": {"navigate": {"page_view": {"page": "gym-log-a1b2c3", "topic": "forged"}}}});
        let mut orphan = used.clone();
        open_chat(&mut used, Some("t3"));
        assert_eq!(
            used["on"],
            json!({"navigate": {"page_view": {"page": "gym-log-a1b2c3", "topic": "t3"}}})
        );
        open_chat(&mut orphan, None);
        assert_eq!(
            orphan["on"],
            json!({"navigate": {"page_view": {"page": "gym-log-a1b2c3"}}})
        );
        let mut forged = json!({"kind": "row", "on": {"navigate": {"page_view": {"page": "p", "topic": "t9"}}},
            "actions": [{"label": "Open", "on": {"navigate": {"page_view": {"page": "p", "topic": "t9"}}}}]});
        unnamed(&mut forged);
        assert_eq!(
            forged["on"],
            json!({"navigate": {"page_view": {"page": "p"}}})
        );
        assert_eq!(
            forged["actions"][0]["on"],
            json!({"navigate": {"page_view": {"page": "p"}}})
        );
    }

    #[test]
    fn typed_fields_are_bounded() {
        let typed = |value: Value| {
            serde_json::from_value::<Option<BTreeMap<String, String>>>(value)
                .map_err(anyhow::Error::from)
                .and_then(|fields| typed_fields(fields.as_ref(), &HashSet::new()))
        };
        assert_eq!(typed(Value::Null).unwrap(), None);
        let fields = json!({"name": "ana", "url": "https://ana.example/apps/index.json"});
        assert_eq!(typed(fields.clone()).unwrap(), Some(fields));
        for bad in [
            json!("x"),
            json!({"Name": "x"}),
            json!({"a": "x\ny"}),
            json!({"a": 1}),
            json!({"a": "", "b": "", "c": "", "d": "", "e": ""}),
            json!({"a": "x".repeat(2001)}),
        ] {
            assert!(typed(bad.clone()).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_field_the_ask_declares_multiline_takes_lines() {
        let ask = json!({"text": "Edit", "choices": [{"label": "Save", "on": {"action": "save"}}],
            "fields": [{"id": "notes", "label": "Notes", "kind": "multiline"},
                {"id": "name", "label": "Name"}]});
        let page: Page = serde_json::from_value(json!({"rev": 1, "root": "b", "nodes": {
            "b": {"kind": "button", "label": "Edit", "ask": ask},
            "r": {"kind": "toggle_row", "title": "R", "value": false,
                "actions": [{"label": "Edit", "on": {"action": "save"}, "ask": ask}]}}}))
        .unwrap();
        let mut ui = Ui::default();
        ui.pages
            .insert(("p".into(), "notes".into()), Held::of(&page));
        let declared =
            |node: &str, item: Option<u64>| multiline_asked(&ui, "p", Some("notes"), node, item);
        let notes = HashSet::from(["notes".to_owned()]);
        assert_eq!(declared("b", None), notes);
        assert_eq!(declared("r", Some(0)), notes);
        assert!(declared("r", None).is_empty());
        assert!(declared("gone", None).is_empty());
        assert!(multiline_asked(&ui, "p", Some("other"), "b", None).is_empty());

        let typed = |value: Value| {
            let fields: BTreeMap<String, String> = serde_json::from_value(value).unwrap();
            typed_fields(Some(&fields), &notes)
        };
        let long = "line\n".repeat(3000);
        assert!(typed(json!({"notes": long, "name": "ana"})).is_ok());
        assert!(typed(json!({"notes": "a\tb"})).is_ok());
        for bad in [
            json!({"name": "a\nb"}),
            json!({"notes": "x".repeat(16_385)}),
            json!({"notes": "a\rb"}),
        ] {
            assert!(typed(bad.clone()).is_err(), "{bad}");
        }
    }
}
