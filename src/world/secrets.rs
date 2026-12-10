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

fn held() -> &'static Mutex<Held> {
    static HELD: OnceLock<Mutex<Held>> = OnceLock::new();
    HELD.get_or_init(|| {
        Mutex::new(Held {
            state: "ready".into(),
            items: items(),
            calls: Vec::new(),
        })
    })
}

/// The stand-in, serving from now on.
pub(crate) struct Vault;

impl Vault {
    /// Declares `secrets-test` and answers its calls.
    pub(crate) fn serve() -> Self {
        static PAGE: std::sync::Once = std::sync::Once::new();
        let methods = ["status", "search", "describe", "reveal", "urls", "save"]
            .map(|name| json!({"name": name, "callers": []}));
        let declared: ServiceDeclaration = serde_json::from_value(
            json!({"name": format!("secrets-{SCHEME}"), "methods": methods}),
        )
        .unwrap();
        vendetta_plugins::services::set(CONNECTION, PLUGIN, &[declared]).unwrap();
        // The Secrets page kept current, as the worker's start keeps it.
        PAGE.call_once(|| {
            vendetta_secrets::page::start(vendetta_people::secrets::worker(), Vec::new, || {
                let _ = crate::worker::own_ui::republish();
            })
        });
        vendetta_plugins::services::install(Box::new(|event| {
            if let Event::ServiceCall { call, .. } = event {
                let call = *call;
                vendetta_instance::spawn(move || answer(call));
            }
        }));
        Self
    }

    /// `ready`, `locked`, `signed_out`, or `error`.
    pub(crate) fn set_state(&self, state: &str) {
        held().lock().unwrap().state = state.into();
    }

    /// The calls it heard of `method`: caller and arguments, no values.
    pub(crate) fn calls(&self, method: &str) -> Vec<Value> {
        held()
            .lock()
            .unwrap()
            .calls
            .iter()
            .filter(|call| call["method"] == method)
            .cloned()
            .collect()
    }

    /// The value `reference` names, as the stand-in resolves it.
    pub(crate) fn value(&self, reference: &str) -> String {
        let held = held().lock().unwrap();
        let (item, field) = describe(&held.items, reference).unwrap();
        item["fields"][field].as_str().unwrap().to_owned()
    }

    /// Every value it holds, by `ITEM/FIELD`.
    pub(crate) fn values(&self) -> Vec<(String, String)> {
        held()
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
        vendetta_plugins::services::forget(CONNECTION);
    }
}

fn answer(call: u64) {
    let Ok(taken) = vendetta_plugins::services::take(CONNECTION, call) else {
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
    held()
        .lock()
        .unwrap()
        .calls
        .push(json!({"method": taken.method, "caller": taken.caller, "args": shown}));
    let result = respond(&taken.method, &args).map_err(|code| code.to_owned());
    let _ = vendetta_plugins::services::reply(CONNECTION, call, result);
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

fn describe<'a>(items: &'a [Value], reference: &str) -> Result<(&'a Value, String), &'static str> {
    let rest = reference
        .strip_prefix(&format!("{SCHEME}://"))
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

fn respond(method: &str, args: &Value) -> Result<Value, &'static str> {
    let mut held = held().lock().unwrap();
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
            let (item, field) =
                describe(&held.items, args["reference"].as_str().unwrap_or_default())?;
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
}

impl World {
    /// Whom the worker's secrets take `asker` for, as its socket finds them.
    fn who(&self, asker: Asker) -> anyhow::Result<vendetta_secrets::Who> {
        Ok(match asker {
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
