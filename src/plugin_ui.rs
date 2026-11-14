//! Plugin UI (docs/dev/plugin-ui.md, docs/protocol.md "Plugin UI"): what
//! supervised plugins put into the apps as data: contributions to slots and
//! pages of keyed nodes. The worker checks and bounds them, keeps each page's
//! patches by revision, and carries actions from the apps to the plugin that
//! published the node, with the arguments it published.

use crate::plugin_calls::Calls;
use anyhow::{Context, Result, bail, ensure};
use muxscope_kit::ui::{Page, Patch, VERSION, diff};
use serde_json::{Map, Value, json};
use std::{
    collections::{BTreeMap, VecDeque},
    sync::{Mutex, OnceLock, mpsc::Receiver},
    time::Duration,
};

const MAX_CONTRIBUTIONS: usize = 16;
const MAX_PAGES: usize = 8;
const MAX_NODES: usize = 4000;
const MAX_NODE: usize = 16 * 1024;
const MAX_PAGE: usize = 2 * 1024 * 1024;
const MAX_KEY: usize = 200;
const MAX_ARGS: usize = 4 * 1024;
const MAX_LOG: usize = 64;
/// Where an action's answer comes.
pub type Answer = Receiver<Result<Value, String>>;
/// How long an action waits for its plugin.
pub const CALL_TIME: Duration = Duration::from_secs(10);
const MODES: [&str; 2] = ["simple", "advanced"];

/// A page as published, with the patches that led to it.
struct Held {
    page: Page,
    /// Each patch with the revision it applies to, oldest first.
    log: VecDeque<(u64, Patch)>,
}

/// One plugin's contributions and pages, on the connection that published
/// them.
struct Published {
    connection: u64,
    contributions: Vec<Value>,
    pages: BTreeMap<String, Held>,
}

struct Registry {
    plugins: BTreeMap<String, Published>,
    /// Revisions count across every page, so a republished page never
    /// repeats one.
    rev: u64,
    calls: Calls,
}

fn registry() -> &'static Mutex<Registry> {
    static REGISTRY: OnceLock<Mutex<Registry>> = OnceLock::new();
    REGISTRY.get_or_init(|| {
        Mutex::new(Registry {
            plugins: BTreeMap::new(),
            rev: 0,
            calls: Calls::new("ui"),
        })
    })
}

/// A lowercase word: a letter, then letters, digits, `-`, or `_`, at most 64.
fn word(text: &str) -> bool {
    text.len() <= 64
        && text.starts_with(|c: char| c.is_ascii_lowercase())
        && text
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
}

fn text(value: &Value, field: &str, max: usize) -> Result<Option<String>> {
    match &value[field] {
        Value::Null => Ok(None),
        Value::String(text) => {
            ensure!(
                text.chars().count() <= max && !text.chars().any(char::is_control),
                "{field}: at most {max} characters, one line"
            );
            Ok(Some(text.clone()))
        }
        _ => bail!("{field} is text"),
    }
}

/// What a click does: one of `page`, `navigate`, `action` (with `args`),
/// or `filter`, kept as given once checked.
fn check_on(on: &Value) -> Result<()> {
    let on = on.as_object().context("on is an object")?;
    let kinds: Vec<&String> = on.keys().filter(|key| *key != "args").collect();
    ensure!(
        kinds.len() == 1,
        "on names one of page, navigate, action, filter"
    );
    match kinds[0].as_str() {
        "page" | "action" => ensure!(
            on[kinds[0]].as_str().is_some_and(word),
            "on.{} is a lowercase word",
            kinds[0]
        ),
        "navigate" => {
            let route = on["navigate"]
                .as_object()
                .context("on.navigate is an object")?;
            ensure!(
                route.len() == 1 && route.keys().all(|key| word(key)),
                "on.navigate names one route"
            );
            ensure!(
                route.values().all(Value::is_object),
                "on.navigate's route takes an object"
            );
        }
        "filter" => {
            let facets = on["filter"].as_object().context("on.filter is an object")?;
            for (facet, values) in facets {
                ensure!(word(facet), "on.filter's facets are lowercase words");
                ensure!(
                    values
                        .as_array()
                        .is_some_and(|values| values.iter().all(Value::is_string)),
                    "on.filter's values are lists of text"
                );
            }
        }
        other => bail!("on: unknown kind {other}"),
    }
    if let Some(args) = on.get("args") {
        ensure!(
            on.contains_key("action") && args.is_object(),
            "on.args is an object, with an action"
        );
        ensure!(args.to_string().len() <= MAX_ARGS, "on.args: at most 4 KiB");
    }
    let size = serde_json::to_string(on)?.len();
    ensure!(size <= MAX_ARGS + 1024, "on: too large");
    Ok(())
}

/// A contribution with its known fields only.
fn contribution(value: &Value) -> Result<Value> {
    ensure!(value.is_object(), "A contribution is an object");
    let id = value["id"]
        .as_str()
        .filter(|id| word(id))
        .context("A contribution's id is a lowercase word")?;
    let slot = value["slot"]
        .as_str()
        .filter(|slot| word(slot))
        .context("A contribution's slot is a lowercase word")?;
    let mut out = Map::new();
    out.insert("id".into(), json!(id));
    out.insert("slot".into(), json!(slot));
    out.insert(
        "label".into(),
        json!(text(value, "label", 64)?.context("A contribution has a label")?),
    );
    if let Some(symbol) = value["icon"]["symbol"].as_str() {
        ensure!(word(symbol), "icon.symbol is a lowercase word");
        out.insert("icon".into(), json!({"symbol": symbol}));
    }
    if !value["badge"].is_null() {
        let badge = value["badge"].as_u64().context("badge is a count")?;
        out.insert("badge".into(), json!(badge.min(9999)));
    }
    if value["home"] == true {
        ensure!(slot == "nav", "Only a nav contribution is a home");
        out.insert("home".into(), json!(true));
    }
    if !value["modes"].is_null() {
        let modes: Vec<&str> = value["modes"]
            .as_array()
            .context("modes is a list")?
            .iter()
            .map(|mode| mode.as_str().filter(|mode| MODES.contains(mode)))
            .collect::<Option<_>>()
            .context("modes are simple or advanced")?;
        out.insert("modes".into(), json!(modes));
    }
    if !value["order"].is_null() {
        out.insert(
            "order".into(),
            json!(value["order"].as_i64().context("order is a number")?),
        );
    }
    if let Some(live) = value["when"]["live"].as_bool() {
        out.insert("when".into(), json!({"live": live}));
    }
    check_on(&value["on"])?;
    out.insert("on".into(), value["on"].clone());
    Ok(Value::Object(out))
}

fn keys(node: &Value, field: &str) -> Vec<String> {
    node[field]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|key| key.as_str().map(str::to_owned))
        .collect()
}

/// A page, checked: bounds, a known root, children and other key lists
/// naming nodes that exist, and every `on` well formed. Node kinds and
/// fields are open: the apps skip what they don't know.
fn page(params: &Value) -> Result<Page> {
    let title = text(params, "title", 200)?.unwrap_or_default();
    let root = params["root"]
        .as_str()
        .context("A page names its root")?
        .to_owned();
    let nodes = params["nodes"]
        .as_object()
        .context("A page's nodes are an object")?;
    ensure!(
        nodes.len() <= MAX_NODES,
        "A page has at most {MAX_NODES} nodes"
    );
    ensure!(nodes.contains_key(&root), "The root is not among the nodes");
    let mut size = 0;
    for (key, node) in nodes {
        ensure!(
            !key.is_empty() && key.len() <= MAX_KEY && !key.chars().any(char::is_control),
            "Node keys are 1 to {MAX_KEY} bytes, one line"
        );
        ensure!(
            node["kind"].as_str().is_some_and(word),
            "Node {key} has no kind"
        );
        let length = serde_json::to_string(node)?.len();
        ensure!(length <= MAX_NODE, "Node {key} is over 16 KiB");
        size += length + key.len();
        for field in ["children", "footer", "trailing"] {
            for child in keys(node, field) {
                ensure!(
                    nodes.contains_key(&child),
                    "Node {key} names {child}, which is not a node"
                );
            }
        }
        if !node["on"].is_null() {
            check_on(&node["on"]).with_context(|| format!("Node {key}"))?;
        }
        for action in node["actions"].as_array().into_iter().flatten() {
            check_on(&action["on"]).with_context(|| format!("Node {key}'s actions"))?;
        }
    }
    ensure!(size <= MAX_PAGE, "A page is at most 2 MiB");
    Ok(Page {
        rev: 0,
        title,
        root,
        nodes: nodes.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
    })
}

fn published<'a>(registry: &'a mut Registry, connection: u64, plugin: &str) -> &'a mut Published {
    let entry = registry
        .plugins
        .entry(plugin.to_owned())
        .or_insert_with(|| Published {
            connection,
            contributions: Vec::new(),
            pages: BTreeMap::new(),
        });
    // A restarted plugin's new connection takes over what the old one left.
    if entry.connection != connection {
        entry.connection = connection;
        entry.contributions.clear();
        entry.pages.clear();
    }
    entry
}

/// Replaces a plugin's contributions; whether they changed.
pub fn set_contributions(connection: u64, plugin: &str, list: &Value) -> Result<bool> {
    let list = list.as_array().context("contributions is a list")?;
    ensure!(
        list.len() <= MAX_CONTRIBUTIONS,
        "A plugin makes at most {MAX_CONTRIBUTIONS} contributions"
    );
    let checked = list.iter().map(contribution).collect::<Result<Vec<_>>>()?;
    let mut ids: Vec<&str> = checked.iter().filter_map(|c| c["id"].as_str()).collect();
    ids.sort_unstable();
    ids.dedup();
    ensure!(ids.len() == checked.len(), "Contribution ids repeat");
    let mut registry = registry().lock().unwrap();
    let published = published(&mut registry, connection, plugin);
    let changed = published.contributions != checked;
    published.contributions = checked;
    Ok(changed)
}

/// Replaces one of a plugin's pages; whether it changed.
pub fn set_page(connection: u64, plugin: &str, params: &Value) -> Result<bool> {
    let id = params["page"]
        .as_str()
        .filter(|id| word(id))
        .context("A page's id is a lowercase word")?;
    let mut new = page(params)?;
    let mut registry = registry().lock().unwrap();
    let next = registry.rev + 1;
    let published = published(&mut registry, connection, plugin);
    ensure!(
        published.pages.contains_key(id) || published.pages.len() < MAX_PAGES,
        "A plugin has at most {MAX_PAGES} pages"
    );
    let changed = match published.pages.get_mut(id) {
        Some(held) => match diff(&held.page, &new, next) {
            Some(patch) => {
                let base = held.page.rev;
                new.rev = next;
                held.page = new;
                held.log.push_back((base, patch));
                if held.log.len() > MAX_LOG {
                    held.log.pop_front();
                }
                true
            }
            None => false,
        },
        None => {
            new.rev = next;
            published.pages.insert(
                id.to_owned(),
                Held {
                    page: new,
                    log: VecDeque::new(),
                },
            );
            true
        }
    };
    if changed {
        registry.rev = next;
    }
    Ok(changed)
}

/// Removes one of a plugin's pages; whether it had it.
pub fn remove_page(connection: u64, plugin: &str, page: &str) -> bool {
    let mut registry = registry().lock().unwrap();
    registry
        .plugins
        .get_mut(plugin)
        .filter(|published| published.connection == connection)
        .is_some_and(|published| published.pages.remove(page).is_some())
}

/// A plugin's connection ended: what it published goes, and its calls fail.
/// The plugin's name when it had published anything.
pub fn forget(connection: u64) -> Option<String> {
    let mut registry = registry().lock().unwrap();
    registry
        .calls
        .forget(connection, "ui_gone: its plugin stopped");
    let plugin = registry
        .plugins
        .iter()
        .find(|(_, published)| published.connection == connection)
        .map(|(plugin, _)| plugin.clone())?;
    registry.plugins.remove(&plugin);
    Some(plugin)
}

/// Every contribution, each with its plugin, by slot, order, plugin, id.
pub fn contributions() -> Value {
    let registry = registry().lock().unwrap();
    let mut all: Vec<Value> = registry
        .plugins
        .iter()
        .flat_map(|(plugin, published)| {
            published.contributions.iter().map(move |contribution| {
                let mut contribution = contribution.clone();
                contribution["plugin"] = json!(plugin);
                contribution
            })
        })
        .collect();
    all.sort_by(|a, b| {
        let key = |c: &Value| {
            (
                c["slot"].as_str().unwrap_or_default().to_owned(),
                c["order"].as_i64().unwrap_or(0),
                c["plugin"].as_str().unwrap_or_default().to_owned(),
                c["id"].as_str().unwrap_or_default().to_owned(),
            )
        };
        key(a).cmp(&key(b))
    });
    json!({"version": VERSION, "contributions": all})
}

/// A page: the patches since `since` when the log still reaches it, else
/// the whole page.
pub fn read_page(plugin: &str, page: &str, since: Option<u64>) -> Result<Value> {
    let registry = registry().lock().unwrap();
    let held = registry
        .plugins
        .get(plugin)
        .and_then(|published| published.pages.get(page))
        .with_context(|| format!("ui_page_unknown: {plugin} has no page {page}"))?;
    if let Some(since) = since {
        if since == held.page.rev {
            return Ok(json!({"rev": since, "patches": []}));
        }
        if let Some(start) = held.log.iter().position(|(base, _)| *base == since) {
            let patches: Vec<&Patch> = held
                .log
                .iter()
                .skip(start)
                .map(|(_, patch)| patch)
                .collect();
            return Ok(json!({"rev": held.page.rev, "patches": patches}));
        }
    }
    Ok(json!({
        "rev": held.page.rev,
        "title": held.page.title,
        "root": held.page.root,
        "nodes": held.page.nodes,
    }))
}

/// Starts an action: the node's published `on.action` and `args`, sent to
/// its plugin with the caller's `context`. `item` picks one of a node's
/// `actions`.
pub fn begin(params: &Value) -> Result<(u64, String, Answer)> {
    let plugin = params["plugin"]
        .as_str()
        .context("ui_call names a plugin")?;
    let node = params["node"].as_str().context("ui_call names a node")?;
    let page = params["page"].as_str();
    let context = match &params["context"] {
        Value::Null => json!({}),
        context @ Value::Object(_) => context.clone(),
        _ => bail!("ui_call context is an object"),
    };
    ensure!(
        context.to_string().len() <= MAX_ARGS,
        "ui_call context: at most 4 KiB"
    );
    let mut registry = registry().lock().unwrap();
    let published = registry
        .plugins
        .get(plugin)
        .with_context(|| format!("ui_unknown: no plugin {plugin} publishes UI"))?;
    let owner = published.connection;
    let found = match page {
        None => published
            .contributions
            .iter()
            .find(|contribution| contribution["id"] == node)
            .cloned(),
        Some(page) => published
            .pages
            .get(page)
            .and_then(|held| held.page.nodes.get(node))
            .cloned(),
    }
    .with_context(|| format!("ui_unknown: no node {node}"))?;
    let on = match params["item"].as_u64() {
        Some(item) => found["actions"][usize::try_from(item)?]["on"].clone(),
        None => found["on"].clone(),
    };
    let action = on["action"]
        .as_str()
        .with_context(|| format!("ui_unknown: {node} calls no action"))?
        .to_owned();
    let args = on.get("args").cloned().unwrap_or_else(|| json!({}));
    let busy = format!(
        "{}\n{}\n{node}\n{}",
        plugin,
        page.unwrap_or_default(),
        params["item"]
    );
    let (call, answer) = registry.calls.begin(
        owner,
        busy,
        json!({"page": page, "node": node, "action": action, "args": args, "context": context}),
        &format!("doing {action}"),
    )?;
    Ok((call, plugin.to_owned(), answer))
}

/// The owning plugin reads an action announced to it.
pub fn take(connection: u64, call: u64) -> Result<Value> {
    registry().lock().unwrap().calls.take(connection, call)
}

/// The owning plugin answers an action it read.
pub fn reply(connection: u64, call: u64, result: Result<Value, String>) -> Result<()> {
    registry()
        .lock()
        .unwrap()
        .calls
        .reply(connection, call, result)
}

/// Waits for an action's answer; past [`CALL_TIME`] it is dropped.
pub fn wait(call: u64, answer: &Answer) -> Result<Value> {
    crate::plugin_calls::wait(
        answer,
        CALL_TIME,
        || registry().lock().unwrap().calls.abandon(call),
        "ui_timeout: the plugin did not answer in time; nothing was resent",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    // The registry is one per process: each test uses its own plugin names
    // and connection numbers.

    fn lanes(cards: [&[&str]; 2]) -> Value {
        let mut nodes = json!({
            "top": {"kind": "lanes", "children": ["a", "b"]},
            "a": {"kind": "lane", "children": cards[0]},
            "b": {"kind": "lane", "children": cards[1]},
        });
        for card in cards.iter().flat_map(|lane| lane.iter()) {
            nodes[*card] = json!({"kind": "agent", "agent": {"title": card},
                "actions": [{"label": "Note", "on": {"action": "note", "args": {"card": card}}}]});
        }
        json!({"page": "board", "title": "Board", "root": "top", "nodes": nodes})
    }

    #[test]
    fn pages_are_checked_and_patched_by_key() {
        assert!(
            set_page(
                901,
                "p-one",
                &json!({"page": "x", "root": "missing", "nodes": {}})
            )
            .is_err()
        );
        let error = set_page(
            901,
            "p-one",
            &json!({"page": "x", "root": "r",
            "nodes": {"r": {"kind": "stack", "children": ["nope"]}}}),
        )
        .unwrap_err();
        assert!(error.to_string().contains("nope"), "{error}");
        let error = set_page(
            901,
            "p-one",
            &json!({"page": "x", "root": "r",
            "nodes": {"r": {"kind": "button", "on": {"navigate": "home"}}}}),
        )
        .unwrap_err();
        assert!(format!("{error:#}").contains("navigate"), "{error:#}");

        assert!(set_page(901, "p-one", &lanes([&["c1"], &[]])).unwrap());
        let first = read_page("p-one", "board", None).unwrap();
        let rev = first["rev"].as_u64().unwrap();
        assert!(!set_page(901, "p-one", &lanes([&["c1"], &[]])).unwrap());
        assert!(set_page(901, "p-one", &lanes([&[], &["c1"]])).unwrap());
        let since = read_page("p-one", "board", Some(rev)).unwrap();
        let patches = since["patches"].as_array().unwrap();
        assert_eq!(patches.len(), 1);
        let set = patches[0]["set"].as_object().unwrap();
        assert_eq!(set.keys().collect::<Vec<_>>(), ["a", "b"]);
        let now = since["rev"].as_u64().unwrap();
        assert!(now > rev);
        assert_eq!(
            read_page("p-one", "board", Some(now)).unwrap()["patches"],
            json!([])
        );
        assert!(read_page("p-one", "board", Some(rev - 1)).unwrap()["nodes"].is_object());
        assert_eq!(forget(901).as_deref(), Some("p-one"));
        assert!(read_page("p-one", "board", None).is_err());
    }

    #[test]
    fn actions_carry_what_the_plugin_published_and_end_with_it() {
        set_contributions(902, "p-two", &json!([
            {"id": "note", "slot": "chat_menu", "label": "Add note", "on": {"action": "note", "args": {"kind": "menu"}}, "secret": 1},
            {"id": "home", "slot": "nav", "label": "Board", "home": true, "on": {"page": "board"}},
        ]))
        .unwrap();
        let listed = contributions();
        let listed = listed["contributions"].as_array().unwrap();
        let note = listed.iter().find(|c| c["id"] == "note").unwrap();
        assert!(note.get("secret").is_none());
        assert_eq!(note["plugin"], "p-two");
        assert!(set_contributions(902, "p-two", &json!([{"id": "x", "slot": "chat_menu", "label": "X", "home": true, "on": {"page": "p"}}])).is_err());

        let (call, plugin, answer) = begin(&json!({"plugin": "p-two", "node": "note",
            "context": {"topic": "t1"}, "args": {"forged": true}}))
        .unwrap();
        assert_eq!(plugin, "p-two");
        let taken = take(902, call).unwrap();
        assert_eq!(taken["action"], "note");
        assert_eq!(taken["args"], json!({"kind": "menu"}));
        assert_eq!(taken["context"], json!({"topic": "t1"}));
        reply(902, call, Ok(json!({"notice": "Noted"}))).unwrap();
        assert_eq!(wait(call, &answer).unwrap(), json!({"notice": "Noted"}));

        set_page(902, "p-two", &lanes([&["c9"], &[]])).unwrap();
        assert!(begin(&json!({"plugin": "p-two", "page": "board", "node": "a"})).is_err());
        let (call, _, answer) =
            begin(&json!({"plugin": "p-two", "page": "board", "node": "c9", "item": 0})).unwrap();
        assert_eq!(take(902, call).unwrap()["args"], json!({"card": "c9"}));
        forget(902);
        assert!(
            wait(call, &answer)
                .unwrap_err()
                .to_string()
                .starts_with("ui_gone")
        );
        assert!(begin(&json!({"plugin": "p-two", "node": "note"})).is_err());
    }
}
