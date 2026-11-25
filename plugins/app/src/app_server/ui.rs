//! Plugin UI on the app transport (docs/dev/plugin-ui.md): the worker's
//! contributions as the `ui` frame, plugin pages to the connections that
//! open them, as a page and then patches, and actions back to the plugin.
//! Messaging keeps one copy of each open page with its `agent` nodes made
//! the app's (clean title, app state, chat, todo), so devices get a patch
//! when a chat changes too.
// Unit tests run no watcher: their stand-in workers record every call.
#![cfg_attr(test, allow(dead_code))]

use super::{CALL_TIMEOUT, Shared, chats, client, overview_agent, spawn_reply};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, atomic::Ordering},
    thread,
    time::{Duration, Instant},
};
use vendetta_kit::ui::{Page, Patch, apply, diff};

/// How often open pages are made the app's again, for chats that changed.
const RELINK: Duration = Duration::from_secs(2);
/// A page read for a device waits at most this long.
const READ_TIMEOUT: Duration = Duration::from_secs(10);
const WATCH: Duration = Duration::from_secs(120);

type PageId = (String, String);

/// A page as the worker has it, and as devices were last sent it.
struct Held {
    worker: Page,
    shown: Page,
}

#[derive(Default)]
pub(crate) struct Ui {
    /// The `ui` frame devices hold.
    frame: Value,
    pages: HashMap<PageId, Held>,
    open: HashMap<u64, HashSet<PageId>>,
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

/// `agent` nodes as the app shows them.
fn shown(shared: &Shared, page: &Page) -> Page {
    let chats = chats(shared);
    let hub = shared.hub.lock();
    let mut shown = page.clone();
    for node in shown.nodes.values_mut() {
        // A node naming a conversation's chat (`chat_key`) gets its topic.
        if let Some(key) = node["chat_key"].as_str() {
            let topic = chats
                .get(key)
                .filter(|thread| hub.topic(thread).is_some_and(|topic| !hub.hidden(topic)))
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
            .filter(|thread| hub.topic(thread).is_some_and(|topic| !hub.hidden(topic)))
            .cloned();
        if agent.state != crate::app_wire::TopicState::Exited {
            agent.todo = agent.topic.as_deref().and_then(|topic| hub.todo(topic));
        }
        node["agent"] = json!(agent);
    }
    shown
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
/// lowercase word and one line of at most 2,000 characters.
fn typed_fields(value: &Value) -> Result<Option<Value>> {
    let Some(fields) = value.as_object() else {
        ensure!(value.is_null(), "context.fields is an object");
        return Ok(None);
    };
    ensure!(fields.len() <= 4, "context.fields: at most 4");
    for (id, text) in fields {
        let text = text.as_str().context("context.fields holds text")?;
        ensure!(
            !id.is_empty()
                && id.len() <= 32
                && id.chars().all(|c| c.is_ascii_lowercase() || c == '_'),
            "context.fields: ids are lowercase words"
        );
        ensure!(
            text.chars().count() <= 2000 && !text.chars().any(char::is_control),
            "context.fields.{id}: at most 2000 characters, one line"
        );
    }
    Ok(Some(Value::Object(fields.clone())))
}

fn page_frame(plugin: &str, page: &str, held: &Page, request: Option<&str>) -> Value {
    let mut frame = json!({"type": "ui_page", "plugin": plugin, "page": page,
        "rev": held.rev, "title": held.title, "root": held.root, "nodes": held.nodes});
    if let Some(request) = request {
        frame["request"] = json!(request);
    }
    frame
}

fn gone_frame(plugin: &str, page: &str, request: Option<&str>) -> Value {
    let mut frame = json!({"type": "ui_page", "plugin": plugin, "page": page, "gone": true});
    if let Some(request) = request {
        frame["request"] = json!(request);
    }
    frame
}

fn word(value: &Value, field: &str) -> Result<String> {
    value[field]
        .as_str()
        .filter(|text| !text.is_empty() && text.len() <= 64)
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
pub(crate) fn open(shared: &Arc<Shared>, connection: u64, value: &Value) -> Result<()> {
    let request = word(value, "request")?;
    let plugin = word(value, "plugin")?;
    let page = word(value, "page")?;
    spawn_reply(shared, connection, move |shared| {
        let id = (plugin.clone(), page.clone());
        let held = shared
            .ui
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .pages
            .contains_key(&id);
        let fresh = if held {
            None
        } else {
            match read(shared, &plugin, &page) {
                Ok(worker) => Some((shown(shared, &worker), worker)),
                Err(_) => return gone_frame(&plugin, &page, Some(&request)),
            }
        };
        let mut ui = shared.ui.lock().unwrap_or_else(|p| p.into_inner());
        if let Some((mut shown, worker)) = fresh
            && !ui.pages.contains_key(&id)
        {
            shown.rev = ui.next();
            ui.pages.insert(id.clone(), Held { worker, shown });
        }
        let Some(held) = ui.pages.get(&id) else {
            return gone_frame(&plugin, &page, Some(&request));
        };
        let frame = page_frame(&plugin, &page, &held.shown, Some(&request));
        ui.open.entry(connection).or_default().insert(id);
        // Queued while the page is held, so no patch can pass it.
        shared.hub.lock().reply(connection, frame);
        shared.hub.changed.notify_all();
        Value::Null
    })
}

/// `ui_close`: no more patches of that page for this connection.
pub(crate) fn close(shared: &Shared, connection: u64, value: &Value) -> Result<()> {
    let id = (word(value, "plugin")?, word(value, "page")?);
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
/// the arguments the plugin published, and the chat it was chosen on.
pub(crate) fn action(shared: &Arc<Shared>, connection: u64, value: &Value) -> Result<()> {
    let request = word(value, "request")?;
    let plugin = word(value, "plugin")?;
    let node = value["node"]
        .as_str()
        .filter(|node| !node.is_empty() && node.len() <= 200)
        .context("Missing node")?
        .to_owned();
    let page = value["page"].as_str().map(str::to_owned);
    let item = value["item"].as_u64();
    let choice = value["choice"].as_u64();
    let topic = value["context"]["topic"].as_str().map(str::to_owned);
    // What a device types for a plugin: a secret a connect asks for, and a
    // source's search; bounded, never kept or logged here.
    let mut typed = serde_json::Map::new();
    for (field, max) in [("secret", 4096), ("query", 200), ("cursor", 1024)] {
        if let Some(text) = value["context"][field].as_str() {
            ensure!(
                text.chars().count() <= max && !text.chars().any(char::is_control),
                "context.{field}: at most {max} characters, one line"
            );
            typed.insert(field.into(), json!(text));
        }
    }
    if let Some(fields) = typed_fields(&value["context"]["fields"])? {
        typed.insert("fields".into(), fields);
    }
    spawn_reply(shared, connection, move |shared| {
        let mut reply = json!({"type": "ui_action_result", "request": request});
        let outcome = (|| -> Result<Value> {
            let mut context = Value::Object(typed);
            if let Some(topic) = &topic {
                let visible = {
                    let hub = shared.hub.lock();
                    hub.topic(topic).is_some_and(|meta| !hub.hidden(meta))
                };
                ensure!(visible, "No such chat");
                context["topic"] = json!(topic);
                if let Some(key) = chats(shared)
                    .into_iter()
                    .find(|(_, thread)| thread == topic)
                    .map(|(key, _)| key)
                {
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
                reply["ok"] = json!(true);
                if let Some(notice) = result["notice"].as_str() {
                    reply["notice"] = json!(notice.chars().take(200).collect::<String>());
                }
                if let Some(on) = followable(&result["on"]) {
                    reply["on"] = on;
                }
                // A `new_project` source's list: its items and where the next page starts.
                if let Some(items) = result["items"].as_array() {
                    reply["items"] = json!(items.iter().take(500).collect::<Vec<_>>());
                }
                if let Some(cursor) = result["cursor"].as_str() {
                    reply["cursor"] = json!(cursor);
                }
            }
            Err(error) => {
                reply["ok"] = json!(false);
                reply["message"] = json!(error.to_string());
            }
        }
        reply
    })
}

/// Sends what changed in each held page to its viewers, the page read
/// again from the worker when `fetch` names its plugin; drops pages no one
/// has open.
fn refresh(shared: &Shared, fetch: &HashSet<String>, all: bool) {
    let held: Vec<(PageId, u64)> = {
        let mut ui = shared.ui.lock().unwrap_or_else(|p| p.into_inner());
        let open: HashSet<PageId> = ui.open.values().flatten().cloned().collect();
        ui.pages.retain(|id, _| open.contains(id));
        ui.pages
            .iter()
            .map(|(id, held)| (id.clone(), held.worker.rev))
            .collect()
    };
    for ((plugin, page), rev) in held {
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
        let mut current = {
            let ui = shared.ui.lock().unwrap_or_else(|p| p.into_inner());
            let Some(held) = ui.pages.get(&id) else {
                continue;
            };
            held.worker.clone()
        };
        match worker {
            Some(None) => {
                let mut ui = shared.ui.lock().unwrap_or_else(|p| p.into_inner());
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
            Some(Some(value)) => match value.get("patches").and_then(Value::as_array) {
                Some(patches) => {
                    for patch in patches {
                        if let Ok(patch) = serde_json::from_value::<Patch>(patch.clone()) {
                            apply(&mut current, &patch);
                        }
                    }
                }
                None => match serde_json::from_value::<Page>(value) {
                    Ok(page) => current = page,
                    Err(_) => continue,
                },
            },
            None => {}
        }
        let fresh = shown(shared, &current);
        let mut ui = shared.ui.lock().unwrap_or_else(|p| p.into_inner());
        let Some(held) = ui.pages.get_mut(&id) else {
            continue;
        };
        held.worker = current;
        // Each page's patches follow on from its own revision, whatever
        // other pages are open.
        let next = held.shown.rev + 1;
        let Some(patch) = diff(&held.shown, &fresh, next) else {
            continue;
        };
        apply(&mut held.shown, &patch);
        ui.rev = ui.rev.max(next);
        let mut frame = json!(patch);
        frame["type"] = json!("ui_patch");
        frame["plugin"] = json!(plugin);
        frame["page"] = json!(page);
        let viewers = ui.viewers(&id);
        let mut hub = shared.hub.lock();
        for connection in viewers {
            hub.reply(connection, frame.clone());
        }
        drop(hub);
        drop(ui);
        shared.hub.changed.notify_all();
    }
}

/// Reads the contributions; announces them when they changed.
fn contributions(shared: &Shared) -> Result<()> {
    let mut listed = client(shared)?.call_timeout("ui_contributions", json!({}), READ_TIMEOUT)?;
    listed["type"] = json!("ui");
    let mut ui = shared.ui.lock().unwrap_or_else(|p| p.into_inner());
    if ui.frame != listed {
        ui.frame = listed.clone();
        drop(ui);
        shared.hub.lock().emit(listed);
        shared.hub.changed.notify_all();
    }
    Ok(())
}

/// Follows the worker's `ui` events: contributions, and the pages devices
/// have open.
pub(crate) fn watch(shared: Arc<Shared>) -> Result<()> {
    thread::Builder::new()
        .name("app-ui".into())
        .spawn(move || {
            let heartbeat = vendetta_protocol::Heartbeat::new("App plugin UI", WATCH);
            let mut events: Option<vendetta_protocol::Client> = None;
            let mut fetch: HashSet<String> = HashSet::new();
            let mut all = true;
            let mut relinked = Instant::now();
            while !shared.stop.load(Ordering::Acquire) {
                heartbeat.beat();
                if events
                    .as_ref()
                    .is_none_or(vendetta_protocol::Client::closed)
                {
                    events = vendetta_protocol::Client::connect(&shared.control, "messaging")
                        .and_then(|client| {
                            client.subscribe(&[vendetta_protocol::Topic::Ui])?;
                            Ok(client)
                        })
                        .ok();
                    if events.is_none() {
                        thread::sleep(Duration::from_secs(5));
                        continue;
                    }
                    // A change while unsubscribed went unannounced.
                    all = true;
                }
                if all {
                    if contributions(&shared).is_err() {
                        events = None;
                        continue;
                    }
                } else {
                    match events
                        .as_ref()
                        .map(|client| client.next_event(Duration::from_millis(250)))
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
                let relink = relinked.elapsed() >= RELINK;
                if all || !fetch.is_empty() || relink {
                    refresh(&shared, &fetch, all);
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
        assert_eq!(typed_fields(&Value::Null).unwrap(), None);
        let fields = json!({"name": "ana", "url": "https://ana.example/apps/index.json"});
        assert_eq!(typed_fields(&fields).unwrap(), Some(fields));
        for bad in [
            json!("x"),
            json!({"Name": "x"}),
            json!({"a": "x\ny"}),
            json!({"a": 1}),
            json!({"a": "", "b": "", "c": "", "d": "", "e": ""}),
            json!({"a": "x".repeat(2001)}),
        ] {
            assert!(typed_fields(&bad).is_err(), "{bad}");
        }
    }
}
