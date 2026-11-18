use super::*;
use serde::de::DeserializeOwned;

const NOW: u64 = 1_800_000_000_000;
const HOUR: u64 = 60 * 60 * 1000;

fn from<T: DeserializeOwned>(value: Value) -> T {
    serde_json::from_value(value).expect("fixture reads")
}

fn status() -> StatusAnswer {
    from(
        json!({"yolo": false, "providers": [{"scheme": "pass", "plugin": "proton-pass",
        "status": {"name": "Proton Pass", "state": "ready", "account": "owner@example.com",
            "vaults": [{"id": "v1", "name": "Agents", "writable": true},
                {"id": "v2", "name": "Personal", "writable": true},
                {"id": "v3", "name": "Shared", "writable": false}]},
        "agent_vaults": ["v1", "v3"]}]}),
    )
}

fn config() -> Value {
    json!({"agent_vaults": ["pass://Shared"],
        "allow": [{"item": "pass://Agents/Deploy key", "projects": ["site"]}]})
}

fn app() -> Value {
    json!({"agent_vaults": ["pass://v1"], "save_vaults": ["pass://v1"],
        "allow": [{"item": "pass://Agents/GitHub PAT", "projects": ["vendetta"]}]})
}

fn policy(pending: bool) -> PolicyView {
    let mut view = json!({
        "effective": {"agent_vaults": ["pass://Shared", "pass://v1"], "save_vaults": ["pass://v1"],
            "allow": [{"item": "pass://Agents/Deploy key", "projects": ["site"]},
                {"item": "pass://Agents/GitHub PAT", "projects": ["vendetta"]}]},
        "config": config(), "app": app()});
    if pending {
        view["config_pending"] = json!({"hash": "h1",
            "policy": {"yolo": true, "agent_vaults": ["pass://Shared", "pass://*"],
                "allow": [{"item": "pass://Agents/Deploy key", "projects": ["site"]},
                    {"item": "pass://Agents/npm/token"}]},
            "references": [
                {"plugin": "telegram", "path": ["token"], "reference": "pass://Vendetta/Telegram bot", "new": true},
                {"plugin": "discord", "path": ["token"], "reference": "pass://Vendetta/Discord bot", "new": false}]});
    }
    from(view)
}

fn grants() -> Vec<Grant> {
    from(json!([
        {"id": "g1", "subject": {"kind": "conversation", "key": "claude:abc"}, "access": "read",
            "scope": "session", "created_ms": NOW - HOUR, "expires_ms": NOW + 6 * HOUR + 30_000,
            "request": "r1", "items": [{"scheme": "pass", "vault_id": "v1", "vault": "Agents",
                "item_id": "i1", "title": "GitHub PAT", "field": "password"}]},
        {"id": "g2", "subject": {"kind": "project", "name": "vendetta"}, "access": "save",
            "scope": "project", "created_ms": NOW - 2 * HOUR, "expires_ms": NOW + 72 * HOUR,
            "request": "r2", "items": [{"scheme": "pass", "vault_id": "v1", "vault": "Agents"}]},
        {"id": "g3", "subject": {"kind": "conversation", "key": "claude:old"}, "access": "read",
            "scope": "session", "created_ms": NOW - 9 * HOUR, "expires_ms": NOW - 1,
            "request": "r3", "items": [{"scheme": "pass", "vault_id": "v1", "vault": "Agents",
                "item_id": "i2", "title": "Old", "field": "password"}]},
    ]))
}

fn audit() -> AuditAnswer {
    from(json!({"more": true, "entries": [
        {"seq": 4, "at_ms": NOW - 1000, "action": "reveal", "outcome": "ok",
            "actor": {"kind": "agent", "conversation_key": "claude:abc", "title": "Release",
                "provider": "claude", "project": "vendetta"},
            "items": [{"scheme": "pass", "vault": "Agents", "title": "GitHub PAT", "field": "password"}],
            "granted": {"by": "grant", "grant": "g1"}, "scope": "session", "program": "gh",
            "reason": "publish\nv1.2\u{1b}[31m"},
        {"seq": 3, "at_ms": NOW - 2000, "action": "deny", "outcome": "ok",
            "actor": {"kind": "plugin", "name": "telegram"},
            "items": [{"scheme": "pass", "vault": "Agents", "title": "npm"}]},
        {"seq": 2, "at_ms": NOW - 3000, "action": "reveal", "outcome": "secrets_locked",
            "actor": {"kind": "plugin", "name": "discord", "path": ["token"]},
            "items": [{"scheme": "pass", "vault": "Vendetta", "title": "Discord bot"}],
            "granted": {"by": "config"}},
        {"seq": 1, "at_ms": NOW - 4000, "action": "policy", "outcome": "ok",
            "actor": {"kind": "owner"}},
    ]}))
}

fn chats() -> Vec<ChatApprovals> {
    vec![
        ChatApprovals {
            plugin: "telegram".into(),
            title: "Telegram".into(),
            config: true,
            app: true,
        },
        ChatApprovals {
            plugin: "discord".into(),
            title: "Discord".into(),
            config: false,
            app: true,
        },
    ]
}

struct Fixture {
    status: StatusAnswer,
    policy: PolicyView,
    grants: Vec<Grant>,
    audit: AuditAnswer,
    chats: Vec<ChatApprovals>,
    titles: BTreeMap<String, String>,
}

impl Fixture {
    fn new(pending: bool) -> Self {
        Self {
            status: status(),
            policy: policy(pending),
            grants: grants(),
            audit: audit(),
            chats: chats(),
            titles: BTreeMap::from([("claude:abc".to_owned(), "Release".to_owned())]),
        }
    }

    fn input(&self) -> Input<'_> {
        Input {
            status: &self.status,
            policy: &self.policy,
            grants: &self.grants,
            audit: &self.audit,
            approvals: &self.chats,
            titles: &self.titles,
            now_ms: NOW,
        }
    }

    fn page(&self) -> Value {
        page(&self.input())
    }
}

fn children(page: &Value, key: &str) -> Vec<String> {
    page["nodes"][key]["children"]
        .as_array()
        .unwrap_or_else(|| panic!("{key} has children"))
        .iter()
        .map(|child| child.as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn the_page_and_its_contribution_pass_the_workers_checks() {
    let fixture = Fixture::new(true);
    let (contribution, (id, page)) = ui(&fixture.input());
    let mut params = page.clone();
    params["page"] = json!(id);
    let connection = 7_401;
    let plugin = "secrets-page-test";
    crate::plugins::ui::set_page(connection, plugin, &params).expect("the page passes");
    crate::plugins::ui::set_contributions(
        connection,
        plugin,
        &json!([contribution]),
        &Value::Null,
        &Value::Null,
    )
    .expect("the contribution passes");
    crate::plugins::ui::forget(connection);

    assert_eq!(
        contribution,
        json!({"id": "secrets", "slot": "settings", "label": "Secrets", "icon": {"symbol": "key"},
            "order": 10, "on": {"page": "secrets"}, "badge": 1})
    );
    assert_eq!(
        children(&page, "top"),
        [
            "head",
            "confirm",
            "providers",
            "vaults",
            "saves",
            "free",
            "grants",
            "approvals",
            "activity"
        ]
    );
    assert_eq!(page["title"], "Secrets");
    assert_eq!(
        page["nodes"]["head"]["subtitle"],
        "Config changes wait for you"
    );
}

#[test]
fn without_a_pending_config_there_is_no_badge_and_the_header_tells_the_state() {
    let fixture = Fixture::new(false);
    let input = fixture.input();
    assert!(contribution(&input).get("badge").is_none());
    let page = fixture.page();
    assert!(page["nodes"].get("confirm").is_none());
    assert_eq!(
        page["nodes"]["head"]["subtitle"],
        "Proton Pass ready · 2 grants"
    );

    let mut fixture = Fixture::new(false);
    fixture.status.providers.clear();
    fixture.grants.clear();
    fixture.policy.effective.yolo = true;
    let page = fixture.page();
    assert_eq!(
        page["nodes"]["head"]["subtitle"],
        "No password manager running · YOLO on"
    );
    assert_eq!(
        children(&page, "providers"),
        ["providers:empty"],
        "an empty provider section says what to turn on"
    );
    assert!(page["nodes"].get("vaults").is_none());
    assert!(page["nodes"].get("saves").is_none());
    assert!(page["nodes"].get("grants").is_none());
}

#[test]
fn providers_show_their_state_and_account() {
    let mut fixture = Fixture::new(false);
    let page = fixture.page();
    assert_eq!(
        page["nodes"]["provider:pass"],
        json!({"kind": "toggle_row", "title": "Proton Pass", "detail": "owner@example.com · pass://",
            "status": "Ready", "tone": "ok"})
    );
    fixture.status.providers[0].status.state = ProviderState::SignedOut;
    fixture.status.providers[0].status.account = None;
    let page = fixture.page();
    let row = &page["nodes"]["provider:pass"];
    assert_eq!(
        (&row["status"], &row["tone"], &row["detail"]),
        (&json!("Signed out"), &json!("ask"), &json!("pass://"))
    );
    assert!(row.get("on").is_none(), "a provider is no switch");
}

#[test]
fn vault_switches_follow_what_agents_see_and_lock_what_config_holds() {
    let page = Fixture::new(false).page();
    let nodes = &page["nodes"];
    assert_eq!(
        children(&page, "vaults"),
        ["vault:pass:v1", "vault:pass:v2", "vault:pass:v3"]
    );
    assert_eq!(
        nodes["vault:pass:v1"],
        json!({"kind": "toggle_row", "title": "Agents", "detail": "Proton Pass", "value": true,
            "on": {"action": "agents_see", "args": {"scheme": "pass", "vault": "v1", "name": "Agents", "on": false}}})
    );
    assert_eq!(nodes["vault:pass:v2"]["value"], false);
    assert_eq!(nodes["vault:pass:v2"]["on"]["args"]["on"], true);
    assert!(nodes["vault:pass:v2"].get("locked").is_none());
    let shared = &nodes["vault:pass:v3"];
    assert_eq!(shared["detail"], "Proton Pass · read only");
    assert_eq!(
        (&shared["locked"], &shared["status"]),
        (&json!(true), &json!("in config"))
    );

    // Saves: writable vaults agents see, only.
    assert_eq!(children(&page, "saves"), ["save:pass:v1"]);
    assert_eq!(nodes["save:pass:v1"]["value"], true);
    assert_eq!(nodes["save:pass:v1"]["on"]["action"], "save_vault");
    assert!(nodes["save:pass:v1"].get("locked").is_none());
}

#[test]
fn yolo_asks_before_it_turns_on_and_config_locks_it() {
    let mut fixture = Fixture::new(false);
    let page = fixture.page();
    let yolo = &page["nodes"]["yolo"];
    assert_eq!(yolo["value"], false);
    assert_eq!(yolo["on"], json!({"action": "yolo", "args": {"on": true}}));
    assert_eq!(yolo["ask"]["choices"][0]["style"], "destructive");
    assert_eq!(yolo["ask"]["choices"][0]["on"], yolo["on"]);
    assert!(yolo.get("locked").is_none());

    fixture.policy.effective.yolo = true;
    let page = fixture.page();
    let yolo = &page["nodes"]["yolo"];
    assert_eq!(yolo["on"], json!({"action": "yolo", "args": {"on": false}}));
    assert!(yolo.get("ask").is_none(), "turning off asks nothing");

    fixture.policy.config.yolo = true;
    let page = fixture.page();
    assert_eq!(page["nodes"]["yolo"]["locked"], true);
    assert_eq!(page["nodes"]["yolo"]["status"], "in config");
}

#[test]
fn allow_entries_from_config_are_marked_and_the_apps_have_remove() {
    let page = Fixture::new(false).page();
    let free = children(&page, "free");
    assert_eq!(free.len(), 3);
    assert_eq!(free[0], "yolo");
    let config = &page["nodes"][&free[1]];
    assert!(free[1].starts_with("allow:config:"));
    assert_eq!(config["title"], "Deploy key");
    assert_eq!(config["detail"], "pass://Agents/Deploy key · site");
    assert_eq!(config["status"], "in config");
    assert!(config.get("actions").is_none());
    let app = &page["nodes"][&free[2]];
    assert!(free[2].starts_with("allow:app:"));
    assert_eq!(app["title"], "GitHub PAT");
    let remove = &app["actions"][0];
    assert_eq!(remove["label"], "Remove");
    assert_eq!(
        remove["on"],
        json!({"action": "allow_remove", "args": {"item": "pass://Agents/GitHub PAT", "projects": ["vendetta"]}})
    );
    assert_eq!(remove["ask"]["choices"][0]["on"], remove["on"]);
}

#[test]
fn a_pending_config_lists_what_it_loosens_and_confirms_by_hash() {
    let page = Fixture::new(true).page();
    let nodes = &page["nodes"];
    let rows: Vec<(String, String)> = children(&page, "confirm")
        .iter()
        .filter(|key| nodes[key.as_str()]["kind"] == "toggle_row")
        .map(|key| {
            (
                nodes[key.as_str()]["title"].as_str().unwrap().to_owned(),
                nodes[key.as_str()]["detail"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    let rows: Vec<(&str, &str)> = rows.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
    assert_eq!(
        rows,
        [
            (
                "YOLO on",
                "Agents get every secret they ask for in the vaults they see"
            ),
            ("pass://*", "Agents see every vault"),
            (
                "npm",
                "pass://Agents/npm/token · read without asking · every project"
            ),
            ("telegram · token", "Reads pass://Vendetta/Telegram bot"),
        ]
    );
    let button = &nodes["confirm:button"];
    let on = json!({"action": "confirm", "args": {"hash": "h1"}});
    assert_eq!(button["on"], on);
    assert_eq!(button["ask"]["choices"][0]["on"], on);
    assert_eq!(children(&page, "confirm")[0], "confirm:note");
}

#[test]
fn grants_show_what_who_and_time_left_newest_first_with_revoke() {
    let page = Fixture::new(false).page();
    let nodes = &page["nodes"];
    assert_eq!(children(&page, "grants"), ["grant:g1", "grant:g2"]);
    let session = &nodes["grant:g1"];
    assert_eq!(session["title"], "GitHub PAT · password");
    assert_eq!(session["detail"], "Release · this session");
    assert_eq!(session["status"], "6 h left");
    let revoke = &session["actions"][0];
    assert_eq!(revoke["label"], "Revoke");
    assert_eq!(
        revoke["on"],
        json!({"action": "revoke", "args": {"grant": "g1"}})
    );
    assert_eq!(revoke["ask"]["choices"][0]["style"], "destructive");
    let save = &nodes["grant:g2"];
    assert_eq!(save["title"], "Saves to Agents");
    assert_eq!(save["detail"], "vendetta · project");
    assert_eq!(save["status"], "3 d left");
}

#[test]
fn time_left_is_whole_minutes_hours_or_days() {
    let mut grant = grants().remove(0);
    let at = |grant: &mut Grant, ms: u64| {
        grant.expires_ms = Some(NOW + ms);
        left(grant, NOW)
    };
    assert_eq!(at(&mut grant, 1), "1 min left");
    assert_eq!(at(&mut grant, 59 * 60_000), "59 min left");
    assert_eq!(at(&mut grant, HOUR), "1 h left");
    assert_eq!(at(&mut grant, 47 * HOUR + 59 * 60_000), "47 h left");
    assert_eq!(at(&mut grant, 48 * HOUR), "2 d left");
    grant.expires_ms = None;
    assert_eq!(left(&grant, NOW), "until revoked");
    grant.scope = Scope::Once;
    assert_eq!(left(&grant, NOW), "this call");
}

#[test]
fn approval_switches_add_up_with_config_and_config_off_locks() {
    let mut fixture = Fixture::new(false);
    fixture.chats[0].app = false;
    let page = fixture.page();
    let nodes = &page["nodes"];
    assert_eq!(
        children(&page, "approvals"),
        ["approval:telegram", "approval:discord"]
    );
    assert_eq!(
        nodes["approval:telegram"],
        json!({"kind": "toggle_row", "title": "Telegram", "detail": "Approval cards in its chats",
            "value": false, "on": {"action": "approvals", "args": {"plugin": "telegram", "on": true}}})
    );
    let discord = &nodes["approval:discord"];
    assert_eq!(discord["value"], false);
    assert_eq!(discord["locked"], true);
    assert_eq!(discord["status"], "in config");
    fixture.chats.clear();
    assert!(fixture.page()["nodes"].get("approvals").is_none());
}

#[test]
fn activity_words_each_entry_and_keeps_agents_text_on_one_line() {
    let page = Fixture::new(false).page();
    let nodes = &page["nodes"];
    assert_eq!(
        children(&page, "activity"),
        ["activity:list", "activity:more"]
    );
    assert_eq!(
        children(&page, "activity:list"),
        ["audit:4", "audit:3", "audit:2", "audit:1"]
    );
    let read = &nodes["audit:4"];
    assert_eq!(read["title"], "Release read GitHub PAT");
    assert_eq!(read["project"], json!({"name": "vendetta"}));
    assert_eq!(
        read["spans"],
        json!([{"text": "this session"}, {"text": "gh", "mono": true},
            {"text": "“publish v1.2 [31m”", "faint": true}, {"time": NOW - 1000, "style": "age"}])
    );
    assert!(read.get("tone").is_none());
    let denied = &nodes["audit:3"];
    assert_eq!(denied["title"], "You denied npm");
    assert_eq!(denied["spans"][0], json!({"text": "Telegram"}));
    assert_eq!(denied["tone"], "alarm");
    let config = &nodes["audit:2"];
    assert_eq!(config["title"], "discord read Discord bot");
    assert_eq!(
        config["spans"],
        json!([{"text": "token", "mono": true}, {"text": "config"},
            {"text": "locked", "tone": "alarm"}, {"time": NOW - 3000, "style": "age"}])
    );
    assert_eq!(config["tone"], "alarm");
    assert_eq!(nodes["audit:1"]["title"], "You changed what agents may use");

    let mut fixture = Fixture::new(false);
    fixture.audit.entries.clear();
    fixture.audit.more = false;
    let page = fixture.page();
    assert_eq!(children(&page, "activity"), ["activity:list"]);
    assert_eq!(page["nodes"]["activity:list"]["empty"], "Nothing yet");
}

#[test]
fn activity_shows_the_newest_hundred() {
    let mut fixture = Fixture::new(false);
    let entry = fixture.audit.entries[3].clone();
    fixture.audit.more = false;
    fixture.audit.entries = (0..150)
        .rev()
        .map(|seq| AuditEntry {
            seq,
            ..entry.clone()
        })
        .collect();
    let page = fixture.page();
    let rows = children(&page, "activity:list");
    assert_eq!(rows.len(), ACTIVITY);
    assert_eq!(rows[0], "audit:149");
    assert!(page["nodes"].get("activity:more").is_some());
}

/// Every text on the page is one line, whatever agents and providers wrote.
#[test]
fn no_text_on_the_page_holds_a_control_character() {
    let mut fixture = Fixture::new(true);
    fixture.status.providers[0].status.name = "Proton\nPass".into();
    fixture
        .titles
        .insert("claude:abc".into(), "Re\rlease\u{7}".into());
    fixture.grants[0].items[0].title = Some(format!("{}\n", "x".repeat(400)));
    let items = fixture.grants[0].items.clone();
    fixture.grants[0].items.extend(items);
    fn walk(value: &Value) {
        match value {
            Value::String(text) => assert!(
                !text.chars().any(char::is_control),
                "{text:?} holds a control character"
            ),
            Value::Array(values) => values.iter().for_each(walk),
            Value::Object(map) => map.values().for_each(walk),
            _ => {}
        }
    }
    let page = fixture.page();
    walk(&page);
    // Long names stay within the worker's bounds, asks' titles too.
    let mut params = page.clone();
    params["page"] = json!(PAGE);
    crate::plugins::ui::set_page(7_402, "secrets-page-long", &params).expect("the page passes");
    crate::plugins::ui::forget(7_402);
    let ask = page["nodes"]["grant:g1"]["actions"][0]["ask"]["title"]
        .as_str()
        .unwrap();
    assert!(ask.chars().count() <= 120, "{ask}");
}

#[test]
fn long_ids_make_short_keys() {
    let id = "A".repeat(300);
    let made = key("vault", &["pass", &id]);
    assert!(made.len() < 40, "{made}");
    assert_eq!(made, key("vault", &["pass", &id]), "the same every build");
    assert_eq!(key("vault", &["pass", "v1"]), "vault:pass:v1");
}

// ---- Actions ----

const OWNER: &str = r#"{"owner": true, "conversation_key": null}"#;

struct Fake {
    app: Value,
    calls: Vec<(String, Value)>,
}

impl Fake {
    fn new(app: Value) -> Self {
        Self {
            app,
            calls: Vec::new(),
        }
    }

    fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        self.calls.push((method.to_owned(), params.clone()));
        Ok(match method {
            SECRET_POLICY => {
                json!({"effective": {}, "config": config(), "app": self.app})
            }
            SECRET_POLICY_SET => {
                self.app = params["policy"].clone();
                json!({})
            }
            SECRET_STATUS => serde_json::to_value(status())?,
            _ => json!({}),
        })
    }

    fn act(&mut self, action: &str, args: Value) -> Result<Value> {
        let caller: Value = serde_json::from_str(OWNER).unwrap();
        act(action, &args, &caller, &mut |method, params| {
            self.call(method, params)
        })
    }

    fn methods(&self) -> Vec<&str> {
        self.calls
            .iter()
            .map(|(method, _)| method.as_str())
            .collect()
    }
}

fn vault(id: &str, name: &str, on: bool) -> Value {
    json!({"scheme": "pass", "vault": id, "name": name, "on": on})
}

#[test]
fn agents_see_adds_a_vault_by_id_once_and_removes_it_by_id_or_name() {
    let mut fake = Fake::new(app());
    fake.act("agents_see", vault("v2", "Personal", true))
        .unwrap();
    assert_eq!(fake.app["agent_vaults"], json!(["pass://v1", "pass://v2"]));
    assert_eq!(
        fake.methods(),
        [SECRET_POLICY, SECRET_POLICY_SET],
        "it reads the apps' policy, then sets it whole"
    );
    fake.act("agents_see", vault("v2", "Personal", true))
        .unwrap();
    assert_eq!(fake.app["agent_vaults"], json!(["pass://v1", "pass://v2"]));

    let mut fake = Fake::new(
        json!({"agent_vaults": ["pass://v1", "pass://Agents", "pass://v2"],
        "save_vaults": ["pass://Agents", "pass://v2"]}),
    );
    fake.act("agents_see", vault("v1", "Agents", false))
        .unwrap();
    assert_eq!(fake.app["agent_vaults"], json!(["pass://v2"]));
    assert_eq!(
        fake.app["save_vaults"],
        json!(["pass://v2"]),
        "a vault agents no longer see takes no saves"
    );
}

#[test]
fn turning_one_vault_off_under_every_vault_keeps_the_others() {
    let mut fake = Fake::new(json!({"agent_vaults": ["pass://*", "op://*"]}));
    fake.act("agents_see", vault("v1", "Agents", false))
        .unwrap();
    assert_eq!(
        fake.app["agent_vaults"],
        json!(["op://*", "pass://v2", "pass://v3"])
    );
    assert!(fake.methods().contains(&SECRET_STATUS));
}

#[test]
fn save_vault_switches_the_apps_save_vaults() {
    let mut fake = Fake::new(app());
    fake.act("save_vault", vault("v1", "Agents", false))
        .unwrap();
    assert_eq!(fake.app["save_vaults"], json!([]));
    assert_eq!(
        fake.app["agent_vaults"],
        json!(["pass://v1"]),
        "agents still see it"
    );
    fake.act("save_vault", vault("v1", "Agents", true)).unwrap();
    assert_eq!(fake.app["save_vaults"], json!(["pass://v1"]));
}

#[test]
fn yolo_and_approvals_keep_every_other_field_of_the_apps_policy() {
    let mut fake = Fake::new(json!({"agent_vaults": ["pass://v1"], "later": {"kept": 1},
        "approvals_off": ["discord"]}));
    fake.act("yolo", json!({"on": true})).unwrap();
    assert_eq!(fake.app["yolo"], true);
    fake.act("approvals", json!({"plugin": "telegram", "on": false}))
        .unwrap();
    assert_eq!(fake.app[APPROVALS_OFF], json!(["discord", "telegram"]));
    fake.act("approvals", json!({"plugin": "discord", "on": true}))
        .unwrap();
    assert_eq!(fake.app[APPROVALS_OFF], json!(["telegram"]));
    assert_eq!(fake.app["later"], json!({"kept": 1}));
    assert_eq!(fake.app["agent_vaults"], json!(["pass://v1"]));
    assert!(
        fake.act("approvals", json!({"plugin": "Tele gram", "on": true}))
            .is_err()
    );
}

#[test]
fn allow_remove_takes_out_that_entry_alone() {
    let mut fake = Fake::new(json!({"allow": [
        {"item": "pass://Agents/GitHub PAT", "projects": ["vendetta", "site"]},
        {"item": "pass://Agents/GitHub PAT", "projects": ["site"]}]}));
    fake.act(
        "allow_remove",
        json!({"item": "pass://Agents/GitHub PAT", "projects": ["site", "vendetta"]}),
    )
    .unwrap();
    assert_eq!(
        fake.app["allow"],
        json!([{"item": "pass://Agents/GitHub PAT", "projects": ["site"]}])
    );
    let error = fake
        .act(
            "allow_remove",
            json!({"item": "pass://Agents/Deploy key", "projects": ["site"]}),
        )
        .unwrap_err();
    assert!(error.to_string().contains("not one the apps added"));
    assert_eq!(
        fake.methods().last(),
        Some(&SECRET_POLICY),
        "nothing set after a refusal"
    );
}

#[test]
fn confirm_and_revoke_call_their_methods() {
    let mut fake = Fake::new(app());
    let answer = fake.act("confirm", json!({"hash": "h1"})).unwrap();
    assert_eq!(answer["notice"], "Config confirmed");
    fake.act("revoke", json!({"grant": "g1"})).unwrap();
    assert_eq!(
        fake.calls,
        [
            (SECRET_POLICY_CONFIRM.to_owned(), json!({"hash": "h1"})),
            (SECRET_REVOKE.to_owned(), json!({"grant": "g1"}))
        ]
    );
}

#[test]
fn agents_and_unknown_actions_are_refused_before_any_call() {
    let mut fake = Fake::new(app());
    for caller in [
        json!({"owner": false, "conversation_key": "claude:abc"}),
        json!({"owner": true, "conversation_key": "claude:abc"}),
        json!({}),
    ] {
        let error = act(
            "yolo",
            &json!({"on": true}),
            &caller,
            &mut |method, params| fake.call(method, params),
        )
        .unwrap_err();
        assert!(error.to_string().starts_with("owner_only:"), "{error}");
    }
    assert!(fake.calls.is_empty());
    let error = fake.act("reveal", json!({})).unwrap_err();
    assert!(error.to_string().starts_with("ui_unknown:"));
    assert!(
        fake.act(
            "agents_see",
            json!({"scheme": "Bad!", "vault": "v1", "name": "A", "on": true})
        )
        .is_err()
    );
    assert!(fake.act("yolo", json!({"on": "yes"})).is_err());
    assert!(fake.calls.is_empty());
}

/// Every action the page publishes, on a switch, a button, a row's action,
/// or an ask's choice, runs.
#[test]
fn every_published_action_runs() {
    let page = Fixture::new(true).page();
    let mut ons = Vec::new();
    for node in page["nodes"].as_object().unwrap().values() {
        let mut collect = |holder: &Value| {
            if holder["on"]["action"].is_string() {
                ons.push(holder["on"].clone());
            }
            for choice in holder["ask"]["choices"].as_array().into_iter().flatten() {
                ons.push(choice["on"].clone());
            }
        };
        collect(node);
        for action in node["actions"].as_array().into_iter().flatten() {
            collect(action);
        }
    }
    let actions: std::collections::BTreeSet<&str> = ons
        .iter()
        .map(|on| on["action"].as_str().unwrap())
        .collect();
    assert_eq!(
        actions.into_iter().collect::<Vec<_>>(),
        [
            "agents_see",
            "allow_remove",
            "approvals",
            "confirm",
            "revoke",
            "save_vault",
            "yolo"
        ]
    );
    for on in &ons {
        let mut fake = Fake::new(app());
        fake.act(on["action"].as_str().unwrap(), on["args"].clone())
            .unwrap_or_else(|error| panic!("{on}: {error:#}"));
    }
}
