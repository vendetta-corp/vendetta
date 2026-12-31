//! The provider against `tests/fake.py`, a stand-in pass-cli, secret-tool,
//! busctl, and macOS's security over fixture vaults: every method and error, the session's
//! setup, and what never reaches argv, an error, or another backend.

use super::*;
use crate::{
    pass::Provider,
    session::{Keyring, Session, Tools, base_environment},
};
use serde_json::{Value, json};
use std::{
    ffi::OsString,
    fs,
    os::unix::fs::PermissionsExt,
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};
use tempfile::TempDir;
use vendetta_protocol::{Caller, secrets::MAX_VALUE};

const TOKEN: &str = "pst_fixture-token::fixture-key";
const GITHUB: &str = "pp-fixture-github-Q7rX2mPz9LwK";
const NPM: &str = "pp-fixture-npm-T3vY8cHs1QaZ";
const BANK: &str = "pp-fixture-bank-Zc8Vm1Qk5Tr3";
const KEY: &str = "-----BEGIN OPENSSH PRIVATE KEY-----\npp-fixture-key-Wm5Rj2Gt7Lp0\n-----END OPENSSH PRIVATE KEY-----\n";
const SENTINEL: &str = "FAKE-STDERR-SENTINEL";

struct Fixture {
    dir: TempDir,
    provider: Provider,
}

fn fake() -> String {
    format!(
        "{}/tests/fake.py",
        std::env::var("CARGO_MANIFEST_DIR").unwrap()
    )
}

fn fixtures() -> Value {
    let big = "x".repeat(MAX_VALUE + 1);
    let item = |id: &str, share: &str, title: &str, kind: &str, fields: Value| json!({"id": id, "share": share, "title": title, "type": kind, "fields": fields});
    let mut trashed = item(
        "i-old",
        "s-agents",
        "GitHub old",
        "login",
        json!({"password": "pp-fixture-old-Hn6Kd3Bv"}),
    );
    trashed["state"] = json!("Trashed");
    let mut google = item(
        "i-google",
        "s-agents",
        "workspace.google.com",
        "login",
        json!({"password": "pp-fixture-google-Ks8Wd2Pq", "username": "", "email": "admin@example.org"}),
    );
    google["urls"] = json!(["https://workspace.google.com/", "https://admin.google.com"]);
    google["totp"] = json!({"totp": "492039"});
    json!({
        "token": TOKEN,
        "name": "vendetta-test",
        "shares": [
            {"id": "s-agents", "name": "Agents", "role": "Editor"},
            {"id": "s-personal", "name": "Personal", "role": "Owner"},
            {"id": "s-shared", "name": "Shared", "role": "Viewer"},
            {"id": "s-twin-1", "name": "Twin", "role": "Manager"},
            {"id": "s-twin-2", "name": "Twin", "role": {"Custom": {"name": "reader", "permission": 2}}},
            {"id": "s-custom", "name": "Custom", "role": {"Custom": {"name": "writer", "permission": 6}}},
        ],
        "items": [
            item("i-github", "s-agents", "GitHub PAT", "login", json!({"password": GITHUB, "username": "fixture-bot"})),
            item("i-npm", "s-agents", "npm", "custom", json!({"token": NPM})),
            item("i-key", "s-agents", "Deploy key", "ssh_key", json!({"private_key": KEY})),
            item("i-dup-1", "s-agents", "Duplicate", "login", json!({"password": "pp-fixture-dup-one-Pf2Lx9Cw"})),
            item("i-dup-2", "s-agents", "Duplicate", "login", json!({"password": "pp-fixture-dup-two-Ge7Nz4Rb"})),
            item("i-big", "s-agents", "Too big", "note", json!({"note": big})),
            trashed,
            item("i-bank", "s-personal", "Bank", "credit_card", json!({"number": BANK})),
            item("i-token", "s-twin-1", "Token", "login", json!({"password": "pp-fixture-twin-Rt5Wq8Ey"})),
            google,
        ],
        "values": [GITHUB, NPM, BANK, KEY, "pp-fixture-dup-one-Pf2Lx9Cw", "pp-fixture-twin-Rt5Wq8Ey", "pp-fixture-google-Ks8Wd2Pq"],
    })
}

fn tools(root: &std::path::Path, bus: bool) -> Tools {
    let tool = |name: &str| -> Vec<OsString> {
        vec!["python3".into(), fake().into(), root.into(), name.into()]
    };
    let mut inherited: Vec<(OsString, OsString)> = vec![
        ("PATH".into(), std::env::var_os("PATH").unwrap_or_default()),
        // What the plugin's own environment might hold: never passed on.
        (
            "PROTON_PASS_PERSONAL_ACCESS_TOKEN".into(),
            "pst_inherited::nope".into(),
        ),
        ("PROTON_PASS_KEY_PROVIDER".into(), "fs".into()),
        (
            "PROTON_PASS_SESSION_DIR".into(),
            "/nonexistent/session".into(),
        ),
        ("PASS_LOG_LEVEL".into(), "trace".into()),
    ];
    inherited.push((
        "DBUS_SESSION_BUS_ADDRESS".into(),
        if bus {
            "unix:path=/nonexistent/bus".into()
        } else {
            OsString::new()
        },
    ));
    Tools {
        pass_cli: tool("pass-cli"),
        keyring: Keyring::SecretService {
            secret_tool: tool("secret-tool"),
            busctl: tool("busctl"),
        },
        base_env: base_environment(inherited.into_iter()),
    }
}

#[test]
fn settings_schema_is_current() {
    vendetta_protocol::plugin_settings::check_settings_schema::<Settings>("proton-pass");
}

fn test_keyring() -> Vec<(String, String)> {
    vec![
        ("application".into(), "vendetta".into()),
        ("credential".into(), "proton-pass".into()),
    ]
}

impl Fixture {
    fn new() -> Self {
        Self::with(true, pass::KEPT, Duration::from_secs(10))
    }

    fn with(bus: bool, kept: Duration, check_every: Duration) -> Self {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("fixtures.json"), fixtures().to_string()).unwrap();
        fs::write(
            dir.path().join("keyring.json"),
            json!({"attributes": {"application": "vendetta", "credential": "proton-pass"}, "token": TOKEN})
                .to_string(),
        )
        .unwrap();
        let session = Session::new(
            dir.path().join("state/proton-pass"),
            tools(dir.path(), bus),
            test_keyring(),
        )
        .checking_every(check_every);
        Self {
            provider: Provider::with_lifetime(session, kept),
            dir,
        }
    }

    fn call(&mut self, method: &str, args: Value) -> Result<Value, String> {
        let stop = AtomicBool::new(false);
        let deadline = Instant::now() + Duration::from_secs(30);
        let result = self
            .provider
            .handle(method, args, deadline, &stop)
            .map_err(|fault| fault.to_string());
        if let Err(error) = &result {
            assert!(
                !error.contains(SENTINEL),
                "pass-cli's output passed on: {error}"
            );
        }
        result
    }

    fn error(&mut self, method: &str, args: Value) -> String {
        self.call(method, args).expect_err("an error")
    }

    fn calls(&self) -> Vec<Value> {
        fs::read_to_string(self.dir.path().join("calls.jsonl"))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    /// pass-cli runs whose argv starts with `words`.
    fn runs(&self, words: &[&str]) -> Vec<Value> {
        self.calls()
            .into_iter()
            .filter(|call| {
                call["tool"] == "pass-cli"
                    && words
                        .iter()
                        .enumerate()
                        .all(|(index, word)| call["argv"][index] == *word)
            })
            .collect()
    }

    fn write(&self, name: &str, text: &str) {
        fs::write(self.dir.path().join(name), text).unwrap();
    }

    fn state(&self) -> std::path::PathBuf {
        self.dir.path().join("state/proton-pass")
    }

    fn current(&self) -> std::path::PathBuf {
        let link = self.state().join("current");
        self.state().join(fs::read_link(link).unwrap())
    }

    fn expire_session(&self) {
        fs::write(
            self.current().join("fake-session.json"),
            r#"{"expired": true}"#,
        )
        .unwrap();
    }

    /// Every rule the fake checks held: no logout, no secret on argv, the
    /// keyring backend, the plugin's own session, no inherited token.
    fn clean(&self) {
        let violations = fs::read_to_string(self.dir.path().join("violations")).unwrap_or_default();
        assert!(violations.is_empty(), "{violations}");
    }
}

fn status_of(fixture: &mut Fixture) -> Value {
    fixture.call("status", json!({})).unwrap()
}

#[test]
fn status_signs_in_once_with_the_keyrings_token_into_its_own_session() {
    let mut fixture = Fixture::new();
    let status = status_of(&mut fixture);
    assert_eq!(status["name"], "Proton Pass");
    assert_eq!(status["state"], "ready");
    assert_eq!(status["account"], "vendetta-test");
    let vaults: Vec<(String, bool)> = status["vaults"]
        .as_array()
        .unwrap()
        .iter()
        .map(|vault| {
            (
                vault["name"].as_str().unwrap().to_owned(),
                vault["writable"].as_bool().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        vaults,
        [
            ("Agents".into(), true),
            ("Personal".into(), true),
            ("Shared".into(), false),
            ("Twin".into(), true),
            ("Twin".into(), false),
            ("Custom".into(), true),
        ]
    );
    assert_eq!(status["vaults"][0]["id"], "s-agents");
    assert_eq!(fixture.runs(&["login"]).len(), 1);
    let login = &fixture.runs(&["login"])[0];
    assert_eq!(login["argv"], json!(["login"]));
    assert!(
        login["env"]
            .as_array()
            .unwrap()
            .contains(&json!("PROTON_PASS_PERSONAL_ACCESS_TOKEN"))
    );
    let session = fixture.current();
    assert_eq!(
        fs::metadata(&session).unwrap().permissions().mode() & 0o777,
        0o700
    );
    assert_eq!(
        fs::metadata(fixture.state()).unwrap().permissions().mode() & 0o777,
        0o700
    );
    // Again: the session holds, so no login, and the vaults come from the
    // kept list; `info` came before work.
    status_of(&mut fixture);
    assert_eq!(fixture.runs(&["login"]).len(), 1);
    assert_eq!(fixture.runs(&["share", "list"]).len(), 1);
    let order: Vec<String> = fixture
        .calls()
        .iter()
        .map(|call| match call["tool"].as_str().unwrap() {
            "pass-cli" => call["argv"][0].as_str().unwrap().to_owned(),
            tool => tool.to_owned(),
        })
        .collect();
    assert_eq!(
        order[..5],
        ["busctl", "secret-tool", "login", "info", "share"]
    );
    for call in fixture.calls() {
        if call["tool"] == "pass-cli" {
            assert_eq!(call["key_provider"], "keyring");
            assert_eq!(call["linux_keyring"], "dbus");
            assert!(
                call["session"]
                    .as_str()
                    .unwrap()
                    .starts_with(session.parent().unwrap().to_str().unwrap())
            );
        }
    }
    fixture.clean();
}

#[test]
fn status_says_locked_signed_out_or_error_without_vaults() {
    let mut fixture = Fixture::new();
    fixture.write("locked", "true");
    let status = status_of(&mut fixture);
    assert_eq!(status["state"], "locked");
    assert_eq!(status["vaults"], json!([]));
    assert!(
        fixture.runs(&[]).is_empty(),
        "pass-cli ran with the keyring locked"
    );
    fixture.write("locked", "fail");
    assert_eq!(status_of(&mut fixture)["state"], "error");
    fixture.write("locked", "false");

    // No token in the keyring, then one Proton refuses: signed out, and the
    // refused token is not tried again at once.
    fs::remove_file(fixture.dir.path().join("keyring.json")).unwrap();
    assert_eq!(status_of(&mut fixture)["state"], "signed_out");
    assert!(fixture.runs(&["login"]).is_empty());
    let keyring = |token: &str| {
        json!({"attributes": {"application": "vendetta", "credential": "proton-pass"}, "token": token})
            .to_string()
    };
    fixture.write("keyring.json", &keyring("pst_wrong::key"));
    assert_eq!(status_of(&mut fixture)["state"], "signed_out");
    assert_eq!(status_of(&mut fixture)["state"], "signed_out");
    assert_eq!(fixture.runs(&["login"]).len(), 1);
    // The failed attempt's folder is gone; nothing points at one.
    assert!(!fixture.state().join("current").exists());
    let leftover = fs::read_dir(fixture.state())
        .unwrap()
        .filter(|entry| {
            entry
                .as_ref()
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with("session-")
        })
        .count();
    assert_eq!(leftover, 0);
    fixture.write("keyring.json", &keyring("not a token"));
    assert_eq!(status_of(&mut fixture)["state"], "signed_out");
    // A new token in the keyring is tried at once.
    fixture.write("keyring.json", &keyring(TOKEN));
    assert_eq!(status_of(&mut fixture)["state"], "ready");
    fixture.clean();

    let mut busless = Fixture::with(false, pass::KEPT, Duration::from_secs(10));
    assert_eq!(status_of(&mut busless)["state"], "error");
    assert!(busless.calls().is_empty());
}

/// The macOS login keychain's token, read by `security`, never one that is locked.
#[test]
fn a_keychain_gives_the_token_unless_it_is_locked() {
    let keychain = |locked: fn() -> Option<bool>| {
        let mut fixture = Fixture::new();
        fixture.write(
            "keyring.json",
            &json!({"attributes": {"service": "vendetta", "account": "proton-pass"}, "token": TOKEN})
                .to_string(),
        );
        let root = fixture.dir.path();
        let mut tools = tools(root, false);
        tools.keyring = Keyring::Keychain {
            security: vec![
                "python3".into(),
                fake().into(),
                root.into(),
                "security".into(),
            ],
            locked,
        };
        let session = Session::new(root.join("state/proton-pass"), tools, default_keyring(true));
        fixture.provider = Provider::with_lifetime(session, pass::KEPT);
        fixture
    };
    let mut open = keychain(|| Some(false));
    assert_eq!(status_of(&mut open)["state"], "ready");
    assert_eq!(open.calls()[0]["tool"], "security");
    open.clean();

    // An item that is not there, and one `security` may not read.
    let mut empty = keychain(|| Some(false));
    fs::remove_file(empty.dir.path().join("keyring.json")).unwrap();
    assert_eq!(status_of(&mut empty)["state"], "signed_out");
    let mut refusing = keychain(|| Some(false));
    refusing.write("refuse", "");
    assert_eq!(status_of(&mut refusing)["state"], "error");
    assert!(refusing.runs(&[]).is_empty());
    // Refused outright, and by a dialog nobody answers.
    for how in ["", "ask"] {
        refusing.write("refuse", how);
        let started = Instant::now();
        let fault = refusing
            .provider
            .session
            .token(started + Duration::from_secs(1), &AtomicBool::new(false))
            .unwrap_err();
        assert!(fault.words.contains("delete the item"), "{how}");
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    let mut locked = keychain(|| Some(true));
    assert_eq!(status_of(&mut locked)["state"], "locked");
    assert!(locked.calls().is_empty(), "a locked keychain was read");
    let mut gone = keychain(|| None);
    assert_eq!(status_of(&mut gone)["state"], "error");
    assert!(gone.calls().is_empty());
}

#[test]
fn an_ended_session_is_renewed_in_a_new_folder() {
    // `info` before work finds it ended: a fresh login, the old folder kept.
    let mut fixture = Fixture::with(true, pass::KEPT, Duration::ZERO);
    status_of(&mut fixture);
    let first = fixture.current();
    fixture.expire_session();
    let found = fixture
        .call("search", json!({"query": "github", "limit": 5}))
        .unwrap();
    assert_eq!(found["items"][0]["id"], "i-github");
    let second = fixture.current();
    assert_ne!(first, second);
    assert!(first.is_dir());
    assert_eq!(fixture.runs(&["login"]).len(), 2);
    fixture.clean();

    // Ended after `info` vouched for it: renewed, and the read run once more.
    let mut fixture = Fixture::new();
    status_of(&mut fixture);
    fixture.expire_session();
    let revealed = fixture
        .call(
            "reveal",
            json!({"vault": "s-agents", "item": "i-npm", "field": "token", "reason": "test"}),
        )
        .unwrap();
    assert_eq!(revealed["value"], NPM);
    assert_eq!(fixture.runs(&["login"]).len(), 2);
    assert_eq!(fixture.runs(&["item", "view"]).len(), 2);
    fixture.clean();
}

#[test]
fn search_matches_titles_in_the_vaults_asked_for() {
    let mut fixture = Fixture::new();
    let titles = |found: Value| -> Vec<String> {
        found["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["title"].as_str().unwrap().to_owned())
            .collect()
    };
    let found = fixture
        .call("search", json!({"query": "GITHUB", "limit": 50}))
        .unwrap();
    // The trashed one is never listed.
    assert_eq!(titles(found.clone()), ["GitHub PAT"]);
    assert_eq!(
        found["items"][0],
        json!({"id": "i-github", "vault": {"id": "s-agents", "name": "Agents"}, "title": "GitHub PAT",
               "kind": "login", "fields": ["password"]})
    );
    let all = fixture
        .call("search", json!({"query": "", "limit": 50}))
        .unwrap();
    assert_eq!(
        titles(all.clone()),
        [
            "GitHub PAT",
            "npm",
            "Deploy key",
            "Duplicate",
            "Duplicate",
            "Too big",
            "workspace.google.com",
            "Bank",
            "Token"
        ]
    );
    assert_eq!(all["items"][7]["kind"], "card");
    assert_eq!(all["items"][7]["fields"], json!(["number"]));
    assert_eq!(all["items"][2]["fields"], json!(["private_key"]));
    // An empty list of vaults is none of them; only no list is every one.
    let none = fixture
        .call("search", json!({"query": "", "vaults": [], "limit": 50}))
        .unwrap();
    assert_eq!(none, json!({"items": []}));
    let personal = fixture
        .call(
            "search",
            json!({"query": "", "vaults": ["s-personal", "s-unknown"], "limit": 50}),
        )
        .unwrap();
    assert_eq!(titles(personal), ["Bank"]);
    let two = fixture
        .call("search", json!({"query": "", "limit": 2}))
        .unwrap();
    assert_eq!(titles(two), ["GitHub PAT", "npm"]);
    let capped = fixture
        .call("search", json!({"query": "", "limit": 1000}))
        .unwrap();
    assert_eq!(capped["items"].as_array().unwrap().len(), 9);
    // Lists are kept: the searches above listed each vault once.
    assert_eq!(fixture.runs(&["item", "list"]).len(), 6);
    assert_eq!(fixture.runs(&["share", "list"]).len(), 1);
    // Search reads no value.
    assert!(fixture.runs(&["item", "view"]).is_empty());
    fixture.clean();
}

#[test]
fn describe_names_one_item_and_reads_no_value() {
    let mut fixture = Fixture::new();
    let described = fixture
        .call("describe", json!({"reference": "pass://Agents/GitHub PAT"}))
        .unwrap();
    assert_eq!(
        described,
        json!({"item": {"id": "i-github", "vault": {"id": "s-agents", "name": "Agents"},
                        "title": "GitHub PAT", "kind": "login", "fields": ["password"]},
               "field": "password"})
    );
    // By ids; the field as named, checked only when it is read.
    let by_ids = fixture
        .call(
            "describe",
            json!({"reference": "pass://s-agents/i-npm/Token"}),
        )
        .unwrap();
    assert_eq!(by_ids["field"], "Token");
    assert_eq!(by_ids["item"]["kind"], "custom");
    let missing = fixture
        .call("describe", json!({"reference": "pass://Agents/npm"}))
        .unwrap();
    assert_eq!(missing["field"], "password");
    let twin = fixture
        .call("describe", json!({"reference": "pass://s-twin-1/Token"}))
        .unwrap();
    assert_eq!(twin["item"]["id"], "i-token");
    let cases = [
        ("pass://Twin/Token", "secrets_ambiguous"),
        ("pass://Agents/Duplicate", "secrets_ambiguous"),
        ("pass://Nowhere/GitHub PAT", "secrets_not_found"),
        ("pass://Agents/Nothing here", "secrets_not_found"),
        ("pass://Agents/GitHub old", "secrets_not_found"),
        ("test://Agents/GitHub PAT", "secrets_not_found"),
    ];
    for (reference, code) in cases {
        let error = fixture.error("describe", json!({"reference": reference}));
        assert!(error.starts_with(code), "{reference}: {error}");
        // Never a name the caller chose.
        for name in [
            "Twin",
            "Token",
            "Duplicate",
            "Nowhere",
            "Nothing",
            "npm",
            "GitHub",
            "password",
        ] {
            assert!(!error.contains(name), "{reference}: {error}");
        }
    }
    // An item made after the list was kept is found: a miss lists again.
    let mut fixtures: Value = serde_json::from_str(
        &fs::read_to_string(fixture.dir.path().join("fixtures.json")).unwrap(),
    )
    .unwrap();
    fixtures["items"].as_array_mut().unwrap().push(
        json!({"id": "i-later", "share": "s-agents", "title": "Later", "type": "login", "fields": {"password": "pp-fixture-later"}}),
    );
    fixture.write("fixtures.json", &fixtures.to_string());
    let later = fixture
        .call("describe", json!({"reference": "pass://Agents/Later"}))
        .unwrap();
    assert_eq!(later["item"]["id"], "i-later");
    // Describing reads no value, so Proton Pass logs only reveals.
    assert!(fixture.runs(&["item", "view"]).is_empty());
    fixture.clean();
}

#[test]
fn reveal_reads_one_field_anew_each_time_with_its_reason() {
    let mut fixture = Fixture::new();
    let reveal = |vault: &str, item: &str, field: &str| json!({"vault": vault, "item": item, "field": field, "reason": "publish v1.2\nnow"});
    let revealed = fixture
        .call("reveal", reveal("s-agents", "i-github", "password"))
        .unwrap();
    assert_eq!(revealed, json!({"value": GITHUB}));
    let views = fixture.runs(&["item", "view"]);
    assert_eq!(views[0]["reason"], "publish v1.2 now");
    assert_eq!(
        views[0]["argv"],
        json!([
            "item",
            "view",
            "--share-id=s-agents",
            "--item-id=i-github",
            "--field=password"
        ])
    );
    // No value is kept: the same field again is read again, its name as given.
    let again = fixture
        .call("reveal", reveal("s-agents", "i-github", "Password"))
        .unwrap();
    assert_eq!(again["value"], GITHUB);
    let views = fixture.runs(&["item", "view"]);
    assert_eq!(views.len(), 2);
    assert_eq!(views[1]["argv"][4], "--field=Password");
    // A locked keyring stops the next read, though one was just served.
    let mut locking = Fixture::with(true, pass::KEPT, Duration::ZERO);
    locking
        .call("reveal", reveal("s-agents", "i-npm", "token"))
        .unwrap();
    locking.write("locked", "true");
    let error = locking.error("reveal", reveal("s-agents", "i-npm", "token"));
    assert!(error.starts_with("secrets_locked"), "{error}");
    locking.clean();
    // A value's own line ends stay; only pass-cli's is dropped.
    let key = fixture
        .call("reveal", reveal("s-agents", "i-key", "private_key"))
        .unwrap();
    assert_eq!(key["value"], KEY);
    let cases = [
        (reveal("s-agents", "i-big", "note"), "secrets_too_large"),
        (reveal("s-agents", "i-npm", "password"), "secrets_no_field"),
        (
            reveal("s-agents", "i-gone", "password"),
            "secrets_not_found",
        ),
        (reveal("s-agents", "", "password"), "secrets_not_found"),
        (reveal("s-agents", "i-npm", "x\ny"), "secrets_not_found"),
        (json!({"vault": "s-agents"}), "secrets_failed"),
    ];
    for (args, code) in cases {
        let error = fixture.error("reveal", args.clone());
        assert!(error.starts_with(code), "{args}: {error}");
    }
    // An id that looks like an option stays a value.
    let error = fixture.error("reveal", reveal("--output=json", "i-github", "password"));
    assert!(error.starts_with("secrets_not_found"), "{error}");
    fixture.clean();
}

#[test]
fn save_makes_a_login_from_stdin_and_never_twice() {
    let mut fixture = Fixture::new();
    let token = "pp-fixture-saved-Jd6Hs2Lf9Kq4";
    let extra = "pp-fixture-saved-extra-Bn1XyQ";
    let saved = fixture
        .call(
            "save",
            json!({"vault": "s-agents", "title": "Cloudflare deploy", "username": "deploy@example.invalid",
                   "urls": ["https://dash.cloudflare.com"], "fields": {"password": token, "api_key": extra},
                   "note": "zone:read, expires 2027-01-01", "reason": "save the minted token"}),
        )
        .unwrap();
    assert_eq!(
        saved,
        json!({"item": {"id": "i-new-1", "vault": {"id": "s-agents", "name": "Agents"},
                        "title": "Cloudflare deploy", "kind": "login", "fields": ["api_key", "password"],
                        "username": "deploy@example.invalid", "urls": ["https://dash.cloudflare.com"]}})
    );
    let creates = fixture.runs(&["item", "create", "login"]);
    assert_eq!(creates.len(), 1);
    assert_eq!(creates[0]["reason"], "save the minted token");
    assert!(creates[0]["stdin_sha256"].is_string());
    let updates = fixture.runs(&["item", "update"]);
    assert_eq!(updates.len(), 1);
    assert!(
        updates[0]["argv"]
            .as_array()
            .unwrap()
            .contains(&json!("note=zone:read, expires 2027-01-01"))
    );
    // No value on argv anywhere (the fake checks every run), and none in a file but the fake's own.
    let calls = fs::read_to_string(fixture.dir.path().join("calls.jsonl")).unwrap();
    assert!(!calls.contains(token) && !calls.contains(extra));
    // The list was dropped: the new item is found at once, and reads back.
    let found = fixture
        .call("search", json!({"query": "cloudflare", "limit": 5}))
        .unwrap();
    assert_eq!(found["items"][0]["id"], "i-new-1");
    let read = fixture
        .call(
            "reveal",
            json!({"vault": "s-agents", "item": "i-new-1", "field": "api_key", "reason": "check"}),
        )
        .unwrap();
    assert_eq!(read["value"], extra);

    let save = |vault: &str, fields: Value| json!({"vault": vault, "title": "T", "fields": fields, "reason": "r"});
    let cases = [
        (
            save("s-shared", json!({"password": "pp-fixture-no"})),
            "secrets_read_only",
        ),
        (
            save("s-twin-2", json!({"password": "pp-fixture-no"})),
            "secrets_read_only",
        ),
        (
            save("s-unknown", json!({"password": "pp-fixture-no"})),
            "secrets_not_found",
        ),
        (
            save("Agents", json!({"password": "pp-fixture-no"})),
            "secrets_not_found",
        ),
        (
            save("s-agents", json!({"password": "x".repeat(MAX_VALUE + 1)})),
            "secrets_too_large",
        ),
        (
            save("s-agents", json!({"username": "pp-fixture-no"})),
            "secrets_failed",
        ),
        (
            save("s-agents", json!({"a.b": "pp-fixture-no"})),
            "secrets_failed",
        ),
        (save("s-agents", json!({"password": ""})), "secrets_failed"),
        (save("s-agents", json!({})), "secrets_failed"),
    ];
    for (args, code) in cases {
        let error = fixture.error("save", args.clone());
        assert!(error.starts_with(code), "{error}");
    }
    assert_eq!(
        fixture.runs(&["item", "create"]).len(),
        1,
        "a refused save ran pass-cli"
    );
    // Saved to a custom role that may create.
    fixture
        .call(
            "save",
            save("s-custom", json!({"password": "pp-fixture-custom-ok"})),
        )
        .unwrap();
    // A create pass-cli fails is answered, and not run again.
    fixture.write(
        "fail.json",
        r#"{"command": "item create login", "stderr": "Error: error sending request"}"#,
    );
    let error = fixture.error(
        "save",
        save("s-agents", json!({"password": "pp-fixture-retry"})),
    );
    assert_eq!(error, "secrets_failed: Proton Pass is unreachable");
    assert_eq!(fixture.runs(&["item", "create"]).len(), 3);
    fixture.clean();
}

#[test]
fn a_failed_create_says_so_and_neither_the_title_nor_the_note_is_why() {
    let mut fixture = Fixture::new();
    let save = json!({"vault": "s-agents", "title": "Pages deploy token (CI) · 2026-12-09",
        "note": "é · ".repeat(200), "fields": {"password": "pp-fixture-388"}, "reason": "CI · deploy"});
    let saved = fixture.call("save", save.clone()).unwrap();
    assert_eq!(saved["item"]["title"], save["title"]);
    fixture.write(
        "fail.json",
        r#"{"command": "item create login", "stderr": "Error: weird"}"#,
    );
    assert_eq!(
        fixture.error("save", save),
        "secrets_failed: pass-cli failed"
    );
    fixture.clean();
}

#[test]
fn a_save_whose_note_fails_says_the_note_is_missing() {
    let mut fixture = Fixture::new();
    let save = json!({"vault": "s-agents", "title": "CI", "note": "zone:read",
        "fields": {"password": "pp-fixture-739"}, "reason": "r"});
    fixture.write(
        "fail.json",
        r#"{"command": "item update", "stderr": "Error: weird"}"#,
    );
    let saved = fixture.call("save", save).unwrap();
    assert_eq!(saved["item"]["title"], "CI");
    assert_eq!(saved["note_missing"], true);
    fixture.clean();
}

#[test]
fn pass_cli_failures_are_codes_and_fixed_words() {
    let mut fixture = Fixture::new();
    let reveal =
        json!({"vault": "s-agents", "item": "i-github", "field": "password", "reason": "r"});
    let failures = [
        (
            "Error: error sending request for url (https://pass-api)",
            "secrets_failed: Proton Pass is unreachable",
        ),
        (
            "Error: Error accessing credential [x]: NoStorageAccess(Unknown(1))",
            "secrets_failed: pass-cli could not read its key from the keyring",
        ),
        (
            "Error: API error status: 403 Forbidden",
            "secrets_failed: Proton Pass refused this session access",
        ),
        (
            "thread 'main' panicked at something new",
            "secrets_failed: pass-cli failed",
        ),
    ];
    for (stderr, expected) in failures {
        fixture.write(
            "fail.json",
            &json!({"command": "item view", "stderr": stderr}).to_string(),
        );
        assert_eq!(fixture.error("reveal", reveal.clone()), expected);
    }
    fixture.write(
        "fail.json",
        r#"{"command": "share list", "stderr": "Error: weird"}"#,
    );
    assert_eq!(
        fixture.error("search", json!({"query": "", "limit": 5})),
        "secrets_failed: pass-cli failed"
    );
    assert_eq!(
        fixture.error("nothing", json!({})),
        "secrets_failed: unknown method"
    );
    fixture.clean();
}

#[test]
fn only_the_worker_is_answered() {
    let fixture = Fixture::new();
    let provider = Mutex::new(fixture.provider);
    let call = |kind| ServiceCall {
        call: 7,
        service: "secrets-pass".into(),
        method: "status".into(),
        args: json!({}),
        caller: Caller {
            kind,
            plugin: None,
            on_behalf: None,
        },
        deadline_ms: u64::MAX,
    };
    let stop = AtomicBool::new(false);
    for kind in [
        CallerKind::Owner,
        CallerKind::Plugin,
        CallerKind::Any,
        CallerKind::Master,
    ] {
        let reply = answer(&provider, call(kind), &stop);
        assert_eq!(
            reply["error"],
            "secrets_denied: only the worker calls this provider"
        );
    }
    let reply = answer(&provider, call(CallerKind::Worker), &stop);
    assert_eq!(reply["result"]["state"], "ready");
}

#[test]
fn a_taken_call_is_always_answered() {
    let provider = Arc::new(Mutex::new(Fixture::new().provider));
    let poisoner = provider.clone();
    let _ = std::thread::spawn(move || {
        let _held = poisoner.lock().unwrap();
        panic!("poison the lock for the test");
    })
    .join();
    assert!(provider.is_poisoned());
    let call = ServiceCall {
        call: 9,
        service: "secrets-pass".into(),
        method: "status".into(),
        args: json!({}),
        caller: Caller {
            kind: CallerKind::Worker,
            plugin: None,
            on_behalf: None,
        },
        deadline_ms: u64::MAX,
    };
    let reply = answer(&provider, call, &AtomicBool::new(false));
    assert_eq!(reply["call"], 9);
    assert_eq!(
        reply["error"],
        "secrets_failed: the provider is unavailable"
    );
    assert_eq!(
        unread(4),
        json!({"call": 4, "error": "secrets_failed: the call could not be read"})
    );
}

#[test]
fn a_fill_reads_urls_the_sign_in_name_and_the_current_code() {
    let mut fixture = Fixture::new();
    let reveal = |item: &str, field: &str| json!({"vault": "s-agents", "item": item, "field": field, "reason": "fill"});
    let urls = fixture
        .call(
            "urls",
            json!({"vault": "s-agents", "item": "i-google", "reason": "check"}),
        )
        .unwrap();
    assert_eq!(
        urls,
        json!({"urls": ["https://workspace.google.com/", "https://admin.google.com"]})
    );
    let views = fixture.runs(&["item", "view"]);
    assert_eq!(views[0]["reason"], "check");
    assert_eq!(views[0]["argv"][4], "--output=json");
    // An empty username falls back to the login's email.
    let name = fixture
        .call("reveal", reveal("i-google", "username"))
        .unwrap();
    assert_eq!(name["value"], "admin@example.org");
    let name = fixture
        .call("reveal", reveal("i-github", "username"))
        .unwrap();
    assert_eq!(name["value"], "fixture-bot");
    // totp is the current code, never the seed.
    let code = fixture.call("reveal", reveal("i-google", "totp")).unwrap();
    assert_eq!(code["value"], "492039");
    let runs = fixture.runs(&["item", "totp"]);
    assert_eq!(runs[0]["reason"], "fill");
    let error = fixture.error("reveal", reveal("i-github", "totp"));
    assert!(error.starts_with("secrets_no_field"), "{error}");
    fixture.clean();
}

#[test]
fn the_service_is_the_workers_alone() {
    let declared = serde_json::to_value(declaration()).unwrap();
    assert_eq!(declared["name"], "secrets-pass");
    let methods: Vec<&str> = declared["methods"]
        .as_array()
        .unwrap()
        .iter()
        .map(|method| {
            assert!(
                method
                    .get("callers")
                    .is_none_or(|callers| callers == &json!([]))
            );
            method["name"].as_str().unwrap()
        })
        .collect();
    assert_eq!(
        methods,
        ["status", "search", "describe", "reveal", "urls", "save"]
    );
}

#[test]
fn its_table_is_checked_whole() {
    let parse = |text: &str| -> Result<Settings> {
        Ok(
            vendetta_plugin_rt::parse_plugin_table::<Settings>(text, "proton-pass")?
                .settings
                .unwrap_or_default(),
        )
    };
    let defaults = parse("").unwrap();
    for keychain in [false, true] {
        assert_eq!(
            keyring(defaults.keyring.clone(), keychain).unwrap(),
            default_keyring(keychain)
        );
    }
    let set = parse(
        "[plugins.proton-pass]\nenabled = true\npass_cli = '~/bin/pass-cli'\n\
         keyring = { service = 'vendetta', account = 'pass' }\n[plugins.app]\nx = 1\n",
    )
    .unwrap();
    for keychain in [false, true] {
        assert_eq!(
            keyring(set.keyring.clone(), keychain).unwrap(),
            [
                ("account".to_owned(), "pass".to_owned()),
                ("service".to_owned(), "vendetta".to_owned())
            ]
        );
    }
    // A keychain item has these two alone.
    let other = BTreeMap::from([("application".to_owned(), "vendetta".to_owned())]);
    assert!(keyring(Some(other.clone()), false).is_ok());
    assert!(keyring(Some(other), true).is_err());
    assert!(parse("[plugins.proton-pass]\nunknown = 1\n").is_err());
    assert!(keyring(Some(BTreeMap::new()), false).is_err());
    assert!(
        keyring(
            Some(BTreeMap::from([("a".to_owned(), String::new())])),
            false
        )
        .is_err()
    );

    let home = Path::new("/home/you");
    let path = std::ffi::OsString::from("/nonexistent/a:/nonexistent/b");
    assert_eq!(
        pass_cli(None, Some(home), Some(&path)).unwrap(),
        Path::new("/home/you/.local/bin/pass-cli")
    );
    assert_eq!(
        pass_cli(Some("~/bin/pass-cli"), Some(home), None).unwrap(),
        Path::new("/home/you/bin/pass-cli")
    );
    assert_eq!(
        pass_cli(Some("/opt/pass-cli"), Some(home), None).unwrap(),
        Path::new("/opt/pass-cli")
    );
    assert!(pass_cli(Some("bin/pass-cli"), Some(home), None).is_err());
    let here = std::ffi::OsString::from("/bin:/usr/bin");
    assert!(
        pass_cli(Some("sh"), Some(home), Some(&here))
            .unwrap()
            .is_absolute()
    );
}

#[test]
fn it_runs_the_program_it_was_started_with_whatever_the_file_names() {
    let file = "[plugins.proton-pass]\npass_cli = '/opt/other'\n";
    let runs = |given: &str| {
        let table = vendetta_plugin_rt::parse_plugin_table::<Settings>(file, "proton-pass");
        let settings = table.unwrap().settings.unwrap();
        let provider = build(settings, &Programs::parse(given).unwrap()).unwrap();
        provider.session.tools.pass_cli
    };
    assert_ne!(runs("{}"), ["/opt/other"]);
    assert_eq!(runs(r#"{"pass_cli":"/opt/own"}"#), ["/opt/own"]);
}
