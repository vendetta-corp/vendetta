//! Plugin UI (docs/dev/plugin-ui.md, docs/protocol.md "Plugin UI"): what
//! supervised plugins put into the apps as data: contributions to slots and
//! pages of keyed nodes. The worker checks and bounds them, keeps each page's
//! patches by revision, and carries actions from the apps to the plugin that
//! published the node, with the arguments it published.

use crate::calls::Calls;
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Map, Value, json};
use std::{
    collections::{BTreeMap, VecDeque},
    sync::{Mutex, OnceLock, mpsc::Receiver},
    time::Duration,
};
use vendetta_kit::ui::{self, Page, Patch, VERSION};
use vendetta_protocol::rpc::ui::{ContributionList, PagePatches, PageRead};

const MAX_CONTRIBUTIONS: usize = 16;
const MAX_PAGES: usize = 8;
/// Pages a plugin builds on request, besides its others.
const MAX_ON_DEMAND: usize = 32;
const MAX_PREFIXES: usize = 8;
const MAX_URL: usize = 2000;
/// The most a plugin command's arguments carry.
const MAX_COMMAND_ARGS: usize = 64 * 1024;
const MAX_NODES: usize = 4000;
const MAX_NODE: usize = 16 * 1024;
const MAX_PAGE: usize = 2 * 1024 * 1024;
const MAX_KEY: usize = 200;
const MAX_ARGS: usize = 4 * 1024;
const MAX_LOG: usize = 64;
/// Where an action's answer comes.
pub(crate) type Answer = Receiver<Result<Value, String>>;
/// How long an action waits for its plugin.
pub(crate) const CALL_TIME: Duration = Duration::from_secs(10);
/// How long a `new_project` source's list waits: a search can be slow.
pub(crate) const LIST_TIME: Duration = Duration::from_secs(30);
/// The name the worker publishes its own UI under; no plugin may take it.
pub const WORKER: &str = "vendetta";
/// The worker's own "connection", which no socket ever has.
const WORKER_CONNECTION: u64 = u64::MAX;
/// How long a plugin command waits for its plugin.
pub const COMMAND_TIME: Duration = Duration::from_secs(30);
/// How long opening a page built on request waits for it.
pub const WANTED_TIME: Duration = Duration::from_secs(8);
const MODES: [&str; 2] = ["simple", "advanced"];

/// A page as the worker keeps it: each node as its JSON text. As a value
/// tree every JSON object takes a map leaf of ~640 bytes, however few its
/// fields, so a page of thousands of small nodes took megabytes; its text is
/// a fraction of that. Nodes compare as text (serde_json's maps are sorted,
/// so equal nodes write equal text) and turn back into values when read.
struct Kept {
    rev: u64,
    title: String,
    root: String,
    nodes: BTreeMap<Box<str>, Box<str>>,
}

impl Kept {
    fn of(page: &Page) -> Self {
        Self {
            rev: page.rev,
            title: page.title.clone(),
            root: page.root.clone(),
            nodes: page
                .nodes
                .iter()
                .map(|(key, node)| (key.as_str().into(), text_of(node)))
                .collect(),
        }
    }

    fn node(&self, key: &str) -> Option<Value> {
        self.nodes.get(key).map(|text| value_of(text))
    }

    fn nodes(&self) -> Map<String, Value> {
        self.nodes
            .iter()
            .map(|(key, text)| (key.to_string(), value_of(text)))
            .collect()
    }

    /// The patch from this page to `new`, numbered `rev`, as [`diff`] makes it.
    fn diff(&self, new: &Kept, rev: u64) -> Option<KeptPatch> {
        let mut set = BTreeMap::new();
        for (key, node) in &new.nodes {
            if self.nodes.get(key) != Some(node) {
                set.insert(key.clone(), Some(node.clone()));
            }
        }
        for key in self.nodes.keys() {
            if !new.nodes.contains_key(key) {
                set.insert(key.clone(), None);
            }
        }
        let root = (self.root != new.root).then(|| new.root.clone());
        let title = (self.title != new.title).then(|| new.title.clone());
        (!set.is_empty() || root.is_some() || title.is_some()).then_some(KeptPatch {
            rev,
            set,
            root,
            title,
        })
    }
}

/// A [`Patch`] as [`Kept`] keeps it: each node set as text, or removed.
struct KeptPatch {
    rev: u64,
    set: BTreeMap<Box<str>, Option<Box<str>>>,
    root: Option<String>,
    title: Option<String>,
}

impl KeptPatch {
    fn patch(&self) -> Patch {
        Patch {
            rev: self.rev,
            set: self
                .set
                .iter()
                .map(|(key, node)| {
                    (
                        key.to_string(),
                        node.as_deref().map_or(Value::Null, value_of),
                    )
                })
                .collect(),
            root: self.root.clone(),
            title: self.title.clone(),
        }
    }
}

fn text_of(node: &Value) -> Box<str> {
    serde_json::to_string(node)
        .unwrap_or_default()
        .into_boxed_str()
}

/// A node written by [`text_of`] reads back whole.
fn value_of(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or(Value::Null)
}

/// A page as published, with the patches that led to it.
struct Held {
    page: Kept,
    /// Each patch with the revision it applies to, oldest first.
    log: VecDeque<(u64, KeptPatch)>,
    /// How many times its plugin set it, changed or not.
    sets: u64,
}

/// One plugin's contributions and pages, on the connection that published
/// them.
struct Published {
    connection: u64,
    contributions: Vec<Value>,
    /// Page id prefixes it builds on request.
    on_demand: Vec<String>,
    /// Those of `on_demand` built again on each whole read.
    fresh: Vec<String>,
    pages: BTreeMap<String, Held>,
}

impl Published {
    fn builds(&self, page: &str) -> bool {
        self.on_demand.iter().any(|prefix| page.starts_with(prefix))
    }
}

struct Registry {
    plugins: BTreeMap<String, Published>,
    /// Revisions count across every page, so a republished page never
    /// repeats one.
    rev: u64,
    calls: Calls,
    commands: u64,
}

fn registry() -> &'static Mutex<Registry> {
    vendetta_instance::instance_local! {
        static REGISTRY: OnceLock<Mutex<Registry>> = OnceLock::new();
    }
    REGISTRY.get_or_init(|| {
        Mutex::new(Registry {
            plugins: BTreeMap::new(),
            rev: 0,
            calls: Calls::new("ui"),
            commands: 0,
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
/// `filter`, `url`, or `copy`, kept as given once checked.
fn check_on(on: &Value) -> Result<()> {
    let on = on.as_object().context("on is an object")?;
    let kinds: Vec<&String> = on.keys().filter(|key| *key != "args").collect();
    ensure!(
        kinds.len() == 1,
        "on names one of page, navigate, action, filter, url, copy"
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
        "url" => {
            let url = on["url"].as_str().context("on.url is text")?;
            ensure!(
                url.len() <= MAX_URL
                    && url.starts_with("https://")
                    && url.len() > "https://".len()
                    && !url.chars().any(|c| c.is_control() || c.is_whitespace()),
                "on.url is an https link of at most {MAX_URL} characters"
            );
        }
        "copy" => {
            let copy = on["copy"].as_str().context("on.copy is text")?;
            ensure!(
                !copy.is_empty() && copy.len() <= MAX_ARGS,
                "on.copy is text of 1 byte to 4 KiB"
            );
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

/// A question asked before a click acts: `{title?, text, note?, cancel?,
/// choices: [{label, style?, on?}]}`, each choice's `on` checked as a click's.
fn check_ask(ask: &Value) -> Result<()> {
    ensure!(ask.is_object(), "ask is an object");
    text(ask, "title", 120)?;
    text(ask, "text", 400)?.context("ask has text")?;
    text(ask, "note", 400)?;
    text(ask, "cancel", 40)?;
    let choices = ask["choices"].as_array().context("ask has choices")?;
    ensure!((1..=4).contains(&choices.len()), "ask has 1 to 4 choices");
    for choice in choices {
        text(choice, "label", 40)?.context("A choice has a label")?;
        if !choice["on"].is_null() {
            check_on(&choice["on"]).context("A choice's on")?;
        }
    }
    // A field's prefill, bounded as what it sends; a kind added later is
    // the apps' to skip.
    for field in ask["fields"].as_array().into_iter().flatten() {
        let value = &field["value"];
        match field["kind"].as_str() {
            Some("toggle") => ensure!(
                value.is_null() || value.is_boolean(),
                "A switch's value is true or false"
            ),
            None | Some("multiline") if !value.is_null() => {
                let multiline = field["kind"] == "multiline";
                ensure!(
                    value
                        .as_str()
                        .is_some_and(|text| ui::field_text(text, multiline)),
                    "A field's value: at most {} characters{}",
                    if multiline {
                        ui::MULTILINE_MAX
                    } else {
                        ui::FIELD_MAX
                    },
                    if multiline { "" } else { ", one line" }
                );
            }
            _ => {}
        }
    }
    Ok(())
}

/// The bytes of a node's `multiline` prefills, which its 16 KiB leaves out.
fn multiline_values(node: &Value) -> usize {
    std::iter::once(&node["ask"])
        .chain(
            node["actions"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|action| &action["ask"]),
        )
        .flat_map(|ask| ask["fields"].as_array().into_iter().flatten())
        .filter(|field| field["kind"] == "multiline")
        .filter_map(|field| field["value"].as_str())
        .map(|text| serde_json::to_string(text).map_or(0, |json| json.len()))
        .sum()
}

/// A call's `context.fields`: `{ID: text}`, each fitting its field as the
/// node's `ask` declares it; the rest of the context at most 4 KiB.
fn check_context(context: &Value, ask: &Value) -> Result<()> {
    let mut rest = context.clone();
    let fields = rest.as_object_mut().and_then(|rest| rest.remove("fields"));
    ensure!(
        rest.to_string().len() <= MAX_ARGS,
        "ui_call context: at most 4 KiB"
    );
    let Some(fields) = fields else {
        return Ok(());
    };
    let fields = fields
        .as_object()
        .context("ui_call context.fields is an object")?;
    ensure!(fields.len() <= 4, "context.fields: at most 4");
    let multiline = ui::multiline_fields(ask);
    for (id, text) in fields {
        let multiline = multiline.contains(id);
        ensure!(
            text.as_str()
                .is_some_and(|text| ui::field_text(text, multiline)),
            "context.fields.{id}: at most {} characters{}",
            if multiline {
                ui::MULTILINE_MAX
            } else {
                ui::FIELD_MAX
            },
            if multiline { "" } else { ", one line" }
        );
    }
    Ok(())
}

/// The tones a contribution's status may take.
const TONES: &[&str] = &["ask", "alarm", "ok", "accent", "muted"];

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
    if !value["status"].is_null() {
        ensure!(slot == "nav", "Only a nav contribution has a status");
        let status = &value["status"];
        let text = text(status, "text", 12)?.context("status has text")?;
        let mut kept = json!({"text": text});
        if let Some(tone) = status["tone"].as_str() {
            ensure!(TONES.contains(&tone), "status.tone is a tone");
            kept["tone"] = json!(tone);
        }
        out.insert("status".into(), kept);
    }
    if !value["key"].is_null() {
        ensure!(slot == "nav", "Only a nav contribution has a key");
        let key = value["key"]
            .as_str()
            .filter(|key| key.len() == 1 && key.bytes().all(|b| b.is_ascii_lowercase()))
            .context("key is one lowercase letter")?;
        out.insert("key".into(), json!(key));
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
    if value["inline"] == true {
        ensure!(
            slot == "people",
            "Only a people contribution is drawn inline"
        );
        out.insert("inline".into(), json!(true));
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
        ensure!(
            length - multiline_values(node) <= MAX_NODE,
            "Node {key} is over 16 KiB"
        );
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
        if !node["ask"].is_null() {
            check_ask(&node["ask"]).with_context(|| format!("Node {key}'s ask"))?;
        }
        for action in node["actions"].as_array().into_iter().flatten() {
            check_on(&action["on"]).with_context(|| format!("Node {key}'s actions"))?;
            if !action["ask"].is_null() {
                check_ask(&action["ask"]).with_context(|| format!("Node {key}'s actions"))?;
            }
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
            on_demand: Vec::new(),
            fresh: Vec::new(),
            pages: BTreeMap::new(),
        });
    // A restarted plugin's new connection takes over what the old one left.
    if entry.connection != connection {
        entry.connection = connection;
        entry.contributions.clear();
        entry.on_demand.clear();
        entry.fresh.clear();
        entry.pages.clear();
    }
    entry
}

/// Page id prefixes, checked: lowercase words, each with a `-` or `_` after.
fn prefixes(value: &Value, field: &str) -> Result<Vec<String>> {
    let prefixes: Vec<String> = match value {
        Value::Null => Vec::new(),
        Value::Array(prefixes) => prefixes
            .iter()
            .map(|prefix| {
                prefix
                    .as_str()
                    .filter(|prefix| {
                        prefix.len() <= 32
                            && word(prefix.trim_end_matches(['-', '_']))
                            && !prefix.is_empty()
                    })
                    .map(str::to_owned)
                    .with_context(|| format!("{field} prefixes are lowercase words"))
            })
            .collect::<Result<_>>()?,
        _ => bail!("{field} is a list"),
    };
    ensure!(
        prefixes.len() <= MAX_PREFIXES,
        "A plugin builds pages of at most {MAX_PREFIXES} prefixes"
    );
    Ok(prefixes)
}

fn prefixes_of(value: &Value) -> Result<Vec<String>> {
    prefixes(value, "fresh")
}

/// Replaces a plugin's contributions and the page prefixes it builds on
/// request, `fresh` those built again on each whole read; whether the
/// contributions changed.
pub fn set_contributions(
    connection: u64,
    plugin: &str,
    list: &Value,
    on_demand: &Value,
    fresh: &Value,
) -> Result<bool> {
    let prefixes = prefixes(on_demand, "on_demand")?;
    let fresh = prefixes_of(fresh)?;
    ensure!(
        fresh.iter().all(|f| prefixes.contains(f)),
        "fresh prefixes are among on_demand's"
    );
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
    published.on_demand = prefixes;
    published.fresh = fresh;
    Ok(changed)
}

/// Replaces one of a plugin's pages; whether it changed.
pub fn set_page(connection: u64, plugin: &str, params: &Value) -> Result<bool> {
    let id = params["page"]
        .as_str()
        .filter(|id| word(id))
        .context("A page's id is a lowercase word")?;
    let new = page(params)?;
    let mut registry = registry().lock().unwrap();
    let next = registry.rev + 1;
    let published = published(&mut registry, connection, plugin);
    if !published.pages.contains_key(id) {
        let on_demand = published.builds(id);
        let held = published
            .pages
            .keys()
            .filter(|page| published.builds(page) == on_demand)
            .count();
        if on_demand {
            ensure!(
                held < MAX_ON_DEMAND,
                "A plugin has at most {MAX_ON_DEMAND} pages on request: remove one first"
            );
        } else {
            ensure!(held < MAX_PAGES, "A plugin has at most {MAX_PAGES} pages");
        }
    }
    let mut new = Kept::of(&new);
    let changed = match published.pages.get_mut(id) {
        Some(held) => {
            held.sets += 1;
            match held.page.diff(&new, next) {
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
            }
        }
        None => {
            new.rev = next;
            published.pages.insert(
                id.to_owned(),
                Held {
                    page: new,
                    log: VecDeque::new(),
                    sets: 1,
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
pub fn contributions() -> ContributionList {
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
    ContributionList {
        version: VERSION,
        // Each checked by `contribution`, so each reads back.
        contributions: all
            .into_iter()
            .filter_map(|contribution| serde_json::from_value(contribution).ok())
            .collect(),
    }
}

/// A page: the patches since `since` when the log still reaches it, else
/// the whole page.
pub fn read_page(plugin: &str, page: &str, since: Option<u64>) -> Result<PageRead> {
    let registry = registry().lock().unwrap();
    let held = registry
        .plugins
        .get(plugin)
        .and_then(|published| published.pages.get(page))
        .with_context(|| format!("ui_page_unknown: {plugin} has no page {page}"))?;
    if let Some(since) = since {
        if since == held.page.rev {
            return Ok(PageRead::Patches(PagePatches {
                rev: since,
                patches: Vec::new(),
            }));
        }
        if let Some(start) = held.log.iter().position(|(base, _)| *base == since) {
            let patches: Vec<Patch> = held
                .log
                .iter()
                .skip(start)
                .map(|(_, patch)| patch.patch())
                .collect();
            return Ok(PageRead::Patches(PagePatches {
                rev: held.page.rev,
                patches,
            }));
        }
    }
    Ok(PageRead::Whole(Page {
        rev: held.page.rev,
        title: held.page.title.clone(),
        root: held.page.root.clone(),
        nodes: held.page.nodes().into_iter().collect(),
    }))
}

/// The worker's own contributions and pages, as a plugin's would be,
/// replacing what it published before; whether anything changed. Its nodes
/// call no action.
pub fn publish_worker(
    contributions: &Value,
    on_demand: &Value,
    pages: &[(String, Value)],
) -> Result<bool> {
    // Pages first: a contribution never names a page not there yet.
    let mut changed = false;
    for (id, page) in pages {
        let mut params = page.clone();
        params["page"] = json!(id);
        changed |= set_page(WORKER_CONNECTION, WORKER, &params)?;
    }
    changed |= set_contributions(
        WORKER_CONNECTION,
        WORKER,
        contributions,
        on_demand,
        &Value::Null,
    )?;
    let mut registry = registry().lock().unwrap();
    if let Some(published) = registry.plugins.get_mut(WORKER) {
        let before = published.pages.len();
        published
            .pages
            .retain(|id, _| pages.iter().any(|(page, _)| page == id));
        changed |= published.pages.len() != before;
        if published.contributions.is_empty() && published.pages.is_empty() {
            registry.plugins.remove(WORKER);
        }
    }
    Ok(changed)
}

/// Each plugin's (not the worker's) `connections` contribution with the
/// `provider` node of its page, as `(contribution id, node)`: what a person
/// connected, as the admin may see it.
pub fn connected_providers() -> Vec<(String, Value)> {
    let registry = registry().lock().unwrap();
    let mut found = Vec::new();
    for (plugin, published) in &registry.plugins {
        if plugin == WORKER {
            continue;
        }
        for contribution in &published.contributions {
            let (Some(id), Some(page)) = (
                contribution["id"].as_str(),
                contribution["on"]["page"].as_str(),
            ) else {
                continue;
            };
            if contribution["slot"] != "connections" {
                continue;
            }
            let Some(held) = published.pages.get(page) else {
                continue;
            };
            let root = held.page.node(&held.page.root);
            let node = root.filter(|node| node["kind"] == "provider").or_else(|| {
                held.page
                    .nodes
                    .values()
                    .map(|text| value_of(text))
                    .find(|node| node["kind"] == "provider")
            });
            if let Some(node) = node {
                found.push((id.to_owned(), node));
            }
        }
    }
    found
}

/// For a published page of one of `plugin`'s `fresh` prefixes: how many
/// times it was set so far, so a reader can wait for the next.
pub fn fresh(plugin: &str, page: &str) -> Option<u64> {
    let registry = registry().lock().unwrap();
    let published = registry.plugins.get(plugin)?;
    if !published
        .fresh
        .iter()
        .any(|prefix| page.starts_with(prefix))
    {
        return None;
    }
    published.pages.get(page).map(|held| held.sets)
}

/// Whether a plugin of that name is connected here and publishes UI.
pub fn runs(plugin: &str) -> bool {
    registry().lock().unwrap().plugins.contains_key(plugin)
}

/// Whether `plugin` builds `page` on request and has not published it.
pub fn wanted(plugin: &str, page: &str) -> bool {
    let registry = registry().lock().unwrap();
    registry
        .plugins
        .get(plugin)
        .is_some_and(|published| published.builds(page) && !published.pages.contains_key(page))
}

/// Starts a plugin's own command (`vendetta diff …`): `action` and `args`
/// as its caller gave them, with who the caller is, as the worker found it.
pub fn begin_command(params: &Value, caller: Value) -> Result<(u64, String, Answer)> {
    let plugin = params["plugin"]
        .as_str()
        .context("plugin_call names a plugin")?;
    let action = params["action"]
        .as_str()
        .filter(|action| word(action))
        .context("plugin_call's action is a lowercase word")?;
    let args = match &params["args"] {
        Value::Null => json!({}),
        args @ Value::Object(_) => args.clone(),
        _ => bail!("plugin_call args is an object"),
    };
    ensure!(
        args.to_string().len() <= MAX_COMMAND_ARGS,
        "plugin_call args: at most 64 KiB"
    );
    let mut registry = registry().lock().unwrap();
    let owner = registry
        .plugins
        .get(plugin)
        .with_context(|| format!("ui_unknown: no plugin {plugin} is running"))?
        .connection;
    // Commands run side by side: each is its own busy key.
    registry.commands += 1;
    let busy = format!("{plugin}\ncommand\n{}", registry.commands);
    let (call, answer) = registry.calls.begin(
        owner,
        busy,
        json!({"page": null, "node": null, "action": action, "args": args,
            "context": {}, "caller": caller}),
        &format!("doing {action}"),
    )?;
    Ok((call, plugin.to_owned(), answer))
}

/// Starts an action: the node's published `on.action` and `args`, sent to
/// its plugin with the caller's `context`. `item` picks one of a node's
/// `actions`, `choice` one of its (or that action's) `ask.choices`. The
/// plugin reads who asks as `caller`, as a command's. With how long to wait
/// for it.
pub fn begin(params: &Value, caller: Value) -> Result<(u64, String, Answer, Duration)> {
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
            .and_then(|held| held.page.node(node)),
    }
    .with_context(|| format!("ui_unknown: no node {node}"))?;
    let time = if page.is_none() && found["slot"] == "new_project" {
        LIST_TIME
    } else {
        CALL_TIME
    };
    let picked = match params["item"].as_u64() {
        Some(item) => &found["actions"][usize::try_from(item)?],
        None => &found,
    };
    let on = match params["choice"].as_u64() {
        Some(choice) => picked["ask"]["choices"][usize::try_from(choice)?]["on"].clone(),
        None => picked["on"].clone(),
    };
    check_context(&context, &picked["ask"])?;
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
    // The worker's own nodes it answers itself (`worker_action`).
    ensure!(
        owner != WORKER_CONNECTION,
        "ui_unknown: {node} calls no action"
    );
    let (call, answer) = registry.calls.begin(
        owner,
        busy,
        json!({"page": page, "node": node, "action": action, "args": args, "context": context,
            "caller": caller}),
        &format!("doing {action}"),
    )?;
    Ok((call, plugin.to_owned(), answer, time))
}

/// A `ui_call` on one of the worker's own nodes: its page, and the action
/// and arguments it published, which the worker then runs itself.
pub fn worker_action(params: &Value) -> Result<(String, String, Value)> {
    let node = params["node"].as_str().context("ui_call names a node")?;
    let page = params["page"]
        .as_str()
        .context("ui_unknown: the worker's actions are on its pages")?;
    let registry = registry().lock().unwrap();
    let found = registry
        .plugins
        .get(WORKER)
        .and_then(|published| published.pages.get(page))
        .and_then(|held| held.page.node(node))
        .with_context(|| format!("ui_unknown: no node {node}"))?;
    let picked = match params["item"].as_u64() {
        Some(item) => &found["actions"][usize::try_from(item)?],
        None => &found,
    };
    let on = match params["choice"].as_u64() {
        Some(choice) => &picked["ask"]["choices"][usize::try_from(choice)?]["on"],
        None => &picked["on"],
    };
    if !params["context"].is_null() {
        check_context(&params["context"], &picked["ask"])?;
    }
    let action = on["action"]
        .as_str()
        .with_context(|| format!("ui_unknown: {node} calls no action"))?;
    Ok((
        page.to_owned(),
        action.to_owned(),
        on.get("args").cloned().unwrap_or_else(|| json!({})),
    ))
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

/// Waits for an action's answer; past `time` it is dropped.
pub fn wait(call: u64, answer: &Answer, time: Duration) -> Result<Value> {
    crate::calls::wait(
        answer,
        time,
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
        let read = |since| read_page("p-one", "board", since).map(|read| json!(read));
        let first = read(None).unwrap();
        let rev = first["rev"].as_u64().unwrap();
        assert!(!set_page(901, "p-one", &lanes([&["c1"], &[]])).unwrap());
        assert!(set_page(901, "p-one", &lanes([&[], &["c1"]])).unwrap());
        let since = read(Some(rev)).unwrap();
        let patches = since["patches"].as_array().unwrap();
        assert_eq!(patches.len(), 1);
        let set = patches[0]["set"].as_object().unwrap();
        assert_eq!(set.keys().collect::<Vec<_>>(), ["a", "b"]);
        let now = since["rev"].as_u64().unwrap();
        assert!(now > rev);
        assert_eq!(read(Some(now)).unwrap()["patches"], json!([]));
        assert!(read(Some(rev - 1)).unwrap()["nodes"].is_object());
        assert_eq!(forget(901).as_deref(), Some("p-one"));
        assert!(read_page("p-one", "board", None).is_err());
    }

    #[test]
    fn pages_on_request_links_and_commands() {
        assert!(
            set_contributions(
                903,
                "p-three",
                &json!([]),
                &json!(["Bad prefix"]),
                &Value::Null
            )
            .is_err()
        );
        assert!(
            set_contributions(
                903,
                "p-three",
                &json!([]),
                &json!(["change-"]),
                &json!(["work-"])
            )
            .is_err(),
            "fresh is among on_demand"
        );
        set_contributions(
            903,
            "p-three",
            &json!([]),
            &json!(["change-", "work-"]),
            &json!(["work-"]),
        )
        .unwrap();
        set_page(
            903,
            "p-three",
            &json!({"page": "work-1", "root": "r", "nodes": {"r": {"kind": "text"}}}),
        )
        .unwrap();
        assert_eq!(fresh("p-three", "work-1"), Some(1));
        // Set again unchanged: no new revision, but one more set to wait for.
        assert!(
            !set_page(
                903,
                "p-three",
                &json!({"page": "work-1", "root": "r", "nodes": {"r": {"kind": "text"}}})
            )
            .unwrap()
        );
        assert_eq!(fresh("p-three", "work-1"), Some(2));
        assert_eq!(fresh("p-three", "work-2"), None);
        assert!(remove_page(903, "p-three", "work-1"));
        assert!(wanted("p-three", "change-a1"));
        assert!(!wanted("p-three", "other"));
        assert!(!wanted("p-none", "change-a1"));
        let small = |id: &str| json!({"page": id, "root": "r", "nodes": {"r": {"kind": "text"}}});
        for n in 0..MAX_ON_DEMAND {
            set_page(903, "p-three", &small(&format!("change-{n}"))).unwrap();
        }
        assert!(!wanted("p-three", "change-0"));
        let error = set_page(903, "p-three", &small("change-x")).unwrap_err();
        assert!(error.to_string().contains("on request"), "{error}");
        for n in 0..MAX_PAGES {
            set_page(903, "p-three", &small(&format!("fixed{n}"))).unwrap();
        }
        assert!(set_page(903, "p-three", &small("fixed-more")).is_err());
        assert!(remove_page(903, "p-three", "change-0"));
        set_page(903, "p-three", &small("change-x")).unwrap();

        let link = |url: &str| {
            set_page(
                903,
                "p-three",
                &json!({"page": "fixed0", "root": "r",
                "nodes": {"r": {"kind": "button", "on": {"url": url}}}}),
            )
        };
        assert!(link("https://git.example/o/r/commit/abc").is_ok());
        assert!(link("http://git.example").is_err());
        assert!(link("javascript:alert(1)").is_err());
        assert!(link("https://a b").is_err());
        let copy = |text: Value| {
            set_page(
                903,
                "p-three",
                &json!({"page": "fixed0", "root": "r",
                "nodes": {"r": {"kind": "button", "on": {"copy": text}}}}),
            )
        };
        assert!(copy(json!("https://git.example/o/r/issues/1")).is_ok());
        assert!(copy(json!("two\nlines")).is_ok());
        assert!(copy(json!("")).is_err());
        assert!(copy(json!("x".repeat(MAX_ARGS + 1))).is_err());
        assert!(copy(json!(1)).is_err());

        let caller = json!({"conversation_key": "k1", "cwd": "/w", "owner": false});
        let (call, plugin, answer) = begin_command(
            &json!({"plugin": "p-three", "action": "open", "args": {"title": "T"}}),
            caller.clone(),
        )
        .unwrap();
        assert_eq!(plugin, "p-three");
        // A second command runs beside it.
        let (second, _, _) = begin_command(
            &json!({"plugin": "p-three", "action": "list"}),
            caller.clone(),
        )
        .unwrap();
        let taken = take(903, call).unwrap();
        assert_eq!(taken["action"], "open");
        assert_eq!(taken["caller"], caller);
        assert!(taken["node"].is_null());
        assert_eq!(take(903, second).unwrap()["args"], json!({}));
        reply(903, call, Ok(json!({"id": "c1"}))).unwrap();
        assert_eq!(wait(call, &answer, CALL_TIME).unwrap(), json!({"id": "c1"}));
        assert!(begin_command(&json!({"plugin": "p-three", "action": "Open"}), json!({})).is_err());
        assert!(begin_command(&json!({"plugin": "p-gone", "action": "open"}), json!({})).is_err());
        forget(903);
        assert!(!wanted("p-three", "change-a1"));
    }

    #[test]
    fn a_nav_entry_keeps_its_status_and_key_within_bounds() {
        let kept = contribution(&json!({"id": "resources", "slot": "nav", "label": "Resources",
            "status": {"text": "34%", "tone": "ask", "extra": 1}, "key": "f", "on": {"page": "resources"}}))
        .unwrap();
        assert_eq!(kept["status"], json!({"text": "34%", "tone": "ask"}));
        assert_eq!(kept["key"], "f");
        for bad in [
            json!({"status": {"text": "thirteen char"}}),
            json!({"status": {"text": "1%", "tone": "loud"}}),
            json!({"status": {}}),
            json!({"key": "F"}),
            json!({"key": "fg"}),
            json!({"key": "1"}),
        ] {
            let mut entry = json!({"id": "r", "slot": "nav", "label": "R", "on": {"page": "r"}});
            for (field, value) in bad.as_object().unwrap() {
                entry[field] = value.clone();
            }
            assert!(contribution(&entry).is_err(), "{bad}");
        }
        assert!(contribution(&json!({"id": "r", "slot": "chat_menu", "label": "R", "key": "r", "on": {"page": "r"}})).is_err());
    }

    #[test]
    fn actions_carry_what_the_plugin_published_and_end_with_it() {
        set_contributions(902, "p-two", &json!([
            {"id": "note", "slot": "chat_menu", "label": "Add note", "on": {"action": "note", "args": {"kind": "menu"}}, "secret": 1},
            {"id": "home", "slot": "nav", "label": "Board", "home": true, "on": {"page": "board"}},
        ]), &Value::Null, &Value::Null)
        .unwrap();
        let listed = json!(contributions());
        let listed = listed["contributions"].as_array().unwrap();
        let note = listed.iter().find(|c| c["id"] == "note").unwrap();
        assert!(note.get("secret").is_none());
        assert_eq!(note["plugin"], "p-two");
        assert!(set_contributions(902, "p-two", &json!([{"id": "x", "slot": "chat_menu", "label": "X", "home": true, "on": {"page": "p"}}]), &Value::Null, &Value::Null).is_err());

        let (call, plugin, answer, _) = begin(
            &json!({"plugin": "p-two", "node": "note",
            "context": {"topic": "t1"}, "args": {"forged": true}}),
            json!({"owner": true}),
        )
        .unwrap();
        assert_eq!(plugin, "p-two");
        let taken = take(902, call).unwrap();
        assert_eq!(taken["action"], "note");
        assert_eq!(taken["args"], json!({"kind": "menu"}));
        assert_eq!(taken["context"], json!({"topic": "t1"}));
        reply(902, call, Ok(json!({"notice": "Noted"}))).unwrap();
        assert_eq!(
            wait(call, &answer, CALL_TIME).unwrap(),
            json!({"notice": "Noted"})
        );

        set_page(902, "p-two", &lanes([&["c9"], &[]])).unwrap();
        assert!(
            begin(
                &json!({"plugin": "p-two", "page": "board", "node": "a"}),
                json!({"owner": true})
            )
            .is_err()
        );
        let (call, _, answer, _) = begin(
            &json!({"plugin": "p-two", "page": "board", "node": "c9", "item": 0}),
            json!({"owner": true}),
        )
        .unwrap();
        assert_eq!(take(902, call).unwrap()["args"], json!({"card": "c9"}));
        forget(902);
        assert!(
            wait(call, &answer, CALL_TIME)
                .unwrap_err()
                .to_string()
                .starts_with("ui_gone")
        );
        assert!(
            begin(
                &json!({"plugin": "p-two", "node": "note"}),
                json!({"owner": true})
            )
            .is_err()
        );
    }

    #[test]
    fn ask_fields_bound_their_prefill_and_what_a_call_sends() {
        set_contributions(
            905,
            "p-five",
            &json!([{"id": "conn", "slot": "connections", "label": "Notes",
                "on": {"page": "notes"}}]),
            &Value::Null,
            &Value::Null,
        )
        .unwrap();
        let long = "line\n".repeat(ui::MULTILINE_MAX / 5);
        let page = |fields: Value| {
            json!({"page": "notes", "root": "edit", "nodes": {"edit": {
                "kind": "button", "label": "Edit",
                "ask": {"text": "Notes", "fields": fields,
                    "choices": [{"label": "Save", "on": {"action": "save"}}]}}}})
        };
        // A multiline prefill past the node's 16 KiB is its own to bound.
        let fields = json!([{"id": "name", "label": "Name", "value": "ana"},
            {"id": "notes", "label": "Notes", "kind": "multiline", "value": long}]);
        set_page(905, "p-five", &page(fields)).unwrap();
        for bad in [
            json!([{"id": "name", "label": "Name", "value": "a\nb"}]),
            json!([{"id": "name", "label": "Name", "value": "x".repeat(ui::FIELD_MAX + 1)}]),
            json!([{"id": "n", "label": "N", "kind": "multiline",
                "value": "x".repeat(ui::MULTILINE_MAX + 1)}]),
            json!([{"id": "on", "label": "On", "kind": "toggle", "value": "yes"}]),
        ] {
            assert!(
                set_page(905, "p-five", &page(bad.clone())).is_err(),
                "{bad}"
            );
        }
        let call = |fields: Value| {
            begin(
                &json!({"plugin": "p-five", "page": "notes", "node": "edit", "choice": 0,
                    "context": {"fields": fields}}),
                json!({"owner": true}),
            )
        };
        let (sent, _, _, _) = call(json!({"name": "ana", "notes": long})).unwrap();
        assert_eq!(
            take(905, sent).unwrap()["context"]["fields"]["notes"],
            json!(long)
        );
        abandon(sent);
        for bad in [
            json!({"name": "a\nb"}),
            json!({"notes": "x".repeat(ui::MULTILINE_MAX + 1)}),
            json!({"other": "a\nb"}),
            json!({"notes": 1}),
        ] {
            assert!(call(bad.clone()).is_err(), "{bad}");
        }
    }

    #[test]
    fn asks_pick_their_choices_and_the_worker_publishes_its_own() {
        let ask = |on: Value| {
            json!({"title": "Reload?", "text": "Reload them now?",
            "choices": [{"label": "Later", "on": {"action": "share"}}, {"label": "Now", "on": on}]})
        };
        let page = json!({"page": "share-ana", "title": "Shared", "root": "row", "nodes": {
            "row": {"kind": "toggle_row", "title": "gate", "value": false,
                "on": {"action": "share", "args": {"item": "mcp:gate"}},
                "ask": ask(json!({"action": "share", "args": {"item": "mcp:gate", "reload": true}})),
                "actions": [{"label": "Everyone", "on": {"action": "everyone"},
                    "ask": ask(json!({"action": "everyone", "args": {"on": true}}))}]},
        }});
        set_contributions(
            904,
            "p-four",
            &json!([
                {"id": "src", "slot": "new_project", "label": "Copy", "on": {"action": "list"}},
                {"id": "conn", "slot": "connections", "label": "Thing", "on": {"page": "conn"}},
            ]),
            &json!(["share-"]),
            &Value::Null,
        )
        .unwrap();
        set_page(904, "p-four", &page).unwrap();
        let mut bad = page.clone();
        bad["nodes"]["row"]["ask"]["choices"][1]["on"] = json!({"action": "Not A Word"});
        assert!(set_page(904, "p-four", &bad).is_err());
        let (call, _, _, time) = begin(
            &json!({"plugin": "p-four", "page": "share-ana",
            "node": "row", "choice": 1}),
            json!({"owner": true}),
        )
        .unwrap();
        assert_eq!(time, CALL_TIME);
        assert_eq!(take(904, call).unwrap()["args"]["reload"], json!(true));
        abandon(call);
        let (call, _, _, _) = begin(
            &json!({"plugin": "p-four", "page": "share-ana",
            "node": "row", "item": 0, "choice": 1}),
            json!({"owner": true}),
        )
        .unwrap();
        assert_eq!(take(904, call).unwrap()["args"], json!({"on": true}));
        abandon(call);
        let (call, _, _, time) = begin(
            &json!({"plugin": "p-four", "node": "src",
            "context": {"query": "mux"}}),
            json!({"owner": true}),
        )
        .unwrap();
        assert_eq!(time, LIST_TIME);
        assert_eq!(take(904, call).unwrap()["context"]["query"], "mux");
        abandon(call);

        // A plugin's connections page with a provider node; the worker's own are not a person's.
        assert!(connected_providers().iter().all(|(id, _)| id != "conn"));
        set_page(
            904,
            "p-four",
            &json!({"page": "conn", "root": "p", "nodes": {
            "p": {"kind": "provider", "name": "Thing", "state": {"status": "connected"}}}}),
        )
        .unwrap();
        assert!(
            connected_providers()
                .iter()
                .any(|(id, node)| id == "conn" && node["name"] == "Thing")
        );
        let given = json!([{"id": "claude-login", "slot": "connections", "label": "Claude",
            "on": {"page": "claude-login"}}]);
        let pages = vec![(
            "claude-login".to_owned(),
            json!({"root": "provider", "nodes": {
            "provider": {"kind": "provider", "name": "Claude", "origin": "admin",
                "state": {"status": "shared"}}}}),
        )];
        assert!(publish_worker(&given, &Value::Null, &pages).unwrap());
        assert!(!publish_worker(&given, &Value::Null, &pages).unwrap());
        assert!(
            connected_providers()
                .iter()
                .all(|(id, _)| id != "claude-login")
        );
        assert!(read_page(WORKER, "claude-login", None).is_ok());
        // The worker's own switch: its page's action, run by the worker itself.
        let mut switches = pages.clone();
        switches.push((
            "people-ana".to_owned(),
            json!({"root": "row", "nodes": {"row": {
            "kind": "toggle_row", "title": "Master", "value": true,
            "confirm_off": "Their Master stops.",
            "on": {"action": "share", "args": {"capability": "master", "on": false}}}}}),
        ));
        let mut with_people = given.as_array().unwrap().clone();
        with_people.push(
            json!({"id": "given", "slot": "people", "label": "Takes from you",
            "inline": true, "on": {"page": "people"}}),
        );
        assert!(
            publish_worker(&Value::Array(with_people), &json!(["people-"]), &switches).unwrap()
        );
        assert_eq!(
            worker_action(&json!({"plugin": WORKER, "page": "people-ana", "node": "row"})).unwrap(),
            (
                "people-ana".to_owned(),
                "share".to_owned(),
                json!({"capability": "master", "on": false})
            )
        );
        assert!(
            json!(contributions())["contributions"]
                .as_array()
                .unwrap()
                .iter()
                .any(|c| c["id"] == "given" && c["inline"] == true)
        );
        assert!(
            set_contributions(
                904,
                "p-four",
                &json!([{"id": "x", "slot": "nav", "label": "X",
            "inline": true, "on": {"page": "p"}}]),
                &Value::Null,
                &Value::Null
            )
            .is_err()
        );
        assert!(
            begin(
                &json!({"plugin": WORKER, "page": "claude-login", "node": "provider"}),
                json!({"owner": true})
            )
            .is_err()
        );
        assert!(publish_worker(&json!([]), &Value::Null, &[]).unwrap());
        assert!(read_page(WORKER, "claude-login", None).is_err());
        forget(904);
    }

    fn abandon(call: u64) {
        registry().lock().unwrap().calls.abandon(call);
    }
}
