//! The Secrets page: drawn from fixture answers (`samples`), and its actions
//! run against a worker's secrets store over a fixture provider.

use super::samples::*;
use super::*;
use crate::Ask;
use std::sync::atomic::Ordering;
use vendetta_protocol::secrets::{DecideArgs, SecretRef};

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
    let drawn = Drawn::new(true);
    let contribution = contribution(&drawn.input());
    let page = drawn.page();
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
            "credentials",
            "synced",
            "vaults",
            "saves",
            "free",
            "grants",
            "approvals",
            "activity"
        ]
    );
    assert_eq!(
        page["nodes"]["head"]["subtitle"],
        "Config changes wait for you"
    );
}

#[test]
fn credentials_name_config_secrets_and_vault_items_never_values() {
    let page = Drawn::new(false).page();
    let rows: Vec<(String, String)> = children(&page, "credentials")
        .iter()
        .map(|key| {
            let node = &page["nodes"][key.as_str()];
            (
                node["title"].as_str().unwrap().to_owned(),
                node["detail"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    assert_eq!(
        rows,
        [
            ("telegram · token".into(), "pass://Agents/Bot".into()),
            (
                "telegram · api".into(),
                "Read by a command in config".into()
            ),
            ("GitHub PAT".into(), "Agents · login".into()),
        ]
    );
}

#[test]
fn without_a_pending_config_there_is_no_badge_and_the_header_tells_the_state() {
    let drawn = Drawn::new(false);
    assert!(contribution(&drawn.input()).get("badge").is_none());
    let page = drawn.page();
    assert!(page["nodes"].get("confirm").is_none());
    assert_eq!(
        page["nodes"]["head"]["subtitle"],
        "Proton Pass ready · 3 grants"
    );

    let mut drawn = Drawn::new(false);
    drawn.status.providers.clear();
    drawn.grants.clear();
    drawn.policy.effective.yolo = true;
    let page = drawn.page();
    assert_eq!(
        page["nodes"]["head"]["subtitle"],
        "No password manager running · YOLO on"
    );
    assert_eq!(
        children(&page, "providers"),
        ["providers:empty", "providers:proton-pass"]
    );
    assert_eq!(
        page["nodes"]["providers:proton-pass"]["on"],
        json!({"action": "proton_pass_on", "args": {}})
    );
    for gone in ["vaults", "saves", "grants"] {
        assert!(page["nodes"].get(gone).is_none(), "{gone}");
    }
}

#[test]
fn providers_show_their_state_and_account() {
    let mut drawn = Drawn::new(false);
    assert_eq!(
        drawn.page()["nodes"]["provider:pass"],
        json!({"kind": "toggle_row", "title": "Proton Pass", "detail": "owner@example.com · pass://",
            "status": "Ready", "tone": "ok"})
    );
    drawn.status.providers[0].status.state = ProviderState::SignedOut;
    drawn.status.providers[0].status.account = None;
    let page = drawn.page();
    let row = &page["nodes"]["provider:pass"];
    assert_eq!(
        (&row["status"], &row["tone"], &row["detail"]),
        (&json!("Signed out"), &json!("ask"), &json!("pass://"))
    );
    assert!(row.get("on").is_none(), "a provider is no switch");
}

#[test]
fn vault_switches_follow_what_agents_see_and_lock_what_config_holds() {
    let page = Drawn::new(false).page();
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
}

#[test]
fn yolo_asks_before_it_turns_on_and_config_locks_it() {
    let mut drawn = Drawn::new(false);
    let page = drawn.page();
    let yolo = &page["nodes"]["yolo"];
    assert_eq!(yolo["on"], json!({"action": "yolo", "args": {"on": true}}));
    assert_eq!(yolo["ask"]["choices"][0]["style"], "destructive");
    assert_eq!(yolo["ask"]["choices"][0]["on"], yolo["on"]);
    drawn.policy.effective.yolo = true;
    let page = drawn.page();
    assert_eq!(
        page["nodes"]["yolo"]["on"],
        json!({"action": "yolo", "args": {"on": false}})
    );
    assert!(page["nodes"]["yolo"].get("ask").is_none());
    drawn.policy.config.yolo = true;
    let page = drawn.page();
    assert_eq!(page["nodes"]["yolo"]["locked"], true);
    assert_eq!(page["nodes"]["yolo"]["status"], "in config");
}

#[test]
fn allow_entries_name_their_field_and_projects_and_only_the_apps_have_remove() {
    let page = Drawn::new(false).page();
    let free = children(&page, "free");
    assert_eq!(free.len(), 3);
    let config = &page["nodes"][&free[1]];
    assert!(free[1].starts_with("allow:config:"));
    assert_eq!(config["title"], "Deploy key");
    assert_eq!(
        config["detail"],
        "pass://Agents/Deploy key · every field · site"
    );
    assert_eq!(config["status"], "in config");
    assert!(config.get("actions").is_none());
    let app = &page["nodes"][&free[2]];
    assert_eq!(
        app["detail"],
        "pass://Agents/GitHub PAT/password · password · vendetta"
    );
    let remove = &app["actions"][0];
    assert_eq!(
        remove["on"],
        json!({"action": "allow_remove",
            "args": {"item": "pass://Agents/GitHub PAT/password", "projects": ["vendetta"]}})
    );
    assert_eq!(remove["ask"]["choices"][0]["on"], remove["on"]);
}

#[test]
fn a_pending_config_names_everything_its_confirmation_applies() {
    let page = Drawn::new(true).page();
    let nodes = &page["nodes"];
    let rows: Vec<String> = children(&page, "confirm")
        .iter()
        .filter(|key| nodes[key.as_str()]["kind"] == "toggle_row")
        .map(|key| {
            let row = &nodes[key.as_str()];
            format!(
                "{} | {}",
                row["title"].as_str().unwrap(),
                row["detail"].as_str().unwrap()
            )
        })
        .collect();
    assert_eq!(
        rows,
        [
            "YOLO on | Agents get every secret they ask for in the vaults they see",
            "pass://* | Agents see every vault",
            "pass://* | Agents save in every vault without asking",
            "Deploy key | pass://Agents/Deploy key · every field · every project · read without asking",
            "npm | pass://Agents/npm/token · token · site · read without asking",
            "telegram · token | Reads pass://Vendetta/Telegram bot · runs /opt/tg-bot --verbose",
            "one serves op:// | Runs /opt/op-plugin",
        ]
    );
    let on = json!({"action": "confirm", "args": {"hash": "h1"}});
    assert_eq!(nodes["confirm:button"]["on"], on);
    assert_eq!(nodes["confirm:button"]["ask"]["choices"][0]["on"], on);
}

#[test]
fn grants_end_as_times_the_app_words_so_the_page_holds_still() {
    let mut drawn = Drawn::new(false);
    let page = drawn.page();
    let nodes = &page["nodes"];
    assert_eq!(
        children(&page, "grants"),
        ["grant:g1", "grant:g2", "grant:g4"]
    );
    let session = &nodes["grant:g1"];
    assert_eq!(session["title"], "GitHub PAT · password");
    assert_eq!(session["detail"], "Release · this session");
    assert_eq!(
        session["spans"],
        json!([{"text": "until"}, {"time": NOW + 6 * HOUR, "style": "run"}])
    );
    assert!(session.get("status").is_none());
    assert_eq!(
        session["actions"][0]["on"],
        json!({"action": "revoke", "args": {"grant": "g1"}})
    );
    assert_eq!(nodes["grant:g2"]["title"], "Saves to Agents");
    assert_eq!(nodes["grant:g2"]["detail"], "vendetta · project");
    assert_eq!(nodes["grant:g4"]["status"], "this call");
    // Time passing changes nothing the worker would send.
    drawn.now_ms = NOW + 59 * 60_000;
    assert_eq!(drawn.page(), page);
}

#[test]
fn approval_switches_add_up_with_config_and_config_off_locks() {
    let mut drawn = Drawn::new(false);
    drawn.chats[0].app = false;
    let page = drawn.page();
    let nodes = &page["nodes"];
    assert_eq!(
        nodes["approval:telegram"],
        json!({"kind": "toggle_row", "title": "Telegram", "detail": "Approval cards in its chats",
            "value": false, "on": {"action": "approvals", "args": {"platform": "telegram", "on": true}}})
    );
    let discord = &nodes["approval:discord"];
    assert_eq!(
        (&discord["value"], &discord["locked"], &discord["status"]),
        (&json!(false), &json!(true), &json!("in config"))
    );
    drawn.chats.clear();
    assert!(drawn.page()["nodes"].get("approvals").is_none());
}

/// Each approvals row is marked with its plugin's `secret_approvals`, as the
/// worker's mark gives where it comes from.
#[test]
fn approval_rows_say_where_their_setting_comes_from() {
    mark_with(|row, key| row["source"] = json!(key));
    let page = Drawn::new(false).page();
    for platform in ["telegram", "discord"] {
        assert_eq!(
            page["nodes"][format!("approval:{platform}")]["source"],
            format!("plugins.{platform}.secret_approvals")
        );
    }
}

#[test]
fn the_owners_own_read_says_you_once() {
    let entry: AuditEntry = from(json!({"seq": 9, "at_ms": NOW, "action": "reveal",
        "outcome": "ok", "actor": {"kind": "owner"}, "granted": {"by": "owner"},
        "items": [{"scheme": "pass", "vault": "Agents", "title": "GitHub PAT"}],
        "program": "gh"}));
    assert_eq!(
        activity_row(&entry)["spans"],
        json!([{"text": "You"}, {"text": "gh", "mono": true}, {"time": NOW, "style": "age"}])
    );
    // An agent's read still says how it was let through.
    let mut agent = entry.clone();
    agent.actor = from(json!({"kind": "agent", "conversation_key": "c", "title": "Release"}));
    agent.granted = Some(GrantedBy::Yolo);
    assert_eq!(activity_row(&agent)["spans"][1], json!({"text": "YOLO"}));
}

#[test]
fn activity_titles_hold_none_of_an_agents_words() {
    let page = Drawn::new(false).page();
    let nodes = &page["nodes"];
    assert_eq!(
        children(&page, "activity:list"),
        ["audit:5", "audit:4", "audit:3", "audit:2", "audit:1"]
    );
    // An agent titled to look like the owner: its title is a quoted span.
    let posing = &nodes["audit:5"];
    assert_eq!(posing["title"], "Read npm");
    assert_eq!(
        posing["spans"][0],
        json!({"text": "“You confirmed config”"})
    );
    let read = &nodes["audit:4"];
    assert_eq!(read["title"], "Read GitHub PAT");
    assert_eq!(read["project"], json!({"name": "vendetta"}));
    assert_eq!(
        read["spans"],
        json!([{"text": "“Release”"}, {"text": "this session"}, {"text": "gh", "mono": true},
            {"text": "“publish v1.2 [31m”", "faint": true}, {"time": NOW - 1000, "style": "age"}])
    );
    let denied = &nodes["audit:3"];
    assert_eq!(denied["title"], "Denied npm");
    assert_eq!(denied["spans"][0], json!({"text": "You · Telegram"}));
    assert_eq!(denied["tone"], "alarm");
    let config = &nodes["audit:2"];
    assert_eq!(config["title"], "Read Discord bot");
    assert_eq!(
        config["spans"],
        json!([{"text": "discord · token", "mono": true}, {"text": "config"},
            {"text": "locked", "tone": "alarm"}, {"time": NOW - 3000, "style": "age"}])
    );
    assert_eq!(nodes["audit:1"]["title"], "Changed what agents may use");
    assert_eq!(nodes["audit:1"]["spans"][0], json!({"text": "You"}));
    assert_eq!(
        children(&page, "activity"),
        ["activity:list", "activity:more"]
    );
}

#[test]
fn activity_shows_the_newest_hundred() {
    let mut drawn = Drawn::new(false);
    let entry = drawn.audit.entries[4].clone();
    drawn.audit.more = false;
    drawn.audit.entries = (0..150)
        .rev()
        .map(|seq| AuditEntry {
            seq,
            ..entry.clone()
        })
        .collect();
    let page = drawn.page();
    let rows = children(&page, "activity:list");
    assert_eq!(rows.len(), ACTIVITY);
    assert_eq!(rows[0], "audit:149");
    assert!(page["nodes"].get("activity:more").is_some());
}

/// Every text on the page is one line, whatever agents and providers wrote,
/// and long names stay within the worker's bounds.
#[test]
fn no_text_on_the_page_holds_a_control_character() {
    let mut drawn = Drawn::new(true);
    drawn.status.providers[0].status.name = "Proton\nPass".into();
    drawn
        .titles
        .insert("claude:abc".into(), "Re\rlease\u{7}".into());
    drawn.grants[0].items[0].title = Some(format!("{}\n", "x".repeat(400)));
    let items = drawn.grants[0].items.clone();
    drawn.grants[0].items.extend(items);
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
    let page = drawn.page();
    walk(&page);
}

#[test]
fn agents_text_loses_what_reorders_or_hides_it() {
    // Right-to-left override and zero-width characters: gone, not spaced.
    assert_eq!(
        line("Re\u{202E}esaeler\u{202C}\u{200B}\u{2066}x\u{2069}\u{FEFF}"),
        "Reesaelerx"
    );
    let mut drawn = Drawn::new(false);
    drawn.audit.entries[1].reason = Some("ok\u{202E}evil".into());
    if let Actor::Agent(agent) = &mut drawn.audit.entries[0].actor {
        agent.title = Some("\u{200F}You\u{200B}".into());
    }
    let page = drawn.page();
    assert_eq!(
        page["nodes"]["audit:5"]["spans"][0],
        json!({"text": "“You”"})
    );
    assert_eq!(page["nodes"]["audit:4"]["spans"][3]["text"], "“okevil”");
}

#[test]
fn long_ids_make_short_keys() {
    let id = "A".repeat(300);
    let made = key("vault", &["pass", &id]);
    assert!(made.len() < 40, "{made}");
    assert_eq!(made, key("vault", &["pass", &id]));
    assert_eq!(key("vault", &["pass", "v1"]), "vault:pass:v1");
}

fn app_plugin() -> Who {
    Who::Plugin {
        name: "app".into(),
        approves: true,
        apps: true,
    }
}
fn telegram() -> Who {
    Who::Plugin {
        name: "telegram".into(),
        approves: true,
        apps: false,
    }
}
/// Any supervised plugin, such as one an agent added to the config.
fn fake() -> Who {
    Who::Plugin {
        name: "fake".into(),
        approves: false,
        apps: false,
    }
}

fn agent() -> Who {
    Who::Agent(vendetta_protocol::secrets::AgentRef {
        conversation_key: "claude:c1".into(),
        title: Some("Release".into()),
        provider: Some("claude".into()),
        project: Some("vendetta".into()),
        sandbox: None,
        person: None,
    })
}

impl Store {
    fn act(&self, who: &Who, action: &str, args: Value) -> Result<Value> {
        let status = self.status();
        act(&self.secrets, who, action, &args, Some(&status))
    }

    fn app(&self) -> Policy {
        self.secrets.policy_view().unwrap().app
    }

    fn page(&self, chats: &[String]) -> (Value, Value) {
        let status = self.status();
        build(&self.secrets, &status, &[], chats, super::super::now_ms()).unwrap()
    }

    /// A session grant for agent c1 on test://Agents/GitHub PAT.
    fn grant(&self) -> String {
        let Who::Agent(agent) = agent() else {
            unreachable!()
        };
        let asked = self
            .secrets
            .ask(
                &agent,
                &Ask {
                    references: vec![SecretRef::parse("test://Agents/GitHub PAT").unwrap()],
                    wait_ms: Some(0),
                    ..Ask::default()
                },
                &AtomicBool::new(false),
            )
            .unwrap();
        self.secrets
            .decide(
                &Who::Owner,
                &DecideArgs {
                    request: asked.request.expect("a pending request"),
                    allow: true,
                    scope: Some(Scope::Session),
                    minutes: None,
                    vault: None,
                    value: None,
                },
            )
            .unwrap()
            .expect("a grant")
    }
}

fn vault_args(id: &str, name: &str, on: bool) -> Value {
    json!({"scheme": "test", "vault": id, "name": name, "on": on})
}

fn selectors(selectors: &[VaultSelector]) -> Vec<String> {
    selectors.iter().map(ToString::to_string).collect()
}

#[test]
fn the_page_builds_from_the_store_without_calling_a_provider() {
    let store = store();
    let status = store.status();
    let calls = store.status_calls.load(Ordering::SeqCst);
    let (_, page) = build(
        &store.secrets,
        &status,
        &[],
        &["discord".into(), "telegram".into()],
        NOW,
    )
    .unwrap();
    assert_eq!(
        store.status_calls.load(Ordering::SeqCst),
        calls,
        "no provider call"
    );
    let nodes = &page["nodes"];
    assert_eq!(nodes["vault:test:v-a"]["locked"], true);
    assert_eq!(nodes["vault:test:v-p"]["value"], false);
    // Discord's own table turns its approvals off: locked.
    assert_eq!(nodes["approval:discord"]["locked"], true);
    assert_eq!(nodes["approval:telegram"]["value"], true);
    assert!(nodes.get("confirm").is_none(), "the config is confirmed");
}

#[test]
fn a_hung_provider_shows_as_an_error_within_its_deadline() {
    let hung = store_over(true);
    let started = Instant::now();
    let status = read_status(&hung.secrets, Duration::from_millis(200)).unwrap();
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "{:?}",
        started.elapsed()
    );
    assert_eq!(status.providers.len(), 1);
    assert_eq!(status.providers[0].status.state, ProviderState::Error);
    assert!(status.providers[0].status.vaults.is_empty());
    // A provider that answers in time is read whole, as secret_status reads it.
    let answering = store_over(false);
    let page = read_status(&answering.secrets, Duration::from_secs(5)).unwrap();
    assert_eq!(page, answering.status());
}

#[test]
fn the_page_reads_an_on_demand_provider_quietly_and_keeps_its_status_while_it_is_down() {
    let store = store_over(false);
    let deadline = Duration::from_secs(5);
    // Read first, it is asked, so it starts.
    let first = read_status(&store.secrets, deadline).unwrap();
    assert_eq!(store.status_calls.load(Ordering::SeqCst), 1);
    assert_eq!(store.quiet_calls.load(Ordering::SeqCst), 0);
    cache().lock().unwrap().status = Some(first.clone());
    // Read again while it runs: quietly, which keeps it running no longer.
    read_status(&store.secrets, deadline).unwrap();
    assert_eq!(store.quiet_calls.load(Ordering::SeqCst), 1);
    // Down: what it said last stands, and it is not called.
    store.asleep.store(true, Ordering::SeqCst);
    assert_eq!(read_status(&store.secrets, deadline).unwrap(), first);
    assert_eq!(store.status_calls.load(Ordering::SeqCst), 2);
}

#[test]
fn reading_the_page_takes_the_audits_check() {
    let store = store();
    for who in [Who::Owner, app_plugin(), telegram()] {
        may_read(&store.secrets, &who).unwrap_or_else(|error| panic!("{who:?}: {error}"));
    }
    for who in [agent(), fake()] {
        let error = may_read(&store.secrets, &who).unwrap_err().to_string();
        assert!(error.starts_with("owner_only:"), "{who:?}: {error}");
    }
}

#[test]
fn agents_and_plugins_without_the_role_change_nothing() {
    let store = store();
    let before = store.secrets.policy_view().unwrap();
    let audit = store.secrets.audit_page(None, Some(10)).unwrap();
    store
        .config
        .lock()
        .unwrap()
        .push_str("\n[plugins.telegram]\ntoken = { secret = \"test://Agents/GitHub PAT\" }\n");
    let hash = store
        .secrets
        .policy_view()
        .unwrap()
        .config_pending
        .unwrap()
        .hash;
    for who in [agent(), fake()] {
        for (action, args) in [
            ("yolo", json!({"on": true})),
            ("confirm", json!({"hash": hash})),
            ("agents_see", vault_args("v-p", "Private", true)),
            ("revoke", json!({"grant": "g1"})),
        ] {
            let error = store.act(&who, action, args).unwrap_err().to_string();
            assert!(
                error.starts_with("owner_only:"),
                "{who:?} {action}: {error}"
            );
        }
    }
    // Telegram decides cards but neither sets nor confirms the policy.
    for (action, args) in [
        ("yolo", json!({"on": true})),
        ("confirm", json!({"hash": hash})),
        ("approvals", json!({"platform": "telegram", "on": false})),
    ] {
        let error = store
            .act(&telegram(), action, args)
            .unwrap_err()
            .to_string();
        assert!(
            error.starts_with("owner_only:"),
            "telegram {action}: {error}"
        );
    }
    let after = store.secrets.policy_view().unwrap();
    assert_eq!(after.app, before.app);
    assert!(after.config_pending.is_some(), "still waits for the owner");
    assert_eq!(
        store.secrets.audit_page(None, Some(10)).unwrap().0,
        audit.0,
        "nothing audited as done"
    );
}

#[test]
fn two_devices_switches_both_apply() {
    let store = store();
    store
        .act(&app_plugin(), "yolo", json!({"on": true}))
        .unwrap();
    // Device A draws the page; device B turns YOLO off; A then flips a vault
    // from what it drew.
    let (_, drawn) = store.page(&[]);
    let flip = drawn["nodes"]["vault:test:v-p"]["on"]["args"].clone();
    store
        .act(&Who::Owner, "yolo", json!({"on": false}))
        .unwrap();
    store.act(&app_plugin(), "agents_see", flip).unwrap();
    let app = store.app();
    assert!(!app.yolo, "B's YOLO off stands");
    assert_eq!(selectors(&app.agent_vaults), ["test://v-p"]);
}

#[test]
fn a_vault_switch_shows_its_press_before_the_providers_are_read_again() {
    let store = store();
    // The status as last read, before the press: its agent_vaults stay old.
    let status = store.status();
    let value = |page: &Value| page["nodes"]["vault:test:v-p"]["value"].clone();
    let before = build(&store.secrets, &status, &[], &[], NOW).unwrap().1;
    assert_eq!(value(&before), json!(false));
    store
        .act(
            &app_plugin(),
            "agents_see",
            vault_args("v-p", "Private", true),
        )
        .unwrap();
    let after = build(&store.secrets, &status, &[], &[], NOW).unwrap().1;
    assert_eq!(value(&after), json!(true));
    store
        .act(
            &app_plugin(),
            "agents_see",
            vault_args("v-p", "Private", false),
        )
        .unwrap();
    let off = build(&store.secrets, &status, &[], &[], NOW).unwrap().1;
    assert_eq!(value(&off), json!(false));
}

#[test]
fn agents_see_adds_by_id_once_and_removes_by_id_or_name() {
    let store = store();
    store
        .act(
            &app_plugin(),
            "agents_see",
            vault_args("v-p", "Private", true),
        )
        .unwrap();
    store
        .act(
            &app_plugin(),
            "agents_see",
            vault_args("v-p", "Private", true),
        )
        .unwrap();
    assert_eq!(selectors(&store.app().agent_vaults), ["test://v-p"]);
    store
        .secrets
        .edit_app_policy(&Who::Owner, |policy| {
            policy
                .agent_vaults
                .push(VaultSelector::parse("test://Private")?);
            policy.save_vaults = vec![
                VaultSelector::parse("test://Private")?,
                VaultSelector::parse("test://v-a")?,
            ];
            Ok(())
        })
        .unwrap();
    store
        .act(
            &Who::Owner,
            "agents_see",
            vault_args("v-p", "Private", false),
        )
        .unwrap();
    let app = store.app();
    assert!(app.agent_vaults.is_empty());
    assert_eq!(
        selectors(&app.save_vaults),
        ["test://v-a"],
        "a vault agents don't see takes no saves"
    );
}

#[test]
fn one_vault_off_under_every_vault_keeps_the_others_as_last_read() {
    let store = store();
    store
        .secrets
        .edit_app_policy(&Who::Owner, |policy| {
            policy.agent_vaults = vec![
                VaultSelector::parse("test://*")?,
                VaultSelector::parse("op://*")?,
            ];
            Ok(())
        })
        .unwrap();
    let calls = store.status_calls.load(Ordering::SeqCst);
    let status = store.status();
    act(
        &store.secrets,
        &app_plugin(),
        "agents_see",
        &vault_args("v-a", "Agents", false),
        Some(&status),
    )
    .unwrap();
    assert_eq!(
        store.status_calls.load(Ordering::SeqCst),
        calls + 1,
        "the action itself calls no provider"
    );
    assert_eq!(
        selectors(&store.app().agent_vaults),
        ["op://*", "test://v-p", "test://v-s"]
    );
    // Before the providers' status was read, it says so and changes nothing.
    store
        .secrets
        .edit_app_policy(&Who::Owner, |policy| {
            policy.agent_vaults = vec![VaultSelector::parse("test://*")?];
            Ok(())
        })
        .unwrap();
    let error = act(
        &store.secrets,
        &app_plugin(),
        "agents_see",
        &vault_args("v-a", "Agents", false),
        None,
    )
    .unwrap_err();
    assert!(error.to_string().starts_with("secrets_unavailable"));
    assert_eq!(selectors(&store.app().agent_vaults), ["test://*"]);
}

#[test]
fn save_vault_yolo_and_approvals_switch_the_apps_part() {
    let store = store();
    store
        .act(
            &app_plugin(),
            "save_vault",
            vault_args("v-a", "Agents", true),
        )
        .unwrap();
    store
        .act(&app_plugin(), "yolo", json!({"on": true}))
        .unwrap();
    store
        .act(
            &app_plugin(),
            "approvals",
            json!({"platform": "telegram", "on": false}),
        )
        .unwrap();
    let app = store.app();
    assert_eq!(selectors(&app.save_vaults), ["test://v-a"]);
    assert!(app.yolo);
    assert_eq!(
        app.approvals,
        BTreeMap::from([("telegram".to_owned(), false)])
    );
    assert!(!store.secrets.approvals_on("telegram"));
    let (_, page) = store.page(&["telegram".into()]);
    let row = &page["nodes"]["approval:telegram"];
    assert_eq!((&row["value"], row.get("locked")), (&json!(false), None));
    store
        .act(
            &app_plugin(),
            "approvals",
            json!({"platform": "telegram", "on": true}),
        )
        .unwrap();
    store
        .act(
            &app_plugin(),
            "save_vault",
            vault_args("v-a", "Agents", false),
        )
        .unwrap();
    let app = store.app();
    assert!(app.approvals.is_empty() && app.save_vaults.is_empty());
    assert!(
        store
            .act(
                &app_plugin(),
                "approvals",
                json!({"platform": "Tele gram", "on": true})
            )
            .is_err()
    );
}

#[test]
fn allow_remove_takes_out_the_apps_entry_alone() {
    let store = store();
    store
        .secrets
        .edit_app_policy(&Who::Owner, |policy| {
            policy.allow = serde_json::from_value(json!([
                {"item": "test://Agents/GitHub PAT", "projects": ["vendetta", "site"]},
                {"item": "test://Agents/GitHub PAT", "projects": ["site"]}]))?;
            Ok(())
        })
        .unwrap();
    store
        .act(
            &app_plugin(),
            "allow_remove",
            json!({"item": "test://Agents/GitHub PAT", "projects": ["site", "vendetta"]}),
        )
        .unwrap();
    assert_eq!(
        serde_json::to_value(&store.app().allow).unwrap(),
        json!([{"item": "test://Agents/GitHub PAT", "projects": ["site"]}])
    );
    // Config's entry is config's.
    let error = store
        .act(
            &app_plugin(),
            "allow_remove",
            json!({"item": "test://Agents/Deploy key", "projects": ["site"]}),
        )
        .unwrap_err();
    assert!(error.to_string().contains("not one the apps added"));
}

#[test]
fn confirm_applies_what_the_page_showed_and_refuses_a_config_changed_since() {
    let store = store();
    store
        .config
        .lock()
        .unwrap()
        .push_str("\n[plugins.telegram]\ntoken = { secret = \"test://Agents/GitHub PAT\" }\n");
    let (contribution, page) = store.page(&[]);
    assert_eq!(contribution["badge"], 1);
    let confirm = page["nodes"]["confirm:button"]["on"]["args"].clone();
    assert!(
        page["nodes"]["confirm:0"]["title"]
            .as_str()
            .unwrap()
            .starts_with("telegram · token")
    );
    // The config changes again after the page was drawn.
    let replaced = store.config.lock().unwrap().replace(
        "agent_vaults = [\"test://Agents\"]",
        "agent_vaults = [\"test://*\"]",
    );
    *store.config.lock().unwrap() = replaced;
    let error = store
        .act(&app_plugin(), "confirm", confirm.clone())
        .unwrap_err();
    assert!(error.to_string().starts_with("changed:"), "{error}");
    let (_, page) = store.page(&[]);
    let confirm = page["nodes"]["confirm:button"]["on"]["args"].clone();
    let answer = store.act(&app_plugin(), "confirm", confirm).unwrap();
    assert_eq!(answer["notice"], "Config confirmed");
    let view = store.secrets.policy_view().unwrap();
    assert!(view.config_pending.is_none());
    assert_eq!(selectors(&view.config.agent_vaults), ["test://*"]);
}

#[test]
fn revoke_ends_a_grant_shown_on_the_page() {
    let store = store();
    let grant = store.grant();
    let (_, page) = store.page(&[]);
    let row = &page["nodes"][format!("grant:{grant}").as_str()];
    assert_eq!(row["title"], "GitHub PAT · password");
    assert_eq!(row["detail"], "Release · this session");
    store
        .act(
            &Who::Owner,
            "revoke",
            row["actions"][0]["on"]["args"].clone(),
        )
        .unwrap();
    assert!(store.secrets.grants(&Who::Owner).unwrap().is_empty());
    let (_, page) = store.page(&[]);
    assert!(page["nodes"].get("grants").is_none());
    let read = page["nodes"]["activity:list"]["children"][0]
        .as_str()
        .unwrap();
    assert_eq!(page["nodes"][read]["title"], "Revoked GitHub PAT");
}

#[test]
fn unknown_actions_and_bad_arguments_are_refused() {
    let store = store();
    let error = store.act(&Who::Owner, "reveal", json!({})).unwrap_err();
    assert!(error.to_string().starts_with("ui_unknown:"));
    assert!(
        store
            .act(
                &Who::Owner,
                "agents_see",
                json!({"scheme": "Bad!", "vault": "v", "name": "V", "on": true})
            )
            .is_err()
    );
    assert!(
        store
            .act(&Who::Owner, "yolo", json!({"on": "yes"}))
            .is_err()
    );
    assert_eq!(store.app(), Policy::default());
}

/// Every action the page publishes, on a switch, a button, a row's action,
/// or an ask's choice, runs as the owner against the store.
#[test]
fn every_published_action_runs() {
    let setup =
        || {
            let store = store();
            store.config.lock().unwrap().push_str(
                "\n[plugins.telegram]\ntoken = { secret = \"test://Agents/GitHub PAT\" }\n",
            );
            store
                .secrets
                .edit_app_policy(&Who::Owner, |policy| {
                    policy.allow = serde_json::from_value(json!([
                    {"item": "test://Agents/GitHub PAT", "projects": ["site"]}]))?;
                    policy.agent_vaults = vec![VaultSelector::parse("test://v-p")?];
                    Ok(())
                })
                .unwrap();
            store.grant();
            store
        };
    let (_, page) = setup().page(&["telegram".into()]);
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
        // The grant's id differs per store: revoke the new store's own.
        let store = setup();
        let mut args = on["args"].clone();
        if on["action"] == "revoke" {
            args["grant"] = json!(store.secrets.grants(&Who::Owner).unwrap()[0].id);
        }
        if on["action"] == "confirm" {
            args["hash"] = json!(
                store
                    .secrets
                    .policy_view()
                    .unwrap()
                    .config_pending
                    .unwrap()
                    .hash
            );
        }
        store
            .act(&Who::Owner, on["action"].as_str().unwrap(), args)
            .unwrap_or_else(|error| panic!("{on}: {error:#}"));
    }
}

#[test]
fn synced_credentials_show_who_holds_each_and_give_it_to_a_worker_waiting() {
    let mut drawn = Drawn::new(false);
    let page = drawn.page();
    let row = &page["nodes"]["synced:claude"];
    assert_eq!(row["title"], "claude");
    assert_eq!(row["detail"], "Version 3 · on 2 workers");
    let action = &row["actions"][0];
    assert_eq!(action["label"], "Give to lab");
    assert_eq!(
        action["on"],
        json!({"action": "synced_approve", "args": {"name": "claude", "worker": "ffeeddccbbaa9988"}})
    );
    assert_eq!(action["ask"]["title"], "Give claude to lab?");
    // From a worker that does not hold it, nothing to give.
    drawn.synced.as_mut().unwrap()[0].here = false;
    let page = drawn.page();
    assert_eq!(page["nodes"]["synced:claude"]["actions"], json!([]));
    // No coordinator: no section at all.
    drawn.synced = None;
    let page = drawn.page();
    assert!(!children(&page, "top").contains(&"synced".to_owned()));
    // Joined, none synced: the section says so.
    drawn.synced = Some(Vec::new());
    let page = drawn.page();
    assert_eq!(page["nodes"]["synced:empty"]["kind"], "text");
}
