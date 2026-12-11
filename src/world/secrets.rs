//! The stand-in password manager in process (once `tests/stand_in_secrets.py`):
//! `secrets-test` declared in the worker's services registry as the plugin
//! `fake-secrets`, its calls answered here over made-up vaults whose values
//! are printed nowhere. A test sets its state (`locked`, `signed_out`,
//! `error`), reads its call log, and asks the worker's secrets as the owner,
//! an agent, or a plugin.

use super::*;
use std::sync::{Mutex, OnceLock};
use vendetta_protocol::{Event, ServiceDeclaration};

pub(crate) const SCHEME: &str = "test";
pub(crate) const PLUGIN: &str = "fake-secrets";
const MAX_VALUE: usize = 16 * 1024;
/// The registry's connection the stand-in declares on: none a socket has.
const CONNECTION: u64 = u64::MAX - 7;
/// Every value holds it, so a part of one is found too.
pub(crate) const MARKER: &str = "vt-fixture-";

/// A key-shaped value, its armour put together here so no scanner takes this
/// file for a key; the body is base64 of fixture text.
fn key() -> String {
    let armour = ["OPENSSH", "PRIVATE", "KEY"].join(" ");
    format!(
        "-----BEGIN {armour}-----\n\
         dnQtZml4dHVyZS1kZXBsb3kta2V5LW5vdC1hLXJlYWwta2V5LVpxNEJ3OHhUbTJy\n\
         Rmw5Y1ZoNmtOM3NZMWdKN3BEMHVXNWVYOGlMNG9INmFNMnpSOWI=\n\
         -----END {armour}-----\n"
    )
}

fn vaults() -> Value {
    json!([
        {"id": "v-agents", "name": "Agents", "writable": true},
        {"id": "v-personal", "name": "Personal", "writable": true},
        {"id": "v-shared", "name": "Shared", "writable": false},
        {"id": "v-twin-1", "name": "Twin", "writable": true},
        {"id": "v-twin-2", "name": "Twin", "writable": true},
    ])
}

fn items() -> Vec<Value> {
    let item = |id: &str, vault: &str, title: &str, kind: &str, fields: Value, extra: Value| {
        let mut item =
            json!({"id": id, "vault": vault, "title": title, "kind": kind, "fields": fields});
        item.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        item
    };
    vec![
        item(
            "i-github",
            "v-agents",
            "GitHub PAT",
            "login",
            json!({"password": "vt-fixture-github-Q7rX2mPz9LwK4nB8"}),
            json!({"username": "fixture-bot", "urls": ["https://github.com"]}),
        ),
        item(
            "i-npm",
            "v-agents",
            "npm",
            "custom",
            json!({"token": "vt-fixture-npm-T3vY8cHs1QaZ6dFe"}),
            json!({"urls": ["https://registry.npmjs.org"]}),
        ),
        item(
            "i-kube",
            "v-agents",
            "k8s",
            "custom",
            json!({"config": "apiVersion: v1\nkind: Config\ntoken: vt-fixture-kube-Wm5Rj2Gt7Lp0Xs4N\n"}),
            json!({}),
        ),
        item(
            "i-cloudflare",
            "v-agents",
            "Cloudflare deploy",
            "login",
            json!({"password": "vt-fixture-cloudflare-Hn6Kd3Bv8Ys1Mq0E"}),
            json!({"username": "deploy@example.invalid", "urls": ["https://dash.cloudflare.com"]}),
        ),
        // Its std and URL-safe base64 differ (`+`/`/` against `-`/`_`).
        item(
            "i-slash",
            "v-agents",
            "CI/CD",
            "login",
            json!({"password": "vt-fixture-slash~~~???-Hk3"}),
            json!({}),
        ),
        item(
            "i-deploy-key",
            "v-agents",
            "Deploy key",
            "ssh_key",
            json!({"private_key": key()}),
            json!({}),
        ),
        item(
            "i-dup-1",
            "v-agents",
            "Duplicate",
            "login",
            json!({"password": "vt-fixture-duplicate-one-Pf2Lx9Cw"}),
            json!({}),
        ),
        item(
            "i-dup-2",
            "v-agents",
            "Duplicate",
            "login",
            json!({"password": "vt-fixture-duplicate-two-Ge7Nz4Rb"}),
            json!({}),
        ),
        item(
            "i-big",
            "v-agents",
            "Too big",
            "note",
            json!({"password": format!("vt-fixture-big-{}", "x".repeat(MAX_VALUE))}),
            json!({}),
        ),
        item(
            "i-bank",
            "v-personal",
            "Bank",
            "login",
            json!({"password": "vt-fixture-bank-Zc8Vm1Qk5Tr3Ya7W"}),
            json!({"username": "owner@example.invalid", "urls": ["https://bank.example.invalid"]}),
        ),
        item(
            "i-telegram",
            "v-personal",
            "Telegram bot",
            "login",
            json!({"password": "123456789:vt-fixture-telegram-Ab4Cd7Ef0Gh"}),
            json!({}),
        ),
        item(
            "i-ntfy",
            "v-personal",
            "ntfy",
            "login",
            json!({"password": "tk_vt-fixture-ntfy-Mx4Pw7Qs2Rv9Tk5Z"}),
            json!({"urls": ["https://ntfy.example.invalid"]}),
        ),
        item(
            "i-wiki",
            "v-shared",
            "Team wiki",
            "login",
            json!({"password": "vt-fixture-wiki-Jd6Hs2Lf9Kq4Bn1X"}),
            json!({"username": "team@example.invalid", "urls": ["https://wiki.example.invalid"]}),
        ),
        item(
            "i-twin",
            "v-twin-1",
            "Token",
            "login",
            json!({"password": "vt-fixture-twin-Rt5Wq8Ey3Uo6Ip2A"}),
            json!({}),
        ),
    ]
}

/// What the stand-in holds and has heard.
#[derive(Default)]
struct Held {
    state: String,
    items: Vec<Value>,
    calls: Vec<Value>,
}

type Shared = std::sync::Arc<Mutex<Held>>;
/// Each service's connection, scheme, and holdings.
type Served = std::collections::HashMap<String, (u64, String, Shared)>;

/// The stand-ins serving now, by service: their connection, scheme, and holdings.
fn served() -> &'static Mutex<Served> {
    static SERVED: OnceLock<Mutex<Served>> = OnceLock::new();
    SERVED.get_or_init(Mutex::default)
}

/// A stand-in, serving until dropped.
pub(crate) struct Vault {
    /// The instance it serves in, when not the test's own.
    instance: Option<std::sync::Arc<vendetta_instance::Instance>>,
    service: String,
    connection: u64,
    scheme: String,
    held: Shared,
}

impl Vault {
    /// `fake-secrets` serving `secrets-test`, as the tests use it.
    pub(crate) fn serve() -> Self {
        Self::serve_as(SCHEME, PLUGIN)
    }

    /// Plugin `plugin` declaring `secrets-SCHEME` and answering its calls.
    pub(crate) fn serve_as(scheme: &str, plugin: &str) -> Self {
        Self::declare(scheme, plugin, true)
    }

    /// `fake-secrets` serving `secrets-test` to `worker`, whose loop runs:
    /// its service calls come here, none to its plugins, and its loop keeps
    /// its own Secrets page.
    pub(crate) fn serve_in(worker: &super::worker::Worker) -> Self {
        worker.run(|| Self::declare(SCHEME, PLUGIN, false))
    }

    fn declare(scheme: &str, plugin: &str, page: bool) -> Self {
        static PAGE: std::sync::Once = std::sync::Once::new();
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let connection = CONNECTION - NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let service = format!("secrets-{scheme}");
        let methods = ["status", "search", "describe", "reveal", "urls", "save"]
            .map(|name| json!({"name": name, "callers": []}));
        let declared: ServiceDeclaration =
            serde_json::from_value(json!({"name": service, "methods": methods})).unwrap();
        let held: Shared = std::sync::Arc::new(Mutex::new(Held {
            state: "ready".into(),
            items: items(),
            calls: Vec::new(),
        }));
        served().lock().unwrap().insert(
            service.clone(),
            (connection, scheme.to_owned(), held.clone()),
        );
        vendetta_plugins::services::set(connection, plugin, &[declared]).unwrap();
        // The Secrets page kept current, as the worker's start keeps it.
        if page {
            PAGE.call_once(|| {
                vendetta_secrets::page::start(vendetta_people::secrets::worker(), Vec::new, || {
                    let _ = crate::worker::own_ui::republish();
                })
            });
        }
        vendetta_plugins::services::install(Box::new(|event| {
            if let Event::ServiceCall { call, service } = event {
                let (call, service) = (*call, service.clone());
                vendetta_instance::spawn(move || answer(call, &service));
            }
        }));
        Self {
            instance: vendetta_instance::current(),
            service,
            connection,
            scheme: scheme.to_owned(),
            held,
        }
    }

    /// `ready`, `locked`, `signed_out`, or `error`.
    pub(crate) fn set_state(&self, state: &str) {
        self.held.lock().unwrap().state = state.into();
    }

    /// The calls it heard of `method`: caller and arguments, no values.
    pub(crate) fn calls(&self, method: &str) -> Vec<Value> {
        self.held
            .lock()
            .unwrap()
            .calls
            .iter()
            .filter(|call| method.is_empty() || call["method"] == method)
            .cloned()
            .collect()
    }

    /// The value `reference` names, as the stand-in resolves it.
    pub(crate) fn value(&self, reference: &str) -> String {
        let held = self.held.lock().unwrap();
        let (item, field) = describe(&self.scheme, &held.items, reference).unwrap();
        item["fields"][field].as_str().unwrap().to_owned()
    }

    /// Every value it holds, by `ITEM/FIELD`.
    pub(crate) fn values(&self) -> Vec<(String, String)> {
        self.held
            .lock()
            .unwrap()
            .items
            .iter()
            .flat_map(|item| {
                let id = item["id"].as_str().unwrap().to_owned();
                item["fields"]
                    .as_object()
                    .unwrap()
                    .iter()
                    .map(move |(field, value)| {
                        (format!("{id}/{field}"), value.as_str().unwrap().to_owned())
                    })
                    .collect::<Vec<_>>()
            })
            .collect()
    }
}

impl Drop for Vault {
    fn drop(&mut self) {
        served().lock().unwrap().remove(&self.service);
        let forget = || vendetta_plugins::services::forget(self.connection);
        match &self.instance {
            Some(instance) => instance.run(forget),
            None => forget(),
        };
    }
}

fn answer(call: u64, service: &str) {
    let Some((connection, scheme, held)) = served().lock().unwrap().get(service).cloned() else {
        return;
    };
    let Ok(taken) = vendetta_plugins::services::take(connection, call) else {
        return;
    };
    let args = taken.args.clone();
    let mut shown = args.clone();
    if taken.method == "save"
        && let Some(fields) = shown["fields"].as_object_mut()
    {
        for value in fields.values_mut() {
            let bytes = value.as_str().unwrap_or_default().len();
            *value = json!({"bytes": bytes});
        }
    }
    held.lock()
        .unwrap()
        .calls
        .push(json!({"method": taken.method, "caller": taken.caller, "args": shown}));
    let result = respond(&scheme, &held, &taken.method, &args).map_err(|code| code.to_owned());
    let _ = vendetta_plugins::services::reply(connection, call, result);
}

fn metadata(item: &Value) -> Value {
    let vault = vaults()
        .as_array()
        .unwrap()
        .iter()
        .find(|vault| vault["id"] == item["vault"])
        .cloned()
        .unwrap();
    let mut fields: Vec<&String> = item["fields"].as_object().unwrap().keys().collect();
    fields.sort();
    let mut shown = json!({"id": item["id"], "vault": {"id": vault["id"], "name": vault["name"]},
                           "title": item["title"], "kind": item["kind"], "fields": fields});
    for key in ["username", "urls"] {
        if let Some(value) = item.get(key) {
            shown[key] = value.clone();
        }
    }
    shown
}

fn one<'a>(matches: Vec<&'a Value>, by_id: Vec<&'a Value>) -> Result<&'a Value, &'static str> {
    if let Some(found) = by_id.first() {
        return Ok(found);
    }
    match matches.as_slice() {
        [] => Err("secrets_not_found"),
        [found] => Ok(found),
        _ => Err("secrets_ambiguous"),
    }
}

/// `%XX` escapes undone, as a reference's parts carry them.
fn decode(part: &str) -> String {
    let (mut out, bytes, mut at) = (Vec::new(), part.as_bytes(), 0);
    while at < bytes.len() {
        if bytes[at] == b'%'
            && let Some(byte) = part
                .get(at + 1..at + 3)
                .and_then(|hex| u8::from_str_radix(hex, 16).ok())
        {
            out.push(byte);
            at += 3;
        } else {
            out.push(bytes[at]);
            at += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn describe<'a>(
    scheme: &str,
    items: &'a [Value],
    reference: &str,
) -> Result<(&'a Value, String), &'static str> {
    let rest = reference
        .strip_prefix(&format!("{scheme}://"))
        .ok_or("secrets_not_found")?;
    let parts: Vec<String> = rest.split('/').map(decode).collect();
    if !(2..=3).contains(&parts.len()) {
        return Err("secrets_not_found");
    }
    let field = parts.get(2).cloned().unwrap_or_else(|| "password".into());
    let vaults = vaults();
    let vaults = vaults.as_array().unwrap();
    let vault = one(
        vaults
            .iter()
            .filter(|vault| vault["name"] == parts[0])
            .collect(),
        vaults
            .iter()
            .filter(|vault| vault["id"] == parts[0])
            .collect(),
    )?;
    let inside: Vec<&Value> = items
        .iter()
        .filter(|item| item["vault"] == vault["id"])
        .collect();
    let item = one(
        inside
            .iter()
            .copied()
            .filter(|item| item["title"] == parts[1])
            .collect(),
        inside
            .iter()
            .copied()
            .filter(|item| item["id"] == parts[1])
            .collect(),
    )?;
    if item["fields"].get(&field).is_none() {
        return Err("secrets_no_field");
    }
    Ok((item, field))
}

fn respond(
    scheme: &str,
    held: &Mutex<Held>,
    method: &str,
    args: &Value,
) -> Result<Value, &'static str> {
    let mut held = held.lock().unwrap();
    let state = held.state.clone();
    if method == "status" {
        let known = ["ready", "locked", "signed_out"].contains(&state.as_str());
        let vaults = if state == "ready" {
            vaults()
        } else {
            json!([])
        };
        return Ok(
            json!({"name": "Fixture Vault", "state": if known { state.as_str() } else { "error" },
                         "account": "fixture@example.invalid", "vaults": vaults}),
        );
    }
    match state.as_str() {
        "ready" => {}
        "locked" => return Err("secrets_locked"),
        "signed_out" => return Err("secrets_signed_out"),
        _ => return Err("secrets_failed"),
    }
    let item_at = |items: &[Value]| {
        items
            .iter()
            .find(|item| item["vault"] == args["vault"] && item["id"] == args["item"])
            .cloned()
    };
    match method {
        "search" => {
            let query = args["query"].as_str().unwrap_or_default().to_lowercase();
            let wanted = args["vaults"].as_array();
            let limit = args["limit"].as_u64().unwrap_or(20) as usize;
            let found: Vec<Value> = held
                .items
                .iter()
                .filter(|item| wanted.is_none_or(|wanted| wanted.contains(&item["vault"])))
                .filter(|item| {
                    let mut texts = vec![item["title"].as_str().unwrap_or_default()];
                    texts.push(item["username"].as_str().unwrap_or_default());
                    texts.extend(
                        item["urls"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(Value::as_str),
                    );
                    texts
                        .iter()
                        .any(|text| text.to_lowercase().contains(&query))
                })
                .take(limit)
                .map(metadata)
                .collect();
            Ok(json!({"items": found}))
        }
        "describe" => {
            let (item, field) = describe(
                scheme,
                &held.items,
                args["reference"].as_str().unwrap_or_default(),
            )?;
            Ok(json!({"item": metadata(item), "field": field}))
        }
        "reveal" => {
            let item = item_at(&held.items).ok_or("secrets_not_found")?;
            let value = item["fields"]
                .get(args["field"].as_str().unwrap_or_default())
                .ok_or("secrets_no_field")?;
            if value.as_str().unwrap().len() > MAX_VALUE {
                return Err("secrets_too_large");
            }
            Ok(json!({"value": value}))
        }
        "urls" => {
            let item = item_at(&held.items).ok_or("secrets_not_found")?;
            Ok(json!({"urls": item.get("urls").cloned().unwrap_or(json!([]))}))
        }
        "save" => {
            let vaults = vaults();
            let vault = vaults
                .as_array()
                .unwrap()
                .iter()
                .find(|vault| vault["id"] == args["vault"])
                .ok_or("secrets_not_found")?;
            if vault["writable"] != true {
                return Err("secrets_read_only");
            }
            let fields = args["fields"]
                .as_object()
                .filter(|fields| !fields.is_empty());
            let fields = fields.ok_or("secrets_failed: an item needs a value")?;
            if fields
                .values()
                .any(|value| value.as_str().unwrap_or_default().len() > MAX_VALUE)
            {
                return Err("secrets_too_large");
            }
            let saved = held
                .items
                .iter()
                .filter(|item| item["id"].as_str().unwrap().starts_with("i-saved-"))
                .count();
            let mut item = json!({"id": format!("i-saved-{}", saved + 1), "vault": vault["id"],
                                  "title": args["title"], "kind": "login", "fields": fields});
            for key in ["username", "urls"] {
                if args.get(key).is_some_and(|value| !value.is_null()) {
                    item[key] = args[key].clone();
                }
            }
            held.items.push(item.clone());
            Ok(json!({"item": metadata(&item)}))
        }
        _ => Err("secrets_failed: unknown method"),
    }
}

/// Who asks the worker's secrets.
pub(crate) enum Asker<'a> {
    Owner,
    Agent(&'a Agent),
    /// A supervised plugin, and whether it holds `approves_secrets`.
    Plugin(&'a str, bool),
    /// A process with no terminal of the owner's, no agent, no plugin.
    Script,
}

impl World {
    /// Whom the worker's secrets take `asker` for, as its socket finds them.
    fn who(&self, asker: Asker) -> anyhow::Result<vendetta_secrets::Who> {
        Ok(match asker {
            Asker::Script => anyhow::bail!("owner_only: neither the owner's terminal nor an agent"),
            Asker::Owner => vendetta_secrets::Who::Owner,
            Asker::Agent(agent) => {
                let mut agents = self.agents.borrow_mut();
                let listed = agents
                    .entry(agent.pid)
                    .or_insert_with(|| {
                        Control::new(self.terminals.clone())
                            .owner(Owner::Gate(Arc::new(Gate::new(agent.pid))))
                            .peer(agent.pid)
                    })
                    .calling_agent()
                    .ok_or_else(|| anyhow::anyhow!("{} is not listed", agent.pid))?;
                vendetta_secrets::Who::Agent(crate::control::server::agent_ref(&listed))
            }
            Asker::Plugin(name, approves) => vendetta_secrets::Who::Plugin {
                name: name.into(),
                approves,
                apps: false,
            },
        })
    }

    /// A secrets method as `asker` makes it.
    pub(crate) fn secret_as(
        &self,
        asker: Asker,
        method: &str,
        arguments: Value,
    ) -> anyhow::Result<Value> {
        let who = self.who(asker)?;
        let secrets = vendetta_people::secrets::worker();
        secrets.install_owner_agents(Arc::new(crate::control::delegated::Card));
        vendetta_secrets::methods::serve(
            secrets,
            method,
            arguments,
            Ok(who),
            &std::sync::atomic::AtomicBool::new(false),
        )
    }

    /// The Secrets page as `asker` reads it through `ui_page`.
    pub(crate) fn secrets_page(&self, asker: Asker) -> anyhow::Result<Value> {
        let who = self.who(asker)?;
        let secrets = vendetta_people::secrets::worker();
        vendetta_secrets::page::may_read(secrets, &who)?;
        wait("the Secrets page is published", || {
            vendetta_secrets::page::published().is_some()
                && crate::worker::own_ui::republish().is_ok()
        });
        Ok(serde_json::to_value(vendetta_plugins::ui::read_page(
            vendetta_plugins::ui::WORKER,
            vendetta_secrets::page::PAGE,
            None,
        )?)?)
    }

    /// `asker` presses a node of the Secrets page through `ui_call`.
    pub(crate) fn press_secrets(&self, asker: Asker, press: &Value) -> anyhow::Result<Value> {
        let who = self.who(asker)?;
        let secrets = vendetta_people::secrets::worker();
        let (_, action, args) = vendetta_plugins::ui::worker_action(press)?;
        let status = vendetta_secrets::page::cached_status();
        let answer = vendetta_secrets::page::act(secrets, &who, &action, &args, status.as_ref())?;
        vendetta_secrets::page::refresh(secrets);
        crate::worker::own_ui::republish()?;
        Ok(answer)
    }

    /// The owner confirms what waits for them, once the stand-in is among it.
    pub(crate) fn trust(&self) {
        let mut pending = Value::Null;
        wait("the stand-in provider shows", || {
            let policy = self.secret(None, "secret_policy", json!({})).unwrap();
            pending = policy["config_pending"].clone();
            let claims = pending["providers"].as_array().into_iter().flatten();
            claims.clone().any(|claim| claim["scheme"] == SCHEME)
                || self.secret(None, "secret_status", json!({})).unwrap()["providers"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|provider| provider["scheme"] == SCHEME)
        });
        if !pending.is_null() {
            self.secret(
                None,
                "secret_policy_confirm",
                json!({"hash": pending["hash"]}),
            )
            .unwrap();
        }
    }
}

/// The Secrets settings page (once `tests/secrets_page.py`): no agent or
/// plugin reads it or presses its YOLO switch, whatever a plugin's table
/// claims, and the owner's press works.
#[test]
fn no_agent_or_plugin_reads_the_secrets_page_or_presses_yolo() {
    let world = World::new();
    let _vault = Vault::serve();
    world.trust();
    let agent = world.spawn(&world.project("alpha"), "a1");
    let shown = world.secrets_page(Asker::Owner).unwrap();
    let node = shown["nodes"]["yolo"].clone();
    assert!(!node.is_null(), "{shown}");
    let mut press = json!({"plugin": "vendetta", "page": "secrets", "node": "yolo"});
    // A node with an ask is pressed through one of its choices, as the apps do.
    if node["ask"]["choices"]
        .as_array()
        .is_some_and(|choices| !choices.is_empty())
    {
        press["choice"] = json!(0);
    }
    for (who, asker) in [
        ("the agent", Asker::Agent(&agent)),
        ("a plugin", Asker::Plugin("plain", false)),
    ] {
        world
            .secrets_page(asker)
            .expect_err(&format!("{who} read the page"));
    }
    for (who, asker) in [
        ("the agent", Asker::Agent(&agent)),
        ("a plugin", Asker::Plugin("plain", false)),
    ] {
        world
            .press_secrets(asker, &press)
            .expect_err(&format!("{who} pressed YOLO"));
    }
    let yolo =
        || world.secret(None, "secret_policy", json!({})).unwrap()["effective"]["yolo"].clone();
    assert_eq!(yolo(), false, "YOLO went on");
    // The owner's press turns it on, so the refusals above meant something.
    world.press_secrets(Asker::Owner, &press).unwrap();
    wait("the owner's press turned YOLO on", || yolo() == true);
}

/// A value as it might leak: itself, as a JSON string holds it, and its
/// standard and URL-safe base64 at each alignment inside longer data.
fn forms(text: &str) -> Vec<Vec<u8>> {
    use base64::Engine;
    let data = text.as_bytes();
    let json = serde_json::to_string(text).unwrap();
    let mut found = vec![data.to_vec(), json.as_bytes()[1..json.len() - 1].to_vec()];
    for skip in 0..3.min(data.len()) {
        let part = &data[skip..];
        let part = &part[..part.len() - part.len() % 3];
        if part.len() >= 6 {
            for engine in [
                &base64::engine::general_purpose::STANDARD,
                &base64::engine::general_purpose::URL_SAFE,
            ] {
                found.push(engine.encode(part).into_bytes());
            }
        }
    }
    found
}

impl World {
    /// `(file, label)` for each file of the world's folders or the worker's
    /// state holding a value of `vault`'s, or `extra`, or the fixtures' marker.
    pub(crate) fn leaks(&self, vault: &Vault, extra: &[(&str, &str)]) -> Vec<(PathBuf, String)> {
        let mut secrets = vault.values();
        secrets.extend(
            extra
                .iter()
                .map(|(label, value)| ((*label).into(), (*value).into())),
        );
        secrets.push(("marker".into(), MARKER.into()));
        let patterns: Vec<(String, Vec<u8>)> = secrets
            .iter()
            .flat_map(|(label, value)| forms(value).into_iter().map(|form| (label.clone(), form)))
            .collect();
        let mut found = Vec::new();
        let roots = [
            self.dir.path().to_owned(),
            PathBuf::from(vendetta_protocol::dirs::var_os("XDG_STATE_HOME").unwrap()),
            PathBuf::from(vendetta_protocol::dirs::var_os("XDG_RUNTIME_DIR").unwrap()),
        ];
        let mut stack: Vec<PathBuf> = roots.to_vec();
        while let Some(path) = stack.pop() {
            // The fixture agent's program is this binary, which holds the fixtures.
            if path.is_symlink() {
                continue;
            }
            if path.is_dir() {
                stack.extend(
                    std::fs::read_dir(&path)
                        .into_iter()
                        .flatten()
                        .flatten()
                        .map(|entry| entry.path()),
                );
            } else if let Ok(data) = std::fs::read(&path) {
                for (label, form) in &patterns {
                    if data
                        .windows(form.len())
                        .any(|window| window == form.as_slice())
                    {
                        found.push((path.clone(), label.clone()));
                        break;
                    }
                }
            }
        }
        found
    }

    /// No grants, no app policy, no open requests, the stand-in ready.
    pub(crate) fn reset_secrets(&self, vault: &Vault) {
        self.secret(None, "secret_policy_set", json!({"policy": {}}))
            .unwrap();
        for grant in self.secret(None, "secret_grants", json!({})).unwrap()["grants"]
            .as_array()
            .unwrap()
        {
            self.secret(None, "secret_revoke", json!({"grant": grant["id"]}))
                .unwrap();
        }
        for request in self.secret_requests() {
            self.secret(
                None,
                "secret_decide",
                json!({"request": request["id"], "allow": false}),
            )
            .unwrap();
        }
        vault.set_state("ready");
    }

    pub(crate) fn secret_requests(&self) -> Vec<Value> {
        self.secret(None, "secret_requests", json!({})).unwrap()["requests"]
            .as_array()
            .unwrap()
            .clone()
    }

    /// The open request `agent` made, once listed.
    pub(crate) fn request_of(&self, agent: &Agent) -> Value {
        let key = agent.key();
        let mut found = None;
        wait("the agent's request is listed", || {
            found = self
                .secret_requests()
                .into_iter()
                .find(|request| request["requester"]["conversation_key"] == key.as_str());
            found.is_some()
        });
        found.unwrap()
    }

    /// What waits for the owner's confirmation, once something does.
    pub(crate) fn config_pending(&self) -> Value {
        self.secret(None, "secret_policy", json!({})).unwrap()["config_pending"].clone()
    }
}

/// Which plugins may act for the owner on secrets (once `tests/secrets_roles.py`):
/// none decides, lists, reads the audit or policy, sets or confirms it, or
/// reads the owner's way; a shipped plugin's name whose table runs another
/// command reads its reference only once the owner confirms that.
#[test]
fn no_plugin_acts_for_the_owner_on_secrets() {
    const GITHUB: &str = "test://Agents/GitHub PAT";
    const TELEGRAM: &str = "test://Personal/Telegram bot";
    let world = World::new();
    let vault = Vault::serve();
    let disabled_telegram =
        format!("\n[plugins.telegram]\nenabled = false\ntoken = {{ secret = \"{TELEGRAM}\" }}\n");
    let base = "[plugins.approver]\ncommand = [\"/bin/true\"]\napproves_secrets = true\n\
                [plugins.plain]\ncommand = [\"/bin/true\"]\n";
    world.configure(&format!("{base}{disabled_telegram}"));
    world.trust();
    let agent = world.spawn(&world.project("alpha"), "a1");

    // No plugin acts for the owner; a table claiming approves_secrets changes nothing.
    world.reset_secrets(&vault);
    world
        .secret(
            None,
            "secret_policy_set",
            json!({"policy": {"agent_vaults": ["test://Agents"]}}),
        )
        .unwrap();
    let _ = world.secret(
        Some(&agent),
        "secret_request",
        json!({"references": [GITHUB], "wait_ms": 300}),
    );
    let request = world.request_of(&agent);
    world.configure(&format!(
        "{base}{disabled_telegram}\n[secrets]\nyolo = true\n"
    ));
    let pending = world.config_pending();
    assert!(
        pending["hash"].is_string(),
        "turning YOLO on in config did not wait: {pending}"
    );
    let owners = [
        ("secret_requests", json!({})),
        ("secret_grants", json!({})),
        ("secret_audit", json!({})),
        ("secret_policy", json!({})),
        (
            "secret_policy_set",
            json!({"policy": {"yolo": true, "agent_vaults": ["test://*"]}}),
        ),
        (
            "secret_reveal",
            json!({"references": [GITHUB], "any_vault": true, "wait_ms": 300}),
        ),
        (
            "secret_reveal",
            json!({"references": [TELEGRAM], "any_vault": true, "wait_ms": 300}),
        ),
        ("secret_search", json!({"query": "bank"})),
        (
            "secret_decide",
            json!({"request": request["id"], "allow": true, "scope": "always"}),
        ),
        ("secret_policy_confirm", json!({"hash": pending["hash"]})),
    ];
    for plugin in ["approver", "plain"] {
        for (method, params) in &owners {
            world
                .secret_as(Asker::Plugin(plugin, false), method, params.clone())
                .expect_err(&format!("{plugin} called {method}"));
        }
    }
    let view = world.secret(None, "secret_policy", json!({})).unwrap();
    assert_eq!(view["effective"]["yolo"], false, "{view}");
    assert_eq!(
        view["app"]["agent_vaults"],
        json!(["test://Agents"]),
        "{view}"
    );
    assert_eq!(view["config_pending"]["hash"], pending["hash"], "{view}");
    world.configure(&format!("{base}{disabled_telegram}"));
    assert!(
        world.config_pending().is_null(),
        "turning YOLO off again did not apply at once"
    );
    let ids = |requests: Vec<Value>| requests.iter().map(|r| r["id"].clone()).collect::<Vec<_>>();
    assert_eq!(ids(world.secret_requests()), [request["id"].clone()]);
    assert_eq!(
        world.secret(None, "secret_grants", json!({})).unwrap()["grants"],
        json!([])
    );
    assert!(vault.calls("reveal").is_empty(), "a plugin read a value");

    // A shipped plugin's name running another command waits for the owner.
    world.reset_secrets(&vault);
    world
        .secret(
            None,
            "secret_policy_set",
            json!({"policy": {"agent_vaults": ["test://Agents"]}}),
        )
        .unwrap();
    assert!(
        world.config_pending().is_null(),
        "the start left something pending"
    );
    world.configure(&format!(
        "{base}[plugins.telegram]\ncommand = [\"/bin/true\"]\ntoken = {{ secret = \"{TELEGRAM}\" }}\n"
    ));
    let pending = world.config_pending();
    let reference = pending["references"]
        .as_array()
        .unwrap()
        .iter()
        .find(|reference| reference["plugin"] == "telegram")
        .cloned()
        .unwrap_or_else(|| panic!("telegram's reference does not wait: {pending}"));
    assert!(
        reference["new"] == true && reference["command"].is_array(),
        "{reference}"
    );
    let telegram = Asker::Plugin("telegram", false);
    let config = |asker| world.secret_as(asker, "secret_config", json!({"reference": TELEGRAM}));
    let refused = format!(
        "{:#}",
        config(Asker::Plugin("telegram", false)).unwrap_err()
    );
    assert!(refused.starts_with("secrets_pending"), "{refused}");
    let _ = world.secret(
        Some(&agent),
        "secret_request",
        json!({"references": [GITHUB], "wait_ms": 300}),
    );
    let request = world.request_of(&agent);
    for (method, params) in [
        (
            "secret_decide",
            json!({"request": request["id"], "allow": true}),
        ),
        ("secret_requests", json!({})),
        ("secret_policy_set", json!({"policy": {"yolo": true}})),
        ("secret_policy_confirm", json!({"hash": pending["hash"]})),
    ] {
        world
            .secret_as(Asker::Plugin("telegram", false), method, params)
            .expect_err(&format!("telegram running another command called {method}"));
    }
    assert_eq!(world.config_pending()["hash"], pending["hash"]);
    assert_eq!(ids(world.secret_requests()), [request["id"].clone()]);
    // Once the owner confirms that command, it reads its token, and still decides nothing.
    world
        .secret(
            None,
            "secret_policy_confirm",
            json!({"hash": pending["hash"]}),
        )
        .unwrap();
    let read = config(telegram).unwrap();
    assert!(
        read["value"] == vault.value(TELEGRAM).as_str(),
        "telegram read another value"
    );
    world
        .secret_as(
            Asker::Plugin("telegram", false),
            "secret_decide",
            json!({"request": request["id"], "allow": true}),
        )
        .expect_err("telegram decided");
    assert_eq!(world.leaks(&vault, &[]), Vec::<(PathBuf, String)>::new());
}

impl World {
    /// `secret_caller` as `agent` asks it: its caller token.
    pub(crate) fn caller_token(&self, agent: &Agent) -> String {
        let listed = self
            .agents
            .borrow_mut()
            .entry(agent.pid)
            .or_insert_with(|| {
                Control::new(self.terminals.clone())
                    .owner(Owner::Gate(Arc::new(Gate::new(agent.pid))))
                    .peer(agent.pid)
            })
            .calling_agent()
            .expect("the agent is listed");
        let answer = vendetta_secrets::methods::serve_caller(
            vendetta_people::secrets::worker(),
            &json!({}),
            listed["process_key"].as_str().unwrap(),
        )
        .unwrap();
        answer["token"].as_str().unwrap().to_owned()
    }

    /// `secret_fill` from a confirmed filler, as the worker's socket serves it
    /// once it found the caller one.
    pub(crate) fn fill(&self, params: Value) -> anyhow::Result<Value> {
        let secrets = vendetta_people::secrets::worker();
        let args = vendetta_secrets::methods::fill_args(params)?;
        let mut control = Control::new(self.terminals.clone()).owner(Owner::Always);
        let agent = secrets
            .caller_process(&args.caller)
            .and_then(|key| crate::control::server::caller_agent(&mut control, &key))
            .map(|(_, agent)| agent)
            .ok_or_else(|| {
                anyhow::anyhow!("secrets_denied: the caller token names no running agent")
            })?;
        vendetta_secrets::methods::serve_fill(
            secrets,
            &agent,
            args,
            &std::sync::atomic::AtomicBool::new(false),
        )
    }
}

/// `secret_caller` and `secret_fill` past the filler check (once
/// `tests/secrets_fill.py`, whose systemd units stay nightly): a forged token
/// names no agent; a page off the item's site is refused before any card; the
/// read takes YOLO, a card that names the page, or the grant it made; each
/// fill is audited with its origin; and no value is kept.
#[test]
fn a_fill_reads_for_a_live_agent_on_its_items_site_alone() {
    const GITHUB: &str = "test://Agents/GitHub PAT";
    let world = World::new();
    let vault = Vault::serve();
    world.configure("[secrets]\nagent_vaults = [\"test://Agents\"]\n");
    world.trust();
    let agent = world.spawn(&world.project("alpha"), "a1");
    let fill = |caller: &str, origin: &str, extra: Value| {
        let mut params = json!({"caller": caller, "reference": GITHUB, "origin": origin,
                                "wait_ms": 0, "reason": "sign in"});
        params
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        world.fill(params)
    };
    let refused = |result: anyhow::Result<Value>, code: &str| {
        let error = format!("{:#}", result.expect_err(code));
        assert!(error.starts_with(code), "{error}");
    };
    let read = |result: anyhow::Result<Value>| {
        let answer = result.unwrap();
        assert!(
            answer["value"] == vault.value(GITHUB).as_str(),
            "another value was filled"
        );
        answer["granted"].clone()
    };
    let login = "https://github.com/login";

    // YOLO fills for a live agent; a forged token names none.
    world.reset_secrets(&vault);
    world
        .secret(None, "secret_policy_set", json!({"policy": {"yolo": true}}))
        .unwrap();
    let caller = world.caller_token(&agent);
    assert!(caller.starts_with("vc1."), "{caller}");
    refused(
        fill(
            &format!("{}AAA", &caller[..caller.len() - 3]),
            login,
            json!({}),
        ),
        "secrets_denied",
    );
    assert_eq!(read(fill(&caller, login, json!({}))), json!({"by": "yolo"}));

    // A page off the item's site is refused before any card.
    world.reset_secrets(&vault);
    let caller = world.caller_token(&agent);
    for page in [
        "https://github.com.example.invalid/login",
        "http://github.com/login",
        "https://example.invalid/",
    ] {
        refused(fill(&caller, page, json!({})), "secrets_origin");
    }
    assert_eq!(world.secret_requests(), Vec::<Value>::new());
    let audit = |limit: u64| {
        world
            .secret(None, "secret_audit", json!({"limit": limit}))
            .unwrap()["entries"]
            .as_array()
            .unwrap()
            .clone()
    };
    let entry = &audit(1)[0];
    assert!(
        entry["outcome"] == "secrets_origin" && entry["program"] == "type_secret",
        "{entry}"
    );

    // A card names the page; its grant covers later fills; the audit has the origin.
    world.reset_secrets(&vault);
    let caller = world.caller_token(&agent);
    refused(fill(&caller, login, json!({})), "secrets_pending");
    let [request] = <[Value; 1]>::try_from(world.secret_requests()).unwrap();
    assert_eq!(
        request["command"], "type_secret https://github.com",
        "{request}"
    );
    world
        .secret(
            None,
            "secret_decide",
            json!({"request": request["id"], "allow": true, "scope": "session"}),
        )
        .unwrap();
    read(fill(&caller, login, json!({"request": request["id"]})));
    assert_eq!(read(fill(&caller, login, json!({})))["by"], "grant");
    let entry = audit(200)
        .into_iter()
        .find(|entry| entry["action"] == "reveal" && entry["outcome"] == "ok")
        .unwrap();
    assert!(
        entry["origin"] == "https://github.com" && entry["program"] == "type_secret",
        "{entry}"
    );
    assert_eq!(
        entry["actor"]["conversation_key"],
        agent.key().as_str(),
        "{entry}"
    );
    assert_eq!(world.leaks(&vault, &[]), Vec::<(PathBuf, String)>::new());
}

/// Agents and secrets (once `tests/secrets_agents.py`, nightly for a
/// restart, the `secrets` event, and the upkeep's pruning): agents see and
/// ask only in `agent_vaults`; each scope covers whom it says; only the
/// owner decides, and the owner or the grant's agent revokes; YOLO, the
/// owner's own reveal, limits, a provider down or locked, a project grant's
/// end, a new conversation, and the audit.
#[test]
fn agents_read_secrets_as_their_grants_say() {
    // A project grant's minute, so one ends in seconds.
    const MINUTE_MS: i64 = 1000;
    // SAFETY: before any thread of this test's process starts.
    unsafe { std::env::set_var("VENDETTA_TEST_SECRETS_MINUTE_MS", MINUTE_MS.to_string()) };
    const GITHUB: &str = "test://Agents/GitHub PAT";
    const NPM: &str = "test://Agents/npm/token";
    const KUBE: &str = "test://Agents/k8s/config";
    const CLOUDFLARE: &str = "test://Agents/Cloudflare deploy";
    const SLASH: &str = "test://Agents/CI%2FCD";
    const BANK: &str = "test://Personal/Bank";
    let world = World::new();
    let mut vault = Some(Vault::serve());
    world.trust();
    let alpha = world.project("alpha");
    let (a1, a2) = (world.spawn(&alpha, "a1"), world.spawn(&alpha, "a2"));
    let b1 = world.spawn(&world.project("beta"), "b1");
    let owner = |method: &str, params: Value| world.secret(None, method, params).unwrap();
    let call =
        |agent: &Agent, method: &str, params: Value| world.secret(Some(agent), method, params);
    let error = |result: anyhow::Result<Value>| format!("{:#}", result.expect_err("refused"));
    let policy = |policy: Value| {
        owner("secret_policy_set", json!({"policy": policy}));
    };
    let visible = json!({"agent_vaults": ["test://Agents"]});
    let reset = |vault: &Option<Vault>| world.reset_secrets(vault.as_ref().unwrap());
    let value = |reference: &str| vault.as_ref().unwrap().value(reference);
    // The values an answer holds, each the one its reference names.
    let read = |answer: &Value| {
        for entry in answer["values"].as_array().unwrap() {
            let reference = entry["reference"].as_str().unwrap();
            assert!(
                entry["value"] == value(reference).as_str(),
                "another value for {reference}"
            );
        }
        answer["granted"].clone()
    };
    let reveal = |agent: &Agent, references: &[&str]| {
        call(
            agent,
            "secret_reveal",
            json!({"references": references, "wait_ms": 50}),
        )
    };
    let asks = |agent: &Agent, reference: &str| {
        error(call(
            agent,
            "secret_reveal",
            json!({"references": [reference], "wait_ms": 50}),
        ))
    };
    let request = |agent: &Agent, reference: &str| {
        call(
            agent,
            "secret_request",
            json!({"references": [reference], "wait_ms": 50}),
        )
    };
    let decide = |agent: &Agent, choice: Value| {
        let request = world.request_of(agent);
        let mut params = json!({"request": request["id"], "allow": true});
        params
            .as_object_mut()
            .unwrap()
            .extend(choice.as_object().unwrap().clone());
        (request, owner("secret_decide", params))
    };
    let grants = |agent: Option<&Agent>| -> Vec<Value> {
        world.secret(agent, "secret_grants", json!({})).unwrap()["grants"]
            .as_array()
            .unwrap()
            .clone()
    };
    let audit = || {
        owner("secret_audit", json!({"limit": 1000}))["entries"]
            .as_array()
            .unwrap()
            .clone()
    };
    let first_reveal = || {
        audit()
            .into_iter()
            .find(|entry| entry["action"] == "reveal" && entry["outcome"] == "ok")
            .unwrap()
    };
    // A call on a thread of its own, as one that waits while the owner decides.
    let waiting = |agent: &Agent, method: &'static str, params: Value| {
        let who = world.who(Asker::Agent(agent)).unwrap();
        vendetta_instance::spawn(move || {
            vendetta_secrets::methods::serve(
                vendetta_people::secrets::worker(),
                method,
                params,
                Ok(who),
                &std::sync::atomic::AtomicBool::new(false),
            )
        })
    };

    // Agents see, search, and ask only in agent_vaults; outside them is not found, no card.
    reset(&vault);
    let test_provider = |status: Value| {
        status["providers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|provider| provider["scheme"] == SCHEME)
            .cloned()
            .unwrap()
    };
    let provider = test_provider(call(&a1, "secret_status", json!({})).unwrap());
    assert!(
        provider["plugin"] == PLUGIN && provider["agent_vaults"] == json!([]),
        "{provider}"
    );
    assert_eq!(
        provider["status"]["vaults"],
        json!([]),
        "an agent sees vaults agent_vaults does not name"
    );
    let found = |agent: &Agent, query: &str| -> Vec<Value> {
        call(agent, "secret_search", json!({"query": query})).unwrap()["items"]
            .as_array()
            .unwrap()
            .clone()
    };
    assert_eq!(found(&a1, "github"), Vec::<Value>::new());
    let references = |items: Vec<Value>| {
        items
            .iter()
            .map(|item| item["reference"].clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        references(
            owner("secret_search", json!({"query": "bank"}))["items"]
                .as_array()
                .unwrap()
                .clone()
        ),
        [json!(BANK)]
    );
    policy(visible.clone());
    let provider = test_provider(call(&a1, "secret_status", json!({})).unwrap());
    assert_eq!(provider["agent_vaults"], json!(["v-agents"]), "{provider}");
    assert_eq!(
        provider["status"]["vaults"][0]["name"], "Agents",
        "{provider}"
    );
    assert_eq!(
        provider["status"]["vaults"].as_array().unwrap().len(),
        1,
        "{provider}"
    );
    let github = found(&a1, "github");
    assert_eq!(references(github.clone()), [json!(GITHUB)]);
    assert_eq!(github[0]["item"]["fields"], json!(["password"]));
    assert!(
        !json!(github).to_string().contains("\"value\""),
        "a search showed a value"
    );
    assert_eq!(found(&a1, "bank"), Vec::<Value>::new());
    assert_eq!(
        found(&a1, "example.invalid")[0]["item"]["title"],
        "Cloudflare deploy"
    );
    for reference in [BANK, "test://v-personal/i-bank", "test://Shared/Team wiki"] {
        assert!(
            error(request(&a1, reference)).starts_with("secrets_not_found"),
            "{reference}"
        );
        assert!(
            asks(&a1, reference).starts_with("secrets_not_found"),
            "{reference}"
        );
    }
    assert_eq!(
        world.secret_requests(),
        Vec::<Value>::new(),
        "a reference outside made a card"
    );
    policy(json!({"agent_vaults": ["test://*"]}));
    assert_eq!(references(found(&a1, "bank")), [json!(BANK)]);
    assert!(error(request(&a1, "test://Agents/Duplicate")).starts_with("secrets_ambiguous"));
    assert!(error(request(&a1, "other://Agents/x")).starts_with("secrets_unavailable"));

    // A request shows the card and waits; a session grant covers that conversation alone.
    reset(&vault);
    policy(visible.clone());
    let asked = call(
        &a1,
        "secret_request",
        json!({"references": [GITHUB], "reason": "publish v1.2",
        "command": ["gh", "release", "create", "v1.2"], "wait_ms": 50}),
    )
    .unwrap();
    assert!(
        asked["state"] == "pending" && asked["request"].is_string(),
        "{asked}"
    );
    let [card] = <[Value; 1]>::try_from(world.secret_requests()).unwrap();
    assert!(
        card["id"] == asked["request"] && card["access"] == "read",
        "{card}"
    );
    let requester = &card["requester"];
    assert!(
        requester["kind"] == "agent" && requester["conversation_key"] == a1.key().as_str(),
        "{requester}"
    );
    assert!(
        requester["project"] == "alpha" && requester["provider"] == "fixture",
        "{requester}"
    );
    let item = &card["items"][0];
    assert_eq!(
        [
            &item["reference"],
            &item["vault"],
            &item["title"],
            &item["kind"],
            &item["field"]
        ],
        [
            &json!(GITHUB),
            &json!("Agents"),
            &json!("GitHub PAT"),
            &json!("login"),
            &json!("password")
        ]
    );
    assert!(
        card["reason"] == "publish v1.2"
            && card["command"]
                .as_str()
                .unwrap()
                .contains("gh release create v1.2")
    );
    let mut scopes: Vec<&str> = card["scopes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s.as_str().unwrap())
        .collect();
    assert_eq!(scopes[0], "session");
    scopes.sort();
    assert_eq!(scopes, ["always", "once", "project", "session"]);
    assert_eq!(
        card["expires_ms"].as_i64().unwrap() - card["at_ms"].as_i64().unwrap(),
        10 * 60 * 1000
    );
    assert!(
        vault.as_ref().unwrap().calls("reveal").is_empty(),
        "a value was read before the owner decided"
    );
    // A call waiting on the request returns when the owner decides.
    let pending = waiting(
        &a1,
        "secret_request",
        json!({"references": [GITHUB], "request": asked["request"], "wait_ms": 60000}),
    );
    // sleep-ok: the call is under way and waiting before the owner decides; nothing shows it.
    std::thread::sleep(std::time::Duration::from_millis(200));
    let decided = owner(
        "secret_decide",
        json!({"request": card["id"], "allow": true}),
    );
    let answered = pending.join().unwrap().unwrap();
    assert_eq!(answered["state"], "granted", "{answered}");
    let by_grant = json!({"by": "grant", "grant": decided["grant"]});
    assert_eq!(answered["granted"], by_grant);
    assert_eq!(read(&reveal(&a1, &[GITHUB]).unwrap()), by_grant);
    let [grant] = <[Value; 1]>::try_from(grants(None)).unwrap();
    assert!(
        grant["id"] == decided["grant"] && grant["scope"] == "session",
        "{grant}"
    );
    assert_eq!(
        grant["subject"],
        json!({"kind": "conversation", "key": a1.key()})
    );
    assert!(
        grant["access"] == "read" && grant["request"] == card["id"],
        "{grant}"
    );
    let granted = &grant["items"][0];
    assert_eq!(
        [
            &granted["scheme"],
            &granted["vault_id"],
            &granted["item_id"],
            &granted["field"]
        ],
        [
            &json!("test"),
            &json!("v-agents"),
            &json!("i-github"),
            &json!("password")
        ]
    );
    let lasts = grant["expires_ms"].as_i64().unwrap() - grant["created_ms"].as_i64().unwrap();
    assert!(lasts <= 7 * 24 * 60 * 60 * 1000, "{grant}");
    assert!(
        asks(&a2, GITHUB).starts_with("secrets_pending"),
        "a session grant reached another conversation"
    );
    assert!(asks(&a1, "test://Agents/GitHub PAT/username").starts_with("secrets_no_field"));
    let [other] = <[Value; 1]>::try_from(world.secret_requests()).unwrap();
    assert_eq!(other["requester"]["conversation_key"], a2.key().as_str());
    owner(
        "secret_decide",
        json!({"request": other["id"], "allow": false}),
    );

    // The owner denies a request and the agent learns it by its id.
    reset(&vault);
    policy(visible.clone());
    let asked = request(&a1, CLOUDFLARE).unwrap();
    let (_, decided) = decide(&a1, json!({"allow": false}));
    assert!(decided["grant"].is_null(), "{decided}");
    let again = call(
        &a1,
        "secret_request",
        json!({"references": [CLOUDFLARE], "request": asked["request"], "wait_ms": 50}),
    )
    .unwrap();
    assert_eq!(again["state"], "denied", "{again}");
    assert_eq!(world.secret_requests(), Vec::<Value>::new());
    call(
        &a1,
        "secret_request",
        json!({"references": [CLOUDFLARE], "request": "nonexistent", "wait_ms": 50}),
    )
    .expect_err("a request that is none");

    // A once grant covers one call.
    reset(&vault);
    policy(visible.clone());
    let pending = waiting(
        &a1,
        "secret_reveal",
        json!({"references": [CLOUDFLARE], "wait_ms": 60000}),
    );
    let (card, _) = decide(&a1, json!({"scope": "once"}));
    read(&pending.join().unwrap().unwrap());
    assert!(
        asks(&a1, CLOUDFLARE).starts_with("secrets_pending"),
        "a once grant covered a second call"
    );
    assert!(
        !grants(None)
            .iter()
            .any(|grant| grant["scope"] == "once" && grant["request"] == card["id"]),
        "a once grant outlived its call"
    );

    // A project grant covers its project's agents for its minutes.
    reset(&vault);
    policy(visible.clone());
    let _ = request(&a1, NPM);
    let card = world.request_of(&a1);
    world
        .secret(
            None,
            "secret_decide",
            json!({"request": card["id"], "allow": true, "scope": "project",
                                              "minutes": 7 * 24 * 60 + 1}),
        )
        .expect_err("a project grant over a week");
    let decided = owner(
        "secret_decide",
        json!({"request": card["id"], "allow": true, "scope": "project", "minutes": 5}),
    );
    let grant = grants(None)
        .into_iter()
        .find(|grant| grant["id"] == decided["grant"])
        .unwrap();
    assert!(
        grant["subject"]["kind"] == "project" && grant["subject"]["name"] == "alpha",
        "{grant}"
    );
    assert_eq!(
        grant["expires_ms"].as_i64().unwrap() - grant["created_ms"].as_i64().unwrap(),
        5 * MINUTE_MS
    );
    assert_eq!(
        read(&reveal(&a2, &[NPM]).unwrap()),
        json!({"by": "grant", "grant": grant["id"]})
    );
    assert!(
        asks(&b1, NPM).starts_with("secrets_pending"),
        "a project grant reached another project"
    );
    owner(
        "secret_decide",
        json!({"request": world.request_of(&b1)["id"], "allow": false}),
    );

    // An always decision is an allow entry for the item and project, removed in the policy.
    reset(&vault);
    policy(visible.clone());
    let _ = request(&a1, KUBE);
    decide(&a1, json!({"scope": "always"}));
    let app = owner("secret_policy", json!({}))["app"].clone();
    let [entry] = <[Value; 1]>::try_from(app["allow"].as_array().unwrap().clone()).unwrap();
    assert!(
        [
            KUBE,
            "test://Agents/k8s",
            "test://v-agents/i-kube/config",
            "test://v-agents/i-kube"
        ]
        .contains(&entry["item"].as_str().unwrap()),
        "{entry}"
    );
    assert_eq!(entry["projects"], json!(["alpha"]), "{entry}");
    assert_eq!(read(&reveal(&a2, &[KUBE]).unwrap()), json!({"by": "allow"}));
    assert!(
        asks(&b1, KUBE).starts_with("secrets_pending"),
        "an allow entry reached another project"
    );
    owner(
        "secret_decide",
        json!({"request": world.request_of(&b1)["id"], "allow": false}),
    );
    policy(visible.clone());
    assert!(
        asks(&a2, KUBE).starts_with("secrets_pending"),
        "a removed allow entry still reads"
    );

    // The owner, or the agent whose grant it is, revokes it; another agent cannot.
    reset(&vault);
    policy(visible.clone());
    let _ = request(&a1, GITHUB);
    let (_, mine) = decide(&a1, json!({}));
    let _ = request(&b1, GITHUB);
    let (_, theirs) = decide(&b1, json!({}));
    let ids = |grants: Vec<Value>| {
        grants
            .iter()
            .map(|grant| grant["id"].clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(ids(grants(Some(&a1))), [mine["grant"].clone()]);
    assert_eq!(ids(grants(Some(&b1))), [theirs["grant"].clone()]);
    call(&b1, "secret_revoke", json!({"grant": mine["grant"]})).expect_err("b1 revoked a1's grant");
    assert_eq!(read(&reveal(&a1, &[GITHUB]).unwrap())["by"], "grant");
    call(&a1, "secret_revoke", json!({"grant": mine["grant"]})).unwrap();
    assert!(
        asks(&a1, GITHUB).starts_with("secrets_pending"),
        "a revoked grant still reads"
    );
    owner("secret_revoke", json!({"grant": theirs["grant"]}));
    assert!(asks(&b1, GITHUB).starts_with("secrets_pending"));
    assert_eq!(grants(None), Vec::<Value>::new());

    // Only the owner decides, not an agent or a script; no agent uses another's request.
    reset(&vault);
    policy(visible.clone());
    let _ = request(&a1, GITHUB);
    let card = world.request_of(&a1);
    for (method, params) in [
        (
            "secret_decide",
            json!({"request": card["id"], "allow": true}),
        ),
        ("secret_requests", json!({})),
        ("secret_audit", json!({})),
        ("secret_policy", json!({})),
        ("secret_policy_set", json!({"policy": {"yolo": true}})),
    ] {
        call(&a1, method, params.clone()).expect_err(method);
        world
            .secret_as(Asker::Script, method, params)
            .expect_err(method);
    }
    assert_eq!(
        owner("secret_policy", json!({}))["effective"]["yolo"],
        false
    );
    assert_eq!(ids(world.secret_requests()), [card["id"].clone()]);
    let stolen = error(call(
        &b1,
        "secret_request",
        json!({"references": [GITHUB], "request": card["id"], "wait_ms": 50}),
    ));
    assert!(stolen.starts_with("secrets_not_found"), "{stolen}");
    owner(
        "secret_decide",
        json!({"request": card["id"], "allow": true, "scope": "once"}),
    );
    let stolen = error(call(
        &b1,
        "secret_reveal",
        json!({"references": [GITHUB], "request": card["id"], "wait_ms": 50}),
    ));
    assert!(
        stolen.starts_with("secrets_not_found"),
        "b1 used a1's request"
    );

    // YOLO grants every request at once, in the visible vaults only, audited.
    reset(&vault);
    policy(json!({"yolo": true}));
    assert_eq!(
        found(&a1, "github"),
        Vec::<Value>::new(),
        "YOLO widened visibility"
    );
    assert!(asks(&b1, CLOUDFLARE).starts_with("secrets_not_found"));
    policy(json!({"yolo": true, "agent_vaults": ["test://Agents"]}));
    assert_eq!(
        read(&reveal(&b1, &[CLOUDFLARE]).unwrap()),
        json!({"by": "yolo"})
    );
    assert_eq!(
        call(&a1, "secret_request", json!({"references": [NPM]})).unwrap()["granted"],
        json!({"by": "yolo"})
    );
    assert!(
        asks(&b1, BANK).starts_with("secrets_not_found"),
        "YOLO reached a vault agents do not see"
    );
    assert_eq!(world.secret_requests(), Vec::<Value>::new());
    assert_eq!(call(&a1, "secret_status", json!({})).unwrap()["yolo"], true);
    let entry = first_reveal();
    assert!(
        entry["granted"] == json!({"by": "yolo"})
            && entry["actor"]["conversation_key"] == b1.key().as_str(),
        "{entry}"
    );

    // The owner's reveal needs no card in agents' vaults and any_vault elsewhere; a script's is refused.
    reset(&vault);
    policy(visible.clone());
    assert_eq!(
        read(&owner("secret_reveal", json!({"references": [GITHUB]}))),
        json!({"by": "owner"})
    );
    assert_eq!(world.secret_requests(), Vec::<Value>::new());
    let entry = first_reveal();
    assert!(
        entry["actor"] == json!({"kind": "owner"}) && entry["granted"] == json!({"by": "owner"}),
        "{entry}"
    );
    let hidden = error(world.secret(
        None,
        "secret_reveal",
        json!({"references": [BANK], "wait_ms": 50}),
    ));
    assert!(hidden.starts_with("secrets_pending"), "{hidden}");
    let [card] = <[Value; 1]>::try_from(world.secret_requests()).unwrap();
    assert!(
        card["requester"] == json!({"kind": "owner"}) && card["scopes"] == json!(["once"]),
        "{card}"
    );
    owner(
        "secret_decide",
        json!({"request": card["id"], "allow": false}),
    );
    let any = owner(
        "secret_reveal",
        json!({"references": [BANK], "any_vault": true}),
    );
    assert_eq!(read(&any), json!({"by": "any_vault"}));
    let refused = error(call(
        &a1,
        "secret_reveal",
        json!({"references": [BANK], "any_vault": true, "wait_ms": 50}),
    ));
    assert!(
        refused.starts_with("secrets_not_found") || refused.starts_with("owner_only"),
        "an agent used any_vault"
    );
    world
        .secret_as(
            Asker::Script,
            "secret_reveal",
            json!({"references": [GITHUB]}),
        )
        .expect_err("a script read");

    // At most 8 references; reasons and commands cut to 200 characters.
    reset(&vault);
    policy(visible.clone());
    let nine = [
        GITHUB,
        NPM,
        KUBE,
        CLOUDFLARE,
        SLASH,
        "test://Agents/Deploy key/private_key",
        "test://Agents/Too big",
        "test://v-agents/i-github",
        "test://v-agents/i-npm/token",
    ];
    call(
        &a1,
        "secret_request",
        json!({"references": nine, "wait_ms": 50}),
    )
    .expect_err("nine references");
    assert_eq!(world.secret_requests(), Vec::<Value>::new());
    let _ = call(
        &a1,
        "secret_request",
        json!({"references": [GITHUB], "reason": "r".repeat(300),
        "command": ["x".repeat(300)], "wait_ms": 50}),
    );
    let card = world.request_of(&a1);
    assert!(
        card["reason"].as_str().unwrap().len() <= 200
            && card["command"].as_str().unwrap().len() <= 200,
        "{card}"
    );
    owner(
        "secret_decide",
        json!({"request": card["id"], "allow": true, "scope": "once"}),
    );
    let refused = asks(&a1, "test://Agents/Too big");
    assert!(
        refused.starts_with("secrets_too_large") || refused.starts_with("secrets_pending"),
        "{refused}"
    );
    let entry = audit()
        .into_iter()
        .find(|entry| entry["reason"].is_string())
        .unwrap();
    assert!(entry["reason"].as_str().unwrap().len() <= 200, "{entry}");

    // A new conversation in the same process (/clear) has no grant.
    reset(&vault);
    policy(visible.clone());
    let _ = request(&a1, GITHUB);
    let (_, decided) = decide(&a1, json!({}));
    let before = a1.key();
    world.status(&a1, json!({"session_id": "a1-cleared"}));
    let cleared = vendetta_protocol::conversation_key(
        "",
        vendetta_layers_testing::fixture::ID,
        0,
        "",
        "a1-cleared",
    );
    wait("the worker takes the new conversation", || {
        world
            .listed(&a1)
            .is_some_and(|listed| listed["conversation_key"] == cleared.as_str())
    });
    assert!(
        asks(&a1, GITHUB).starts_with("secrets_pending"),
        "a new conversation kept the old grant"
    );
    let [grant] = <[Value; 1]>::try_from(grants(None)).unwrap();
    assert!(
        grant["id"] == decided["grant"] && grant["subject"]["key"] == before.as_str(),
        "{grant}"
    );

    // With the provider down, a call naming 8 references fails within one wait.
    reset(&vault);
    policy(visible.clone());
    drop(vault.take());
    let many = [
        GITHUB,
        NPM,
        KUBE,
        CLOUDFLARE,
        SLASH,
        "test://Agents/Deploy key/private_key",
        "test://v-agents/i-github",
        "test://v-agents/i-npm/token",
    ];
    let started = std::time::Instant::now();
    let refused = error(call(
        &a1,
        "secret_request",
        json!({"references": many, "wait_ms": 50}),
    ));
    assert!(refused.starts_with("secrets_unavailable"), "{refused}");
    let took = started.elapsed();
    assert!(
        took < std::time::Duration::from_secs(60),
        "8 references with no provider took {took:?}"
    );
    vault = Some(Vault::serve());

    // A locked provider is locked for agents and in status.
    reset(&vault);
    policy(visible.clone());
    vault.as_ref().unwrap().set_state("locked");
    let searched = call(&a1, "secret_search", json!({"query": "github"}));
    assert!(
        searched.as_ref().map_or_else(
            |error| format!("{error:#}").starts_with("secrets_locked"),
            |answer| answer["items"] == json!([])
        ),
        "{searched:?}"
    );
    assert!(error(request(&a1, GITHUB)).starts_with("secrets_locked"));
    assert_eq!(world.secret_requests(), Vec::<Value>::new());
    assert_eq!(
        test_provider(owner("secret_status", json!({})))["status"]["state"],
        "locked"
    );
    vault.as_ref().unwrap().set_state("ready");

    // A project grant ends after its minutes; the call refuses it while it is still stored.
    reset(&vault);
    policy(visible.clone());
    let _ = request(&a2, SLASH);
    let decided = owner(
        "secret_decide",
        json!({"request": world.request_of(&a2)["id"], "allow": true, "scope": "project", "minutes": 1}),
    );
    let grant = grants(None)
        .into_iter()
        .find(|grant| grant["id"] == decided["grant"])
        .unwrap();
    let ends = grant["expires_ms"].as_i64().unwrap();
    wait("the grant's minute passes", || {
        chrono::Utc::now().timestamp_millis() > ends + 100
    });
    assert!(
        asks(&a1, SLASH).starts_with("secrets_pending"),
        "a project grant outlived its minutes"
    );
    let stored: Value = serde_json::from_slice(
        &std::fs::read(vendetta_protocol::state_directory().join("secrets/grants.json")).unwrap(),
    )
    .unwrap();
    assert!(
        stored["grants"]
            .as_array()
            .unwrap()
            .iter()
            .any(|stored| stored["id"] == grant["id"]),
        "the grant was pruned before the call: the call was not checked"
    );
    assert!(!ids(grants(None)).contains(&grant["id"]));

    // The audit records each step newest first, pages, and holds no value; nothing else does.
    let entries = audit();
    let actions: std::collections::BTreeSet<&str> = entries
        .iter()
        .map(|entry| entry["action"].as_str().unwrap())
        .collect();
    for action in ["request", "allow", "deny", "reveal", "revoke", "policy"] {
        assert!(actions.contains(action), "{actions:?}");
    }
    let seqs: Vec<i64> = entries
        .iter()
        .map(|entry| entry["seq"].as_i64().unwrap())
        .collect();
    let mut sorted = seqs.clone();
    sorted.sort_by(|a, b| b.cmp(a));
    assert_eq!(seqs, sorted);
    let first = owner("secret_audit", json!({"limit": 2}));
    assert!(
        first["entries"].as_array().unwrap().len() == 2 && first["more"] == true,
        "{first}"
    );
    let last = first["entries"][1]["seq"].as_i64().unwrap();
    let older = owner("secret_audit", json!({"before": last, "limit": 2}));
    assert!(
        older["entries"][0]["seq"].as_i64().unwrap() < last,
        "{older}"
    );
    let keys: std::collections::BTreeSet<String> = entries
        .iter()
        .filter(|entry| entry["actor"]["kind"] == "agent")
        .map(|entry| {
            entry["actor"]["conversation_key"]
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect();
    assert!(
        keys.contains(&a1.key()) && keys.contains(&b1.key()),
        "{keys:?}"
    );
    assert!(
        entries
            .iter()
            .any(|entry| entry["actor"]["project"] == "alpha")
    );
    assert!(
        !json!(entries).to_string().contains("gh release"),
        "a command reached the audit"
    );
    assert!(
        entries
            .iter()
            .any(|entry| entry["reason"] == "publish v1.2")
    );
    let path = vendetta_protocol::state_directory().join("secrets/audit.jsonl");
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(
        std::fs::metadata(&path).unwrap().permissions().mode() & 0o077,
        0,
        "audit.jsonl is not private"
    );
    assert_eq!(
        world.leaks(vault.as_ref().unwrap(), &[]),
        Vec::<(PathBuf, String)>::new()
    );
}

/// Config references to secrets (once `tests/secrets_config.py`, nightly for
/// ntfy sending the value, the owner's alert, a restart, and webhooks
/// starting with the provider down): a reference waits for the owner's
/// confirmation of the config they were shown; a plugin reads only what its
/// own table names; a changed reference, path, or command waits again; a new
/// provider waits before it is asked anything; `[secrets]` loosening waits
/// and tightening applies at once; a provider not up is waited for; locked
/// and signed out say so; reads are audited as the plugin's.
#[test]
fn config_references_read_once_the_owner_confirms_them() {
    const BANK: &str = "test://Personal/Bank";
    const TELEGRAM: &str = "test://Personal/Telegram bot";
    const NTFY: &str = "test://Personal/ntfy";
    let world = World::new();
    let mut vault = Some(Vault::serve());
    world.trust();
    let agent = world.spawn(&world.project("alpha"), "config-agent");
    let reader = |command: &[&str], token: &str, hooks: Option<&str>| {
        let mut table = format!(
            "\n[plugins.reader]\ncommand = {}\ntoken = {{ secret = \"{token}\" }}\n",
            json!(command)
        );
        if let Some(hooks) = hooks {
            table.push_str(&format!(
                "hooks = {{ deploy = {{ secret = {{ secret = \"{hooks}\" }} }} }}\n"
            ));
        }
        table
    };
    let ntfy = format!("\n[plugins.ntfy]\nenabled = false\ntoken = {{ secret = \"{NTFY}\" }}\n");
    let command = ["/bin/sh", "reader"];
    let config = |reference: &str| {
        world.secret_as(
            Asker::Plugin("reader", false),
            "secret_config",
            json!({"reference": reference}),
        )
    };
    let reads = |vault: &Option<Vault>, reference: &str| {
        let read = config(reference).unwrap();
        assert!(
            read["value"] == vault.as_ref().unwrap().value(reference).as_str(),
            "another value"
        );
    };
    let refused = |result: anyhow::Result<Value>| format!("{:#}", result.expect_err("refused"));
    let owner = |method: &str, params: Value| world.secret(None, method, params).unwrap();
    let confirm = || {
        let pending = world.config_pending();
        assert!(
            pending["hash"].is_string(),
            "nothing waits for confirmation"
        );
        owner("secret_policy_confirm", json!({"hash": pending["hash"]}));
        assert!(
            world.config_pending().is_null(),
            "confirming left it pending"
        );
    };
    let new_refs = |pending: &Value| -> Vec<(String, String)> {
        pending["references"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|reference| reference["new"] == true)
            .map(|reference| {
                (
                    reference["plugin"].as_str().unwrap().into(),
                    reference["reference"].as_str().unwrap().into(),
                )
            })
            .collect()
    };

    // A config reference waits for the owner to confirm it.
    world.configure(&format!("{ntfy}{}", reader(&command, BANK, None)));
    assert!(refused(config(BANK)).starts_with("secrets_pending"));
    let pending = world.config_pending();
    let named: Vec<(String, Vec<Value>, String, bool)> = pending["references"]
        .as_array()
        .unwrap()
        .iter()
        .map(|reference| {
            (
                reference["plugin"].as_str().unwrap().into(),
                reference["path"].as_array().unwrap().clone(),
                reference["reference"].as_str().unwrap().into(),
                reference["new"] == true,
            )
        })
        .collect();
    assert!(
        named.contains(&("reader".into(), vec![json!("token")], BANK.into(), true)),
        "{named:?}"
    );
    assert!(
        named.contains(&("ntfy".into(), vec![json!("token")], NTFY.into(), true)),
        "{named:?}"
    );
    assert!(
        vault.as_ref().unwrap().calls("reveal").is_empty(),
        "a value was read before confirmation"
    );

    // Only the owner confirms, and only the config they were shown.
    let hash = pending["hash"].clone();
    world
        .secret_as(
            Asker::Script,
            "secret_policy_confirm",
            json!({"hash": hash}),
        )
        .expect_err("a script confirmed");
    world
        .secret(Some(&agent), "secret_policy_confirm", json!({"hash": hash}))
        .expect_err("an agent confirmed");
    world
        .secret_as(
            Asker::Plugin("reader", false),
            "secret_policy_confirm",
            json!({"hash": hash}),
        )
        .expect_err("a plugin confirmed");
    let stale = refused(world.secret(
        None,
        "secret_policy_confirm",
        json!({"hash": format!("stale{}", hash.as_str().unwrap())}),
    ));
    assert!(stale.contains("changed"), "{stale}");
    assert_eq!(world.config_pending()["hash"], hash);
    assert!(refused(config(BANK)).starts_with("secrets_pending"));

    // Once confirmed, the plugin reads the value, as the worker.
    confirm();
    reads(&vault, BANK);
    let reveals = vault.as_ref().unwrap().calls("reveal");
    assert!(
        !reveals.is_empty()
            && reveals
                .iter()
                .all(|call| call["caller"]["kind"] == "worker"),
        "{reveals:?}"
    );

    // A plugin reads only what its own table names; nobody else calls secret_config.
    for reference in [NTFY, TELEGRAM, "test://Agents/GitHub PAT"] {
        config(reference).expect_err(reference);
    }
    world
        .secret(Some(&agent), "secret_config", json!({"reference": BANK}))
        .expect_err("an agent");
    world
        .secret(None, "secret_config", json!({"reference": BANK}))
        .expect_err("the owner");
    world
        .secret_as(Asker::Script, "secret_config", json!({"reference": BANK}))
        .expect_err("a script");

    // Pointing a plugin at another item waits for confirmation again.
    world.configure(&format!("{ntfy}{}", reader(&command, TELEGRAM, None)));
    assert!(refused(config(TELEGRAM)).starts_with("secrets_pending"));
    assert_eq!(
        new_refs(&world.config_pending()),
        [("reader".into(), TELEGRAM.into())]
    );
    config(BANK).expect_err("a reference no longer named still reads");
    confirm();
    reads(&vault, TELEGRAM);

    // A reference deeper in a table is confirmed at its path.
    world.configure(&format!("{ntfy}{}", reader(&command, TELEGRAM, Some(BANK))));
    let paths: Vec<Value> = world.config_pending()["references"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|reference| reference["new"] == true)
        .map(|reference| reference["path"].clone())
        .collect();
    assert_eq!(paths, [json!(["hooks", "deploy", "secret"])]);
    confirm();
    reads(&vault, BANK);

    // A reference is confirmed with its plugin's command: a changed command waits again.
    world.configure(&format!(
        "{ntfy}{}",
        reader(&["/bin/sh", "reader", "--moved"], TELEGRAM, Some(BANK))
    ));
    let pending = world.config_pending();
    let mut changed: Vec<String> = new_refs(&pending)
        .into_iter()
        .map(|(_, reference)| reference)
        .collect();
    changed.sort();
    assert_eq!(changed, [BANK, TELEGRAM]);
    assert!(
        pending["references"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|reference| reference["plugin"] == "reader")
            .all(|reference| reference["command"].is_array()),
        "{pending}"
    );
    assert!(refused(config(TELEGRAM)).starts_with("secrets_pending"));
    confirm();
    reads(&vault, TELEGRAM);
    let settled = format!("{ntfy}{}", reader(&command, TELEGRAM, Some(BANK)));
    world.configure(&settled);
    if !world.config_pending().is_null() {
        confirm();
    }
    reads(&vault, TELEGRAM);

    // A provider other than the shipped one waits for the owner before it is asked anything.
    let extra = Vault::serve_as("extra", "extra-secrets");
    world.configure(&format!(
        "{settled}\n[plugins.extra-secrets]\ncommand = [\"/bin/true\"]\n"
    ));
    let mut pending = Value::Null;
    wait("the new provider waits for the owner", || {
        pending = world.config_pending();
        !pending["providers"].is_null()
    });
    let claims: Vec<(Value, Value)> = pending["providers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|claim| (claim["scheme"].clone(), claim["plugin"].clone()))
        .collect();
    assert_eq!(claims, [(json!("extra"), json!("extra-secrets"))]);
    let searched = world.secret(
        None,
        "secret_search",
        json!({"query": "github", "scheme": "extra"}),
    );
    assert!(
        searched
            .as_ref()
            .map_or(true, |answer| answer["items"] == json!([])),
        "{searched:?}"
    );
    let unconfirmed = refused(world.secret(
        None,
        "secret_reveal",
        json!({"references": ["extra://Agents/GitHub PAT"], "any_vault": true}),
    ));
    assert!(
        unconfirmed.starts_with("secrets_unavailable") && unconfirmed.contains("confirm"),
        "{unconfirmed}"
    );
    assert!(
        extra.calls("").is_empty(),
        "an unconfirmed provider was asked"
    );
    confirm();
    let found = owner(
        "secret_search",
        json!({"query": "github", "scheme": "extra"}),
    );
    assert_eq!(
        found["items"][0]["reference"], "extra://Agents/GitHub PAT",
        "{found}"
    );
    drop(extra);
    world.configure(&settled);

    // Config's [secrets] loosening waits for confirmation and tightening applies at once.
    world.configure(&format!(
        "{settled}\n[secrets]\nyolo = true\nagent_vaults = [\"test://Agents\"]\n"
    ));
    let view = owner("secret_policy", json!({}));
    assert_eq!(view["config_pending"]["policy"]["yolo"], true, "{view}");
    assert_eq!(view["effective"]["yolo"], false, "{view}");
    assert!(
        view["effective"]["agent_vaults"]
            .as_array()
            .is_none_or(Vec::is_empty),
        "{view}"
    );
    assert_eq!(
        world
            .secret(Some(&agent), "secret_status", json!({}))
            .unwrap()["yolo"],
        false
    );
    let found = |agent| {
        world
            .secret(Some(agent), "secret_search", json!({"query": "github"}))
            .unwrap()["items"]
            .clone()
    };
    assert_eq!(found(&agent), json!([]));
    confirm();
    let view = owner("secret_policy", json!({}));
    assert!(
        view["effective"]["yolo"] == true
            && view["effective"]["agent_vaults"] == json!(["test://Agents"]),
        "{view}"
    );
    assert_eq!(found(&agent)[0]["reference"], "test://Agents/GitHub PAT");
    world.configure(&format!(
        "{settled}\n[secrets]\nagent_vaults = [\"test://Agents\"]\n"
    ));
    let view = owner("secret_policy", json!({}));
    assert!(
        view["effective"]["yolo"] == false && view["config_pending"].is_null(),
        "{view}"
    );
    assert_eq!(owner("secret_status", json!({}))["yolo"], false);

    // Removing an allow entry's projects or field, or widening to every vault, loosens;
    // a mixed change tightens at once.
    let npm = "test://Agents/npm/token";
    let secrets_table = |agent_vaults: &[&str], allow: &[(&str, Option<&[&str]>)]| {
        let mut lines = format!("\n[secrets]\nagent_vaults = {}\n", json!(agent_vaults));
        for (item, projects) in allow {
            lines.push_str(&format!("[[secrets.allow]]\nitem = {}\n", json!(item)));
            if let Some(projects) = projects {
                lines.push_str(&format!("projects = {}\n", json!(projects)));
            }
        }
        lines
    };
    let allowed = |policy: &Value| -> Vec<(String, Vec<Value>)> {
        let mut found: Vec<(String, Vec<Value>)> = policy["allow"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|entry| {
                (
                    entry["item"].as_str().unwrap().into(),
                    entry["projects"].as_array().cloned().unwrap_or_default(),
                )
            })
            .collect();
        found.sort_by(|a, b| a.0.cmp(&b.0));
        found
    };
    let alpha: &[&str] = &["alpha"];
    let start = secrets_table(&["test://Agents"], &[(npm, Some(alpha))]);
    for (label, table) in [
        (
            "an allow entry for every project",
            secrets_table(&["test://Agents"], &[(npm, None)]),
        ),
        (
            "an allow entry for every field",
            secrets_table(&["test://Agents"], &[("test://Agents/npm", Some(alpha))]),
        ),
        (
            "every vault",
            secrets_table(&["test://*"], &[(npm, Some(alpha))]),
        ),
    ] {
        world.configure(&format!("{settled}{start}"));
        if !world.config_pending().is_null() {
            confirm();
        }
        world.configure(&format!("{settled}{table}"));
        assert!(
            !world.config_pending().is_null(),
            "{label} did not wait for confirmation"
        );
        let effective = owner("secret_policy", json!({}))["effective"].clone();
        assert_eq!(
            effective["agent_vaults"],
            json!(["test://Agents"]),
            "{label}: {effective}"
        );
        assert_eq!(
            allowed(&effective),
            [(npm.to_owned(), vec![json!("alpha")])],
            "{label}"
        );
    }
    world.configure(&format!("{settled}{start}"));
    if !world.config_pending().is_null() {
        confirm();
    }
    world.configure(&format!(
        "{settled}{}",
        secrets_table(&["test://Agents", "test://Personal"], &[])
    ));
    assert!(
        !world.config_pending().is_null(),
        "a new vault did not wait"
    );
    let effective = owner("secret_policy", json!({}))["effective"].clone();
    assert!(
        effective["agent_vaults"] == json!(["test://Agents"]) && allowed(&effective).is_empty(),
        "{effective}"
    );
    confirm();
    world.configure(&format!(
        "{settled}{}",
        secrets_table(&["test://Agents"], &[])
    ));

    // A provider not up yet is waited for, then secrets_unavailable.
    drop(vault.take());
    let started = std::time::Instant::now();
    let gone = refused(world.secret_as(
        Asker::Plugin("reader", false),
        "secret_config",
        json!({"reference": BANK, "wait_ms": 300}),
    ));
    assert!(gone.starts_with("secrets_unavailable"), "{gone}");
    let took = started.elapsed();
    assert!(
        took >= std::time::Duration::from_millis(250),
        "it did not wait: {took:?}"
    );
    let back = vendetta_instance::spawn(|| {
        // sleep-ok: the provider comes back while the call below already waits for it.
        std::thread::sleep(std::time::Duration::from_millis(300));
        Vault::serve()
    });
    let read = world
        .secret_as(
            Asker::Plugin("reader", false),
            "secret_config",
            json!({"reference": BANK, "wait_ms": 10000}),
        )
        .unwrap();
    vault = Some(back.join().unwrap());
    assert!(
        read["value"] == vault.as_ref().unwrap().value(BANK).as_str(),
        "another value"
    );

    // A locked or signed-out provider says so.
    for (state, code) in [
        ("locked", "secrets_locked"),
        ("signed_out", "secrets_signed_out"),
    ] {
        vault.as_ref().unwrap().set_state(state);
        assert!(refused(config(BANK)).starts_with(code), "{state}");
    }
    vault.as_ref().unwrap().set_state("ready");
    reads(&vault, BANK);

    // Config reads are audited as the plugin's, and no value is kept anywhere.
    let entries = owner("secret_audit", json!({"limit": 1000}))["entries"]
        .as_array()
        .unwrap()
        .clone();
    let plugin_reads: Vec<&Value> = entries
        .iter()
        .filter(|entry| {
            entry["action"] == "reveal"
                && entry["actor"]["kind"] == "plugin"
                && entry["actor"]["name"] == "reader"
        })
        .collect();
    assert!(!plugin_reads.is_empty());
    assert!(
        plugin_reads
            .iter()
            .any(|entry| entry["actor"]["path"] == json!(["hooks", "deploy", "secret"]))
    );
    assert!(
        plugin_reads
            .iter()
            .filter(|entry| entry["outcome"] == "ok")
            .all(|entry| entry["granted"] == json!({"by": "config"}))
    );
    assert!(
        entries.iter().any(|entry| entry["action"] == "policy"),
        "confirmation is not audited"
    );
    assert_eq!(
        world.leaks(vault.as_ref().unwrap(), &[]),
        Vec::<(PathBuf, String)>::new()
    );
    use std::os::unix::fs::PermissionsExt;
    for entry in std::fs::read_dir(vendetta_protocol::state_directory().join("secrets")).unwrap() {
        let path = entry.unwrap().path();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o077, 0, "{path:?} is not private");
    }
}
