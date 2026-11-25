//! Apps and the marketplace (docs/dev/plans/marketplace.md): pages with a
//! manifest and agent notes, listed by sources (the shipped official index,
//! the owner's own, and https indexes the owner adds), assembled into the
//! pages folder as a chat's instance, and the Apps page that shows them.
//! `vendetta apps` asks this plugin through `plugin_call`; the same methods
//! are its `apps` service.

use anyhow::{Context, Result, bail, ensure};
use clap::Parser;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, VecDeque},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use vendetta_protocol::{Client, Event, Heartbeat, Topic};
use vendetta_ui_common::plugin::{load_config, terminating, watch_termination};

mod assemble;
mod cli;
mod fetch;
mod instances;
mod manifest;
mod pages;
mod previews;
mod scaffold;
mod store;

use instances::Instances;
use pages::Who;
use previews::Previews;
use store::{Added, Paths, Store, Trust};

const PLUGIN: &str = "apps";
const CALL_TIME: Duration = Duration::from_secs(30);
/// Pages built on request the plugin keeps: the worker's most.
const HELD: usize = 32;
/// How often the Apps page is built again, for last uses and the owner's own apps.
const REBUILD: Duration = Duration::from_secs(10);
/// How old an added source's index may get before it is fetched again.
const STALE_MS: i64 = 6 * 60 * 60 * 1000;
const SETTLE: Duration = Duration::from_millis(500);

#[derive(Parser)]
#[command(
    name = "vendetta-apps",
    version,
    about = "Apps and the marketplace in the Vendetta apps; started by the notification worker"
)]
struct Cli {
    /// Config file; defaults to $VENDETTA_CONFIG, then the Vendetta config path.
    #[arg(long)]
    config: Option<PathBuf>,
}

/// `[plugins.apps]`.
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    #[serde(rename = "enabled", default)]
    _enabled: Option<bool>,
    #[serde(rename = "command", default)]
    _command: Option<Vec<String>>,
    /// Sources besides the official one and the owner's own.
    #[serde(default)]
    sources: Vec<Added>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Config {
    plugins: Plugins,
    /// A person's worker under the admin's account (`[person]`).
    person: Option<serde::de::IgnoredAny>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Plugins {
    apps: Option<Settings>,
}

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    // `vendetta apps …` runs `vendetta-apps cli …`.
    if args.first().map(String::as_str) == Some("cli") {
        args.remove(0);
        if let Err(error) = cli::run(args) {
            eprintln!("vendetta apps: {error:#}");
            std::process::exit(1);
        }
        return;
    }
    if let Err(error) = run() {
        eprintln!("vendetta-apps: {error:#}");
        std::process::exit(1);
    }
}

/// Who asks, as the worker found them.
#[derive(Debug, Default, Deserialize)]
struct Caller {
    #[serde(default)]
    conversation_key: Option<String>,
    #[serde(default)]
    owner: bool,
    /// A machine's agent: its machine, as the worker found it.
    #[serde(default)]
    machine: Option<String>,
}

impl Caller {
    /// Who this caller is as the adder of an app: the owner as themselves,
    /// an agent by its chat; anyone else is refused, never taken for the owner.
    fn adder(&self) -> Result<store::Adder> {
        match (&self.conversation_key, self.owner) {
            (Some(key), _) => Ok(store::Adder::Chat(key.clone())),
            (None, true) => Ok(store::Adder::Owner),
            (None, false) => bail!(
                "Run vendetta apps add from the agent's own shell: an app added to the owner's \
                 own records which chat added it"
            ),
        }
    }

    /// A folder this caller may have the plugin read: a machine's agent's
    /// only inside its machine's clone; anyone else's, any absolute folder.
    fn may_read(&self, dir: &Path) -> Result<()> {
        ensure!(dir.is_absolute(), "The folder's path is absolute");
        ensure!(
            !dir.components()
                .any(|c| matches!(c, std::path::Component::ParentDir)),
            "The folder's path has no .."
        );
        if let Some(machine) = &self.machine {
            let clone = vendetta_protocol::state_directory()
                .join("machines")
                .join(machine)
                .join(machine);
            ensure!(
                dir.starts_with(&clone),
                "A machine's agent adds apps from inside its machine's clone"
            );
        }
        Ok(())
    }

    /// A service call's caller: the worker, plugins, and the owner may name
    /// the chat (`chat`); anyone else has none.
    fn of_service(caller: &Value, args: &Value) -> Self {
        let owner = matches!(caller["kind"].as_str(), Some("worker" | "plugin" | "owner"));
        Self {
            conversation_key: args["chat"].as_str().filter(|_| owner).map(str::to_owned),
            owner,
            machine: None,
        }
    }
}

struct Plugin {
    previews: Previews,
    client: Client,
    store: Store,
    instances: Instances,
    who: BTreeMap<String, Who>,
    /// App pages built on request, the least recently wanted first.
    held: VecDeque<String>,
    badge: Option<usize>,
    /// `state --set` values arriving in pieces, by caller, page, and upload.
    uploads: BTreeMap<(String, String, String), Upload>,
}

/// A value `plugin_call` carries in pieces: its args hold at most 64 KiB.
struct Upload {
    pieces: Vec<Option<Vec<u8>>>,
    started: Instant,
}

/// The most pieces of one state: 256 KiB in pieces of at most 45 KiB.
const MAX_PIECES: usize = 8;
/// An upload not finished in this long is dropped.
const UPLOAD_TIME: Duration = Duration::from_secs(60);

/// A page as a command names it: its name, or its file.
fn page_named(page: &str) -> String {
    let name = Path::new(page)
        .file_name()
        .map_or(page.to_owned(), |n| n.to_string_lossy().into_owned());
    let name = name.strip_suffix(".html").unwrap_or(&name);
    name.strip_suffix(".state.json").unwrap_or(name).to_owned()
}

impl Plugin {
    fn instances_path(&self) -> PathBuf {
        self.store.paths.state.join("instances.json")
    }

    fn save_instances(&self) -> Result<()> {
        store::save_json(&self.instances_path(), &self.instances)
    }

    /// Agents' titles and projects, live and ended.
    fn read_who(&mut self) -> Result<()> {
        let agents = self
            .client
            .call_timeout("list_agents", json!({}), CALL_TIME)?;
        let history = self
            .client
            .call_timeout("list_history", json!({}), CALL_TIME)?;
        let mut who = BTreeMap::new();
        for entry in history["entries"]
            .as_array()
            .into_iter()
            .flatten()
            .chain(agents["agents"].as_array().into_iter().flatten())
        {
            let Some(key) = entry["conversation_key"].as_str().filter(|k| !k.is_empty()) else {
                continue;
            };
            who.insert(
                key.to_owned(),
                Who {
                    title: entry["title"].as_str().unwrap_or_default().to_owned(),
                    project: entry["project"].as_str().unwrap_or_default().to_owned(),
                },
            );
        }
        self.who = who;
        Ok(())
    }

    /// A page's web link, else its file's.
    fn link(&self, page: &str) -> String {
        let url = self
            .client
            .call_timeout("app_address", json!({}), Duration::from_secs(5))
            .ok()
            .and_then(|answer| answer["url"].as_str().map(str::to_owned));
        url.and_then(|url| vendetta_protocol::page_link(&url, page))
            .unwrap_or_else(|| {
                format!(
                    "file://{}",
                    instances::page_file(&self.store.paths.pages, page).display()
                )
                .replace(' ', "%20")
            })
    }

    fn build(&self, page: &str) -> Result<Value> {
        if page == pages::APPS {
            let active = self.instances.active(&self.store.paths.pages);
            return Ok(pages::apps(&self.store, &active, &self.who, &self.previews));
        }
        let full = pages::app_of(page).context("No such page")?;
        let notes = self
            .store
            .runnable(&full)
            .ok()
            .and_then(|_| self.store.files(&full).ok())
            .and_then(|files| files.text(files.app.agent.as_deref()));
        let preview = self.previews.current(&self.store, &full);
        pages::app(
            &self.store,
            &full,
            notes.as_deref(),
            &self.who,
            preview.as_deref(),
        )
        .context("No such app")
    }

    fn publish_wanted(&mut self, page: &str) -> Result<()> {
        // A reviewed source's app waiting for the owner is drawn on its own page only,
        // from its files fetched now; a failure leaves the page without it.
        if let Some(full) = pages::app_of(page)
            && let Err(error) = self.previews.ensure(&self.store, &full)
        {
            eprintln!("vendetta-apps: preview of {full}: {error:#}");
        }
        let built = self.build(page)?;
        self.held.retain(|held| held != page);
        while self.held.len() >= HELD {
            if let Some(old) = self.held.pop_front() {
                let _ = self
                    .client
                    .call_timeout("ui_remove_page", json!({"page": old}), CALL_TIME);
            }
        }
        self.client.call_timeout("ui_set_page", built, CALL_TIME)?;
        self.held.push_back(page.to_owned());
        Ok(())
    }

    /// The Apps page, each app page held, and the nav's badge.
    fn publish(&mut self) -> Result<()> {
        self.previews.sync(&self.store)?;
        let apps = self.build(pages::APPS)?;
        self.client.call_timeout("ui_set_page", apps, CALL_TIME)?;
        for page in self.held.clone() {
            match self.build(&page) {
                Ok(built) => {
                    self.client.call_timeout("ui_set_page", built, CALL_TIME)?;
                }
                Err(_) => {
                    let _ = self.client.call_timeout(
                        "ui_remove_page",
                        json!({"page": page}),
                        CALL_TIME,
                    );
                    self.held.retain(|held| *held != page);
                }
            }
        }
        let badge = self.instances.active(&self.store.paths.pages).len();
        if self.badge != Some(badge) {
            self.client.call_timeout(
                "ui_set_contributions",
                json!({"contributions": pages::contributions(badge),
                    "on_demand": [pages::APP_PREFIX]}),
                CALL_TIME,
            )?;
            self.badge = Some(badge);
        }
        Ok(())
    }

    /// A call waiting for this plugin: a page's action or a command.
    fn answer(&mut self, call: u64) -> Result<bool> {
        let taken = self
            .client
            .call_timeout("ui_take", json!({"call": call}), CALL_TIME)?;
        let action = taken["action"].as_str().unwrap_or_default().to_owned();
        let caller: Caller = serde_json::from_value(taken["caller"].clone()).unwrap_or_default();
        let outcome = if taken["node"].is_null() {
            self.command(&action, &taken["args"], &caller)
        } else {
            self.action(&action, &taken, &caller)
        };
        let changed = outcome.is_ok();
        let reply = match outcome {
            Ok(result) => json!({"call": call, "result": result}),
            Err(error) => json!({"call": call, "error": format!("{error:#}")}),
        };
        self.client.call_timeout("ui_reply", reply, CALL_TIME)?;
        Ok(changed)
    }

    fn serve(&mut self, call: u64) -> Result<bool> {
        let taken = self
            .client
            .call_timeout("service_take", json!({"call": call}), CALL_TIME)?;
        let method = taken["method"].as_str().unwrap_or_default().to_owned();
        let caller = Caller::of_service(&taken["caller"], &taken["args"]);
        let outcome = self.command(&method, &taken["args"], &caller);
        let changed = outcome.is_ok();
        let reply = match outcome {
            Ok(result) => json!({"call": call, "result": result}),
            Err(error) => json!({"call": call, "error": format!("{error:#}")}),
        };
        // Never resent: a lost answer is the caller's to retry.
        let _ = self.client.call_timeout("service_reply", reply, CALL_TIME);
        Ok(changed)
    }

    /// A click on one of this plugin's nodes.
    fn action(&mut self, action: &str, taken: &Value, caller: &Caller) -> Result<Value> {
        let args = &taken["args"];
        match action {
            "update" => {
                let page = args["page"].as_str().context("No page")?;
                let instance = self
                    .instances
                    .find(page)
                    .context("No such instance")?
                    .clone();
                if self.store.runnable(&instance.app).is_err()
                    || self.store.update_waits(&instance.app)
                {
                    return Ok(json!({"on": {"page": pages::app_page(&instance.app)}}));
                }
                let used = self.use_app(&instance.app, name_of(&instance), &instance.chat)?;
                Ok(
                    json!({"notice": format!("{} is now version {}", used["title"].as_str().unwrap_or_default(),
                    used["version"].as_str().unwrap_or_default())}),
                )
            }
            "close" => {
                let page = args["page"].as_str().context("No page")?;
                self.command("close", &json!({"page": page}), caller)?;
                Ok(json!({"notice": "Closed; its page and state stay in the pages folder"}))
            }
            "source_refresh" => {
                let name = args["name"].as_str().context("No source")?;
                self.store.refresh(name)?;
                Ok(json!({"notice": format!("{name} read again")}))
            }
            "source_remove" => {
                self.command("source_remove", args, caller)?;
                Ok(json!({"notice": "Removed"}))
            }
            "source_add" => {
                let fields = &taken["context"]["fields"];
                let added = json!({"name": fields["name"].as_str().map(str::trim),
                    "url": fields["url"].as_str().map(str::trim),
                    "review": fields["review"].as_str() == Some("true")});
                self.command("source_add", &added, caller)?;
                Ok(json!({"notice": "Added"}))
            }
            "source_review" => {
                let on = self.command("source_review", args, caller)?["review"] == true;
                Ok(
                    json!({"notice": if on { "Each app now waits for your Allow" } else { "Agents can use every app of it" }}),
                )
            }
            "allow" => {
                ensure!(caller.owner, "Only the owner allows an app");
                let full = args["app"].as_str().context("No app")?;
                let seen = args["digest"].as_str().context("No digest")?;
                let app = self.store.allow(full, seen)?;
                Ok(json!({"notice": format!("Allowed {} {}", app.name, app.version)}))
            }
            "local_remove" => {
                self.command("local_remove", args, caller)?;
                Ok(
                    json!({"notice": "Removed; pages in use keep working", "on": {"page": pages::APPS}}),
                )
            }
            "preview" => {
                let full = args["app"].as_str().context("No app")?;
                let page = self.preview(full)?;
                Ok(json!({"on": {"navigate": {"page_view": {"page": page, "preview": true}}}}))
            }
            other => bail!("Unknown action {other}"),
        }
    }

    /// The app assembled with its starting state, as a page of its own.
    fn preview(&mut self, full: &str) -> Result<String> {
        self.previews.ensure(&self.store, full)
    }

    fn use_app(&mut self, full: &str, name: Option<&str>, chat: &str) -> Result<Value> {
        self.use_app_as(full, name, chat, false)
    }

    /// `machine`: the caller is a machine's agent, which cannot open the
    /// host's files and uses `vendetta apps state` alone.
    fn use_app_as(
        &mut self,
        full: &str,
        name: Option<&str>,
        chat: &str,
        machine: bool,
    ) -> Result<Value> {
        // An added source's files are fetched (and checked) now if missing, then cached.
        self.store.fetch_runnable(full)?;
        let used = self.instances.start(&self.store, full, name, chat)?;
        self.save_instances()?;
        let pages = &self.store.paths.pages;
        let page = &used.instance.page;
        let page_keys = self
            .store
            .runnable(full)
            .map(|app| app.page_keys)
            .unwrap_or_default();
        let mut answer = json!({
            "app": full, "page": page, "title": used.instance.title, "version": used.instance.version,
            "link": self.link(page),
            "started": used.started, "updated": used.updated,
            "update_waits": self.store.update_waits(full),
            "notes": used.notes,
            "machine": machine,
            "state_read": format!("vendetta apps state {page}"),
            "state_write": format!("vendetta apps state {page} --set FILE"),
            "page_keys": page_keys,
        });
        // The host's files mean nothing inside a machine.
        if !machine {
            answer["file"] = json!(instances::page_file(pages, page));
            answer["state_file"] = json!(instances::state_file(pages, page));
        }
        Ok(answer)
    }

    fn listing(&self, full: &str, app: &manifest::App) -> Value {
        json!({"app": full, "id": app.id, "name": app.name, "summary": app.summary,
            "version": app.version, "source": full.split('/').next(), "tags": app.tags, "icon": app.icon})
    }

    /// `vendetta apps …` and the service's methods.
    fn command(&mut self, action: &str, args: &Value, caller: &Caller) -> Result<Value> {
        match action {
            "list" => {
                self.store.read_all();
                let words: Vec<String> = args["query"]
                    .as_str()
                    .unwrap_or_default()
                    .split_whitespace()
                    .map(str::to_lowercase)
                    .collect();
                let mut apps = Vec::new();
                for catalog in self.store.sources() {
                    for app in catalog.index.iter().flat_map(|i| i.apps.iter()) {
                        let full = format!("{}/{}", catalog.name, app.id);
                        let Ok(runs) = self.store.runnable(&full) else {
                            continue;
                        };
                        let text = format!(
                            "{full} {} {} {}",
                            runs.name,
                            runs.summary,
                            runs.tags.join(" ")
                        )
                        .to_lowercase();
                        if words.iter().all(|w| text.contains(w.as_str())) {
                            apps.push(self.listing(&full, &runs));
                        }
                    }
                }
                Ok(json!({"apps": apps}))
            }
            "show" => {
                self.store.read_all();
                let full = args["app"].as_str().context("Name the app")?;
                may_show(&self.store, full, caller)?;
                let (_, listed) = self.store.listed(full)?;
                let mut shown = self.listing(full, listed);
                shown["entry"] = json!(listed.entry);
                shown["files"] = json!(listed.files);
                let fetched = self.store.fetch_runnable(full);
                match fetched.and_then(|()| self.store.files(full)) {
                    Ok(files) => {
                        shown["notes"] = json!(files.text(files.app.agent.as_deref()));
                        shown["runs"] = json!(true);
                    }
                    Err(error) => {
                        shown["runs"] = json!(false);
                        shown["why"] = json!(format!("{error:#}"));
                    }
                }
                shown["waits"] = json!(self.store.waits(full));
                shown["update_waits"] = json!(self.store.update_waits(full));
                Ok(shown)
            }
            "use" => {
                self.store.read_all();
                let full = args["app"].as_str().context("Name the app")?.to_owned();
                let chat = caller
                    .conversation_key
                    .clone()
                    .context("Run it from the agent's own shell: an app is used by one chat")?;
                let name = args["name"].as_str();
                let machine = caller.machine.is_some();
                self.use_app_as(&full, name, &chat, machine)
            }
            "active" => {
                let list: Vec<Value> = self
                    .instances
                    .active(&self.store.paths.pages)
                    .into_iter()
                    .filter(|(i, _)| caller.owner || caller.conversation_key.as_deref() == Some(&i.chat))
                    .map(|(i, last)| {
                        let who = self.who.get(&i.chat).cloned().unwrap_or_default();
                        json!({"page": i.page, "app": i.app, "title": i.title, "version": i.version,
                            "chat": i.chat, "agent": who.title, "project": who.project, "last_use_ms": last,
                            "file": instances::page_file(&self.store.paths.pages, &i.page),
                            "state_file": instances::state_file(&self.store.paths.pages, &i.page)})
                    })
                    .collect();
                Ok(json!({"instances": list}))
            }
            "state" => self.state(args, caller),
            "close" => {
                let page = page_named(args["page"].as_str().context("Name the page")?);
                let instance = self
                    .instances
                    .find(&page)
                    .with_context(|| format!("No app in use as {page}"))?;
                ensure!(
                    caller.owner || caller.conversation_key.as_deref() == Some(&instance.chat),
                    "Only its chat or the owner closes it"
                );
                let closed = self.instances.close(&page)?;
                self.save_instances()?;
                Ok(json!({"page": closed.page, "app": closed.app, "closed": true}))
            }
            "add" => {
                let dir = PathBuf::from(args["dir"].as_str().context("Name the folder")?);
                caller.may_read(&dir)?;
                let checked = scaffold::check(&dir)?;
                ensure!(
                    checked.problems.is_empty(),
                    "{} does not pass vendetta apps check:\n{}",
                    dir.display(),
                    checked.problems.join("\n")
                );
                let folder = checked.folder.context("No app")?;
                let updated = self.store.add_local(&folder, caller.adder()?)?;
                Ok(json!({"app": format!("{}/{}", store::LOCAL, folder.app.id),
                    "version": folder.app.version, "updated": updated,
                    "folder": self.store.paths.local.join(&folder.app.id)}))
            }
            "local_remove" => {
                ensure!(caller.owner, "Only the owner removes one of their apps");
                let id = args["id"].as_str().context("Name the app")?;
                self.store.remove_local(id)?;
                Ok(json!({"app": format!("{}/{id}", store::LOCAL), "removed": true}))
            }
            "source_list" => {
                let list: Vec<Value> = self
                    .store
                    .sources()
                    .iter()
                    .map(|c| json!({"name": c.name, "url": c.url, "apps": c.index.as_ref().map_or(0, |i| i.apps.len()),
                        "fetched_ms": c.fetched_ms, "error": c.error, "configured": c.configured, "review": c.review,
                        "kind": match c.trust { Trust::Official => "official", Trust::Local => "local", Trust::Added => "added" }}))
                    .collect();
                Ok(json!({"sources": list}))
            }
            "source_add" => {
                ensure!(caller.owner, "Only the owner adds a source");
                let name = args["name"].as_str().context("Name the source")?;
                let url = args["url"].as_str().context("Give its index's https URL")?;
                let review = args["review"].as_bool().unwrap_or(false);
                self.store.add_source(name, url, review)?;
                Ok(
                    json!({"name": name, "review": review, "apps": self.store.catalogs[name].index.as_ref().map_or(0, |i| i.apps.len())}),
                )
            }
            "source_review" => {
                ensure!(caller.owner, "Only the owner changes a source's review");
                let name = args["name"].as_str().context("Name the source")?;
                let review = args["review"].as_bool().context("Say review on or off")?;
                let in_use: Vec<String> = self
                    .instances
                    .active(&self.store.paths.pages)
                    .into_iter()
                    .map(|(i, _)| i.app)
                    .collect();
                self.store.set_review(name, review, &in_use)?;
                Ok(json!({"name": name, "review": review}))
            }
            "source_remove" => {
                ensure!(caller.owner, "Only the owner removes a source");
                let name = args["name"].as_str().context("Name the source")?;
                self.store.remove_source(name)?;
                Ok(json!({"name": name, "removed": true}))
            }
            other => bail!("Unknown command {other}"),
        }
    }
}

impl Plugin {
    /// `vendetta apps state PAGE [--set FILE]`: an instance's state, for its
    /// chat or the owner. A set comes in pieces (`set {upload, index, count,
    /// data}`, base64) and applies once whole, keeping the page's own keys.
    fn state(&mut self, args: &Value, caller: &Caller) -> Result<Value> {
        let page = page_named(args["page"].as_str().context("Name the page")?);
        let instance = self
            .instances
            .find(&page)
            .with_context(|| format!("No app in use as {page}"))?
            .clone();
        ensure!(
            caller.owner || caller.conversation_key.as_deref() == Some(&instance.chat),
            "Only its chat or the owner reads or writes its state"
        );
        let pages = self.store.paths.pages.clone();
        let page_keys = self
            .store
            .runnable(&instance.app)
            .map(|app| app.page_keys)
            .unwrap_or_default();
        let Some(set) = args.get("set") else {
            let state = instances::read_state(&pages, &page)?;
            return Ok(json!({"page": page, "state": state, "page_keys": page_keys}));
        };
        let Some(value) = self.piece(caller, &page, set)? else {
            return Ok(json!({"page": page, "received": set["index"]}));
        };
        let current = instances::read_state(&pages, &page).unwrap_or(Value::Null);
        let (merged, kept) = instances::merge(value, &current, &page_keys);
        instances::write_state(&pages, &page, &merged)?;
        Ok(json!({"page": page, "set": true, "kept": kept}))
    }

    /// Takes one piece of a set; the whole value once every piece is in.
    fn piece(&mut self, caller: &Caller, page: &str, set: &Value) -> Result<Option<Value>> {
        use base64::Engine;
        self.uploads
            .retain(|_, upload| upload.started.elapsed() < UPLOAD_TIME);
        let upload = set["upload"]
            .as_str()
            .filter(|u| !u.is_empty() && u.len() <= 64)
            .context("A set names its upload")?;
        let count = set["count"].as_u64().context("A set has a count")? as usize;
        let index = set["index"].as_u64().context("A set has an index")? as usize;
        ensure!(
            (1..=MAX_PIECES).contains(&count) && index < count,
            "A state is at most {MAX_PIECES} pieces"
        );
        let data = base64::engine::general_purpose::STANDARD
            .decode(set["data"].as_str().context("A piece has data")?)
            .context("A piece is base64")?;
        let who = caller
            .conversation_key
            .clone()
            .unwrap_or_else(|| "owner".into());
        let key = (who, page.to_owned(), upload.to_owned());
        let entry = self.uploads.entry(key.clone()).or_insert_with(|| Upload {
            pieces: vec![None; count],
            started: Instant::now(),
        });
        ensure!(entry.pieces.len() == count, "The upload's count changed");
        entry.pieces[index] = Some(data);
        let size: usize = entry.pieces.iter().flatten().map(Vec::len).sum();
        if size > manifest::MAX_STATE {
            self.uploads.remove(&key);
            bail!("A page's state is at most 256 KiB");
        }
        if entry.pieces.iter().any(Option::is_none) {
            return Ok(None);
        }
        let whole: Vec<u8> = self
            .uploads
            .remove(&key)
            .expect("just held")
            .pieces
            .into_iter()
            .flatten()
            .flatten()
            .collect();
        Ok(Some(
            serde_json::from_slice(&whole).context("The state is not valid JSON")?,
        ))
    }
}

/// Whether `caller` may read an app's manifest and notes: the owner any
/// listed app, others only one that may run, as `list` lists them.
fn may_show(store: &Store, full: &str, caller: &Caller) -> Result<()> {
    if !caller.owner {
        store.runnable(full)?;
    }
    Ok(())
}

/// The `--name` part of an instance's page, if it has one.
fn name_of(instance: &instances::Instance) -> Option<&str> {
    let (_, id) = instance.app.split_once('/')?;
    let rest = instance.page.strip_prefix(id)?.strip_prefix('-')?;
    let (name, _) = rest.rsplit_once('-')?;
    Some(name)
}

/// The `apps` service: the same methods as `vendetta apps`.
fn services() -> Value {
    let any = |name: &str| json!({"name": name, "callers": ["plugin", "owner", "any"], "deadline_ms": 30_000});
    json!([{"name": PLUGIN, "methods": [
        any("list"), any("show"), any("use"), any("active"), any("close"), any("state"), any("add"),
        any("source_list"),
        {"name": "source_add", "callers": ["plugin", "owner"], "deadline_ms": 30_000},
        {"name": "source_review", "callers": ["plugin", "owner"], "deadline_ms": 30_000},
        {"name": "source_remove", "callers": ["plugin", "owner"], "deadline_ms": 30_000},
    ]}])
}

fn run() -> Result<()> {
    let cli = Cli::parse();
    vendetta_protocol::exit_on_panic();
    watch_termination()?;
    let config: Config = load_config(cli.config.as_deref())?;
    let settings = config.plugins.apps.context("Configure [plugins.apps]")?;
    let client = Client::from_env(PLUGIN)?;
    client.subscribe(&[
        Topic::Agents,
        Topic::History,
        Topic::UiCalls,
        Topic::ServiceCalls,
        Topic::Resync,
    ])?;
    let paths = Paths::from_env(config.person.is_some());
    let store = Store::open(paths, settings.sources, Box::new(fetch::Https))?;
    let instances = Instances::load(&store.paths.state.join("instances.json"))?;
    let previews = Previews::load(&store)?;
    let mut plugin = Plugin {
        client,
        store,
        instances,
        previews,
        who: BTreeMap::new(),
        held: VecDeque::new(),
        badge: None,
        uploads: BTreeMap::new(),
    };
    plugin.read_who()?;
    plugin.publish()?;
    plugin
        .client
        .call_timeout("set_services", json!({"services": services()}), CALL_TIME)?;
    plugin
        .client
        .call("report_health", json!({"state": "running"}))?;
    let heartbeat = Heartbeat::new(PLUGIN, Duration::from_secs(120));
    let mut built = Instant::now();
    let mut read = Instant::now();
    let mut fetched: Option<Instant> = None;
    let mut who_dirty = false;
    let mut dirty = false;
    while !terminating() {
        heartbeat.beat();
        ensure!(!plugin.client.closed(), "Control connection closed");
        if fetched.is_none_or(|at| at.elapsed() >= Duration::from_secs(600)) {
            fetched = Some(Instant::now());
            plugin.store.refresh_stale(STALE_MS);
            dirty = true;
        }
        let mut events = Vec::new();
        if let Some(event) = plugin.client.next_event(Duration::from_secs(1))? {
            events.push(event);
            events.extend(plugin.client.drain_events()?);
        }
        for event in events {
            match event {
                Event::UiWanted { plugin: name, page } if name == PLUGIN => {
                    plugin.store.read_all();
                    if let Err(error) = plugin.publish_wanted(&page) {
                        eprintln!("vendetta-apps: page {page}: {error:#}");
                    }
                }
                Event::UiCall { call, plugin: name } if name == PLUGIN => {
                    dirty |= plugin.answer(call)?;
                }
                Event::ServiceCall { call, service } if service == PLUGIN => {
                    dirty |= plugin.serve(call)?;
                }
                Event::Agents | Event::History | Event::Resync => who_dirty = true,
                _ => {}
            }
        }
        if who_dirty && read.elapsed() >= SETTLE {
            read = Instant::now();
            who_dirty = false;
            plugin.read_who()?;
            dirty = true;
        }
        if built.elapsed() >= REBUILD {
            plugin.store.read_all();
            dirty = true;
        }
        if dirty {
            dirty = false;
            built = Instant::now();
            plugin.publish()?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_named_instance_s_name_reads_back_and_service_callers_name_chats_only_as_owners() {
        let instance = instances::Instance {
            page: "gym-log-legs-ab12cd".into(),
            app: "vendetta/gym-log".into(),
            version: "1".into(),
            digest: String::new(),
            title: String::new(),
            chat: String::new(),
            created_ms: 0,
            used_ms: store::now_ms(),
            closed: false,
        };
        assert_eq!(name_of(&instance), Some("legs"));
        let plain = instances::Instance {
            page: "gym-log-ab12cd".into(),
            ..instance
        };
        assert_eq!(name_of(&plain), None);
        let args = json!({"chat": "k"});
        let agent = Caller::of_service(&json!({"kind": "any"}), &args);
        assert!(!agent.owner && agent.conversation_key.is_none());
        let owner = Caller::of_service(&json!({"kind": "owner"}), &args);
        assert!(owner.owner && owner.conversation_key.as_deref() == Some("k"));
    }

    #[test]
    fn a_person_s_config_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "[person]\nname = \"ana\"\n[plugins.apps]\n").unwrap();
        let config: Config = load_config(Some(&path)).unwrap();
        assert!(config.person.is_some() && config.plugins.apps.is_some());
        std::fs::write(&path, "[plugins.apps]\n").unwrap();
        let config: Config = load_config(Some(&path)).unwrap();
        assert!(config.person.is_none());
    }

    #[test]
    fn agents_see_no_notes_of_an_app_waiting_for_the_owner() {
        let root = tempfile::tempdir().unwrap();
        let fake = store::tests::Fake::default();
        let mut store = store::tests::sources(root.path(), &fake);
        store
            .add_source("ana", "https://ana.example/apps/index.json", true)
            .unwrap();
        store
            .add_source("bo", "https://ana.example/apps/index.json", false)
            .unwrap();
        let agent = Caller {
            conversation_key: Some("k".into()),
            ..Caller::default()
        };
        let owner = Caller {
            owner: true,
            ..Caller::default()
        };
        let refused = may_show(&store, "ana/timer", &agent).unwrap_err();
        assert!(
            format!("{refused:#}").contains("press Allow"),
            "{refused:#}"
        );
        assert!(may_show(&store, "bo/timer", &agent).is_ok());
        assert!(may_show(&store, "ana/timer", &owner).is_ok());
        assert!(may_show(&store, "vendetta/gym", &agent).is_ok());
    }

    #[test]
    fn only_the_owner_adds_as_the_owner() {
        let any = Caller::of_service(&json!({"kind": "any"}), &json!({}));
        assert!(any.adder().is_err());
        let agent = Caller {
            conversation_key: Some("k".into()),
            ..Caller::default()
        };
        assert_eq!(agent.adder().unwrap(), store::Adder::Chat("k".into()));
        let owner = Caller {
            owner: true,
            ..Caller::default()
        };
        assert_eq!(owner.adder().unwrap(), store::Adder::Owner);
    }

    #[test]
    fn a_machine_s_agent_adds_only_from_its_clone() {
        let clone = vendetta_protocol::state_directory().join("machines/box/box");
        let machine = Caller {
            machine: Some("box".into()),
            ..Caller::default()
        };
        assert!(machine.may_read(&clone.join("apps/meals")).is_ok());
        assert!(machine.may_read(Path::new("/home/someone/.ssh")).is_err());
        assert!(
            machine
                .may_read(&clone.join("../../other/other/x"))
                .is_err()
        );
        assert!(machine.may_read(Path::new("relative")).is_err());
        assert!(
            Caller::default()
                .may_read(Path::new("/home/someone/apps/meals"))
                .is_ok()
        );
    }
}
