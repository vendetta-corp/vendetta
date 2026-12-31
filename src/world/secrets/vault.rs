//! The stand-in password manager in process (once `tests/stand_in_secrets.py`):
//! `secrets-test` declared in the worker's services registry as the plugin
//! `fake-secrets`, its calls answered here over made-up vaults whose values
//! are printed nowhere. A test sets its state (`locked`, `signed_out`,
//! `error`), reads its call log, and asks the worker's secrets as the owner,
//! an agent, or a plugin.

use super::super::*;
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
    /// Started with its table as the config had it, for as long as it serves.
    _started: std::sync::Arc<vendetta_plugins::started::Started>,
}

impl Vault {
    /// `fake-secrets` serving `secrets-test`, as the tests use it.
    pub(crate) fn serve() -> Self {
        Self::serve_as(SCHEME, PLUGIN)
    }

    /// Plugin `plugin` declaring `secrets-SCHEME` and answering its calls.
    pub(crate) fn serve_as(scheme: &str, plugin: &str) -> Self {
        Self::declare(scheme, plugin)
    }

    /// `fake-secrets` serving `secrets-test` to `worker`, whose loop runs:
    /// its service calls come here, none to its plugins.
    pub(crate) fn serve_in(worker: &super::super::worker::Worker) -> Self {
        worker.run(|| Self::declare(SCHEME, PLUGIN))
    }

    fn declare(scheme: &str, plugin: &str) -> Self {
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
        let config = std::fs::read_to_string(vendetta_people::secrets::config_path());
        let config: toml::Table = config.unwrap_or_default().parse().unwrap_or_default();
        let table = config.get("plugins").and_then(|all| all.get(plugin));
        let started = vendetta_plugins::started::with(plugin, table.cloned());
        vendetta_plugins::services::set(connection, plugin, &[declared]).unwrap();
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
            _started: started,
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
