//! Sample Secrets pages: drawn from fixture answers, and built from a
//! secrets store over a fixture provider. Every value is a fixture. The
//! page's tests use them; the worker checks each page as it would a
//! published one (feature `samples`).

use super::*;
use crate::{Providers, policy};
use serde::de::DeserializeOwned;
use std::sync::{Arc, atomic::AtomicUsize};
use vendetta_protocol::secrets::{
    Described, Item, ProviderStatus, RevealArgs, SearchArgs, SearchResult, SecretRef, SecretValue,
    VaultName,
};

pub(crate) const NOW: u64 = 1_800_000_000_000;
pub(crate) const HOUR: u64 = 60 * 60 * 1000;

pub(crate) fn from<T: DeserializeOwned>(value: Value) -> T {
    serde_json::from_value(value).expect("fixture reads")
}

// ---- Drawn from fixture answers ----

pub(crate) fn status() -> StatusAnswer {
    from(
        json!({"yolo": false, "providers": [{"scheme": "pass", "plugin": "proton-pass",
        "status": {"name": "Proton Pass", "state": "ready", "account": "owner@example.com",
            "vaults": [{"id": "v1", "name": "Agents", "writable": true},
                {"id": "v2", "name": "Personal", "writable": true},
                {"id": "v3", "name": "Shared", "writable": false}]},
        "agent_vaults": ["v1", "v3"]}]}),
    )
}

pub(crate) fn config() -> Value {
    json!({"agent_vaults": ["pass://Shared"],
        "allow": [{"item": "pass://Agents/Deploy key", "projects": ["site"]}]})
}

pub(crate) fn app() -> Value {
    json!({"agent_vaults": ["pass://v1"], "save_vaults": ["pass://v1"],
        "allow": [{"item": "pass://Agents/GitHub PAT/password", "projects": ["vendetta"]}]})
}

pub(crate) fn policy_view(pending: bool) -> PolicyView {
    let mut view = json!({
        "effective": {"agent_vaults": ["pass://Shared", "pass://v1"], "save_vaults": ["pass://v1"],
            "allow": [{"item": "pass://Agents/Deploy key", "projects": ["site"]},
                {"item": "pass://Agents/GitHub PAT/password", "projects": ["vendetta"]}]},
        "config": config(), "app": app()});
    if pending {
        view["config_pending"] = json!({"hash": "h1",
            "policy": {"yolo": true, "agent_vaults": ["pass://Shared", "pass://*"],
                "save_vaults": ["pass://*"],
                // The Deploy key entry lost its projects; npm is new.
                "allow": [{"item": "pass://Agents/Deploy key"},
                    {"item": "pass://Agents/npm/token", "projects": ["site"]}]},
            "references": [
                {"plugin": "telegram", "path": ["token"], "reference": "pass://Vendetta/Telegram bot",
                    "command": ["/opt/tg-bot", "--verbose"], "new": true},
                {"plugin": "discord", "path": ["token"], "reference": "pass://Vendetta/Discord bot", "new": false}],
            "providers": [{"scheme": "op", "plugin": "one", "command": ["/opt/op-plugin"]}]});
    }
    from(view)
}

pub(crate) fn grants() -> Vec<Grant> {
    from(json!([
        {"id": "g1", "subject": {"kind": "conversation", "key": "claude:abc"}, "access": "read",
            "scope": "session", "created_ms": NOW - HOUR, "expires_ms": NOW + 6 * HOUR,
            "request": "r1", "items": [{"scheme": "pass", "vault_id": "v1", "vault": "Agents",
                "item_id": "i1", "title": "GitHub PAT", "field": "password"}]},
        {"id": "g2", "subject": {"kind": "project", "name": "vendetta"}, "access": "save",
            "scope": "project", "created_ms": NOW - 2 * HOUR, "expires_ms": NOW + 72 * HOUR,
            "request": "r2", "items": [{"scheme": "pass", "vault_id": "v1", "vault": "Agents"}]},
        {"id": "g3", "subject": {"kind": "conversation", "key": "claude:old"}, "access": "read",
            "scope": "session", "created_ms": NOW - 9 * HOUR, "expires_ms": NOW - 1,
            "request": "r3", "items": [{"scheme": "pass", "vault_id": "v1", "vault": "Agents",
                "item_id": "i2", "title": "Old", "field": "password"}]},
        {"id": "g4", "subject": {"kind": "conversation", "key": "claude:abc"}, "access": "read",
            "scope": "once", "created_ms": NOW - 3 * HOUR, "request": "r4",
            "items": [{"scheme": "pass", "vault_id": "v1", "vault": "Agents", "item_id": "i3",
                "title": "npm", "field": "token"}]},
    ]))
}

pub(crate) fn audit() -> AuditAnswer {
    from(json!({"more": true, "entries": [
        {"seq": 5, "at_ms": NOW - 500, "action": "reveal", "outcome": "ok",
            "actor": {"kind": "agent", "conversation_key": "claude:evil",
                "title": "You confirmed config", "project": "site"},
            "items": [{"scheme": "pass", "vault": "Agents", "title": "npm"}],
            "granted": {"by": "yolo"}},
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

pub(crate) fn chats() -> Vec<ChatApprovals> {
    vec![
        ChatApprovals {
            platform: "telegram".into(),
            title: "Telegram".into(),
            config: true,
            app: true,
        },
        ChatApprovals {
            platform: "discord".into(),
            title: "Discord".into(),
            config: false,
            app: true,
        },
    ]
}

pub(crate) struct Drawn {
    pub(crate) status: StatusAnswer,
    pub(crate) policy: PolicyView,
    pub(crate) grants: Vec<Grant>,
    pub(crate) audit: AuditAnswer,
    pub(crate) chats: Vec<ChatApprovals>,
    pub(crate) titles: BTreeMap<String, String>,
    pub(crate) config: crate::policy::FromConfig,
    pub(crate) items: Vec<(String, vendetta_protocol::secrets::Item)>,
    pub(crate) synced: Option<Vec<crate::SyncedRow>>,
    pub(crate) now_ms: u64,
}

impl Drawn {
    pub(crate) fn new(pending: bool) -> Self {
        Self {
            status: status(),
            policy: policy_view(pending),
            grants: grants(),
            audit: audit(),
            chats: chats(),
            titles: BTreeMap::from([("claude:abc".to_owned(), "Release".to_owned())]),
            config: crate::policy::parse_config(
                "[plugins.telegram]\ntoken = { secret = \"pass://Agents/Bot\" }\napi = { command = [\"pass-cli\"] }\n",
            )
            .unwrap(),
            items: vec![(
                "pass".to_owned(),
                from(json!({"id": "i1", "vault": {"id": "v1", "name": "Agents"},
                    "title": "GitHub PAT", "kind": "login", "fields": ["password"]})),
            )],
            synced: Some(vec![crate::SyncedRow {
                name: "claude".into(),
                version: 3,
                holders: 2,
                here: true,
                pending: vec![("ffeeddccbbaa9988".into(), "lab".into())],
            }]),
            now_ms: NOW,
        }
    }

    pub(crate) fn input(&self) -> Input<'_> {
        Input {
            status: &self.status,
            policy: &self.policy,
            grants: &self.grants,
            audit: &self.audit,
            approvals: &self.chats,
            titles: &self.titles,
            config: &self.config,
            items: &self.items,
            synced: self.synced.as_deref(),
            now_ms: self.now_ms,
        }
    }

    pub(crate) fn page(&self) -> Value {
        page(&self.input())
    }
}

// ---- Built from, and acting on, a worker's secrets store ----

/// A provider serving `test`: Agents (writable), Private (writable), and
/// Shared (read only).
pub(crate) struct Fixture {
    pub(crate) status_calls: Arc<AtomicUsize>,
    /// Its status call hangs until stopped, as a stuck provider's would.
    pub(crate) hangs: bool,
    /// It runs on demand and is down.
    pub(crate) asleep: Arc<AtomicBool>,
    /// The status calls made as a background read.
    pub(crate) quiet_calls: Arc<AtomicUsize>,
}

pub(crate) fn vault(id: &str, name: &str, writable: bool) -> Vault {
    Vault {
        id: id.into(),
        name: name.into(),
        writable,
    }
}

impl Providers for Fixture {
    fn served(&self) -> Vec<(String, String)> {
        vec![("test".into(), "fake".into())]
    }
    fn asleep(&self, _: &str) -> bool {
        self.asleep.load(Ordering::SeqCst)
    }
    fn status(&self, _: &str, asker: &crate::Asker, stop: &AtomicBool) -> Result<ProviderStatus> {
        self.status_calls.fetch_add(1, Ordering::SeqCst);
        if asker.quiet {
            self.quiet_calls.fetch_add(1, Ordering::SeqCst);
        }
        if self.hangs {
            let started = Instant::now();
            while !stop.load(Ordering::Acquire) {
                ensure!(started.elapsed() < Duration::from_secs(20), "never stopped");
                std::thread::sleep(Duration::from_millis(10));
            }
            bail!("secrets_failed: the caller went");
        }
        Ok(ProviderStatus {
            name: "Fixture".into(),
            state: ProviderState::Ready,
            account: Some("owner@example.test".into()),
            vaults: vec![
                vault("v-a", "Agents", true),
                vault("v-p", "Private", true),
                vault("v-s", "Shared", false),
            ],
        })
    }
    fn search(
        &self,
        _: &str,
        _: &SearchArgs,
        _: &crate::Asker,
        _: &AtomicBool,
    ) -> Result<SearchResult> {
        Ok(SearchResult { items: Vec::new() })
    }
    fn describe(
        &self,
        reference: &SecretRef,
        _: Duration,
        _: &crate::Asker,
        _: &AtomicBool,
    ) -> Result<Described> {
        ensure!(
            ["v-a", "Agents"].contains(&reference.vault())
                && ["i-gh", "GitHub PAT"].contains(&reference.item()),
            "secrets_not_found"
        );
        Ok(Described {
            item: Item {
                id: "i-gh".into(),
                vault: VaultName {
                    id: "v-a".into(),
                    name: "Agents".into(),
                },
                title: "GitHub PAT".into(),
                kind: "login".into(),
                fields: vec!["password".into()],
                username: None,
                urls: Vec::new(),
            },
            field: reference.field_or_default().to_owned(),
        })
    }
    fn reveal(
        &self,
        _: &str,
        _: &RevealArgs,
        _: &crate::Asker,
        _: &AtomicBool,
    ) -> Result<SecretValue> {
        bail!("the page never reveals")
    }
    fn save(
        &self,
        _: &str,
        _: &vendetta_protocol::secrets::SaveArgs,
        _: &crate::Asker,
        _: &AtomicBool,
    ) -> Result<Item> {
        bail!("the page never saves")
    }
}

pub(crate) const CONFIG: &str = r#"
[secrets]
agent_vaults = ["test://Agents"]

[[secrets.allow]]
item = "test://Agents/Deploy key"
projects = ["site"]

[plugins.discord]
secret_approvals = false
"#;

/// A worker's secrets over the fixture; its config and the provider's status
/// calls, for the page's tests.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) struct Store {
    pub(crate) secrets: Secrets,
    pub(crate) config: Arc<Mutex<String>>,
    pub(crate) status_calls: Arc<AtomicUsize>,
    pub(crate) asleep: Arc<AtomicBool>,
    pub(crate) quiet_calls: Arc<AtomicUsize>,
    pub(crate) _dir: tempfile::TempDir,
}

/// A worker's secrets over the fixture, its config confirmed.
pub(crate) fn store() -> Store {
    store_over(false)
}

pub(crate) fn store_over(hangs: bool) -> Store {
    let dir = tempfile::tempdir().unwrap();
    let config = Arc::new(Mutex::new(CONFIG.to_owned()));
    let status_calls = Arc::new(AtomicUsize::new(0));
    let (asleep, quiet_calls) = (
        Arc::new(AtomicBool::new(false)),
        Arc::new(AtomicUsize::new(0)),
    );
    let read = {
        let config = config.clone();
        Box::new(move || policy::parse_config(&config.lock().unwrap()))
    };
    let secrets = Secrets::new(
        dir.path().join("secrets"),
        Box::new(Fixture {
            status_calls: status_calls.clone(),
            hangs,
            asleep: asleep.clone(),
            quiet_calls: quiet_calls.clone(),
        }),
        read,
        Box::new(|| std::path::PathBuf::from("/nonexistent/config.toml")),
    );
    let hash = secrets.policy_view().unwrap().config_pending.unwrap().hash;
    secrets.confirm(&Who::Owner, &hash).unwrap();
    Store {
        secrets,
        config,
        status_calls,
        asleep,
        quiet_calls,
        _dir: dir,
    }
}

impl Store {
    pub(crate) fn status(&self) -> StatusAnswer {
        self.secrets
            .status(&Who::Owner, &AtomicBool::new(false))
            .unwrap()
    }
}

/// Each sample page with its contribution, for the worker's own checks of
/// a published page: pending and settled, with no provider, with text that
/// needs cleaning, and built from a store.
pub fn pages() -> Vec<(Value, Value)> {
    let mut pages = Vec::new();
    for pending in [true, false] {
        let drawn = Drawn::new(pending);
        pages.push((contribution(&drawn.input()), drawn.page()));
    }
    let mut drawn = Drawn::new(false);
    drawn.status.providers.clear();
    drawn.grants.clear();
    drawn.policy.effective.yolo = true;
    pages.push((contribution(&drawn.input()), drawn.page()));
    let mut drawn = Drawn::new(false);
    drawn
        .titles
        .insert("claude:abc".into(), "Re\rlease\u{7}".into());
    drawn.grants[0].items[0].title = Some(format!("{}\n", "x".repeat(400)));
    let items = drawn.grants[0].items.clone();
    drawn.grants[0].items.extend(items);
    pages.push((contribution(&drawn.input()), drawn.page()));
    let store = store();
    let status = store.status();
    pages.push(
        build(
            &store.secrets,
            &status,
            &[],
            &["discord".into(), "telegram".into()],
            NOW,
        )
        .unwrap(),
    );
    pages
}
