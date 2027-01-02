//! The provider on a temp folder: encryption at rest, the key's two homes,
//! and `update` and `reveal` refused to anyone but the plugin that saved.

use crate::{
    fault,
    key::Creds,
    provider::Provider,
    vault::{Store, valid_name},
};
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
};
use tempfile::TempDir;
use vendetta_protocol::{
    Caller, CallerKind,
    secrets::{ErrorCode, SecretRef, on_behalf_of},
};

const TOKEN: &str = "pp-fixture-access-token-Vq7Lw3Zd9Ks2";

fn worker(on_behalf: Option<&str>) -> Caller {
    Caller {
        kind: CallerKind::Worker,
        plugin: None,
        on_behalf: on_behalf.map(str::to_owned),
    }
}

fn call(
    provider: &mut Provider,
    method: &str,
    args: Value,
    caller: &Caller,
) -> Result<Value, fault::Fault> {
    provider.handle(method, args, caller, &AtomicBool::new(false))
}

fn provider(dir: &Path) -> Provider {
    Provider::new(dir.join("local-secrets"), Creds(None))
}

fn save(provider: &mut Provider, vault: &str, title: &str, behalf: Option<&str>) -> Value {
    call(
        provider,
        "save",
        json!({"vault": vault, "title": title, "fields": {"access_token": TOKEN, "refresh_token": "r-1"}, "reason": "test"}),
        &worker(behalf),
    )
    .unwrap()
}

fn code(error: fault::Fault) -> ErrorCode {
    error.code
}

#[test]
fn a_saved_item_is_encrypted_at_rest_and_the_files_are_private() {
    let dir = TempDir::new().unwrap();
    let root = dir.path().join("local-secrets");
    // A folder that was there before, open to all, is closed at first use.
    fs::create_dir_all(&root).unwrap();
    fs::set_permissions(&root, fs::Permissions::from_mode(0o755)).unwrap();
    let mut provider = provider(dir.path());
    save(&mut provider, "MCP", "brave", None);
    assert_eq!(fs::metadata(&root).unwrap().mode() & 0o777, 0o700);
    let vault = root.join("vaults/MCP.vault");
    let bytes = fs::read(&vault).unwrap();
    assert_eq!(&bytes[..4], b"VLS1");
    let hay = String::from_utf8_lossy(&bytes);
    for needle in [TOKEN, "access_token", "brave", "refresh_token"] {
        assert!(
            !hay.contains(needle),
            "{needle} is readable in the vault file"
        );
    }
    // Nothing else in the folder holds it either.
    for entry in walk(&root) {
        let text = String::from_utf8_lossy(&fs::read(&entry).unwrap()).into_owned();
        assert!(!text.contains(TOKEN), "{} holds the value", entry.display());
    }
    assert_eq!(fs::metadata(&vault).unwrap().mode() & 0o777, 0o600);
    assert_eq!(
        fs::metadata(root.join("vaults")).unwrap().mode() & 0o777,
        0o700
    );
    assert_eq!(
        fs::metadata(root.join("key.bin")).unwrap().mode() & 0o777,
        0o600
    );
    // It opens again with the same key, in a new process's provider.
    let mut again = Provider::new(root, Creds(None));
    let revealed = call(
        &mut again,
        "describe",
        json!({"reference": "local://MCP/brave/access_token"}),
        &worker(None),
    )
    .unwrap();
    let item = &revealed["item"];
    let value = call(
        &mut again,
        "reveal",
        json!({"vault": item["vault"]["id"], "item": item["id"], "field": "access_token", "reason": "t"}),
        &worker(None),
    )
    .unwrap();
    assert_eq!(value["value"], TOKEN);
}

fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for entry in fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            found.extend(walk(&path));
        } else {
            found.push(path);
        }
    }
    found
}

#[test]
fn a_tampered_or_renamed_vault_does_not_open() {
    let dir = TempDir::new().unwrap();
    let mut provider = provider(dir.path());
    save(&mut provider, "MCP", "brave", None);
    let vaults = dir.path().join("local-secrets/vaults");
    fs::copy(vaults.join("MCP.vault"), vaults.join("Other.vault")).unwrap();
    let error = call(
        &mut provider,
        "describe",
        json!({"reference": "local://Other/brave"}),
        &worker(None),
    )
    .unwrap_err();
    assert_eq!(error, fault::CORRUPT, "a file renamed to another vault");
    let mut bytes = fs::read(vaults.join("MCP.vault")).unwrap();
    let last = bytes.len() - 1;
    bytes[last] ^= 1;
    fs::write(vaults.join("MCP.vault"), bytes).unwrap();
    let error = call(
        &mut provider,
        "describe",
        json!({"reference": "local://MCP/brave"}),
        &worker(None),
    )
    .unwrap_err();
    assert_eq!(error, fault::CORRUPT);
}

#[test]
fn update_is_for_the_plugin_that_saved_the_item_alone() {
    let dir = TempDir::new().unwrap();
    let mut provider = provider(dir.path());
    let saved = save(&mut provider, "MCP", "brave", Some(&on_behalf_of("tools")));
    let (vault, item) = (
        saved["item"]["vault"]["id"].clone(),
        saved["item"]["id"].clone(),
    );
    let update =
        json!({"vault": vault, "item": item, "fields": {"access_token": "new"}, "reason": "renew"});

    // The worker itself, for nobody: refused.
    let error = call(&mut provider, "update", update.clone(), &worker(None)).unwrap_err();
    assert_eq!(code(error), ErrorCode::Denied);
    // Another plugin: refused.
    let error = call(
        &mut provider,
        "update",
        update.clone(),
        &worker(Some(&on_behalf_of("webhooks"))),
    )
    .unwrap_err();
    assert_eq!(code(error), ErrorCode::Denied);
    // A person or host the worker calls for: refused.
    let error = call(
        &mut provider,
        "update",
        update.clone(),
        &worker(Some("host")),
    )
    .unwrap_err();
    assert_eq!(code(error), ErrorCode::Denied);
    // Any caller that is not the worker: refused before anything else.
    for kind in [
        CallerKind::Plugin,
        CallerKind::Owner,
        CallerKind::Master,
        CallerKind::Any,
    ] {
        let caller = Caller {
            kind,
            plugin: Some("tools".into()),
            on_behalf: Some(on_behalf_of("tools")),
        };
        let error = call(&mut provider, "update", update.clone(), &caller).unwrap_err();
        assert_eq!(error, fault::WORKER_ONLY, "{kind:?}");
    }
    // Still the old value.
    let read = |provider: &mut Provider, behalf: Option<&str>| {
        call(
            provider,
            "reveal",
            json!({"vault": vault, "item": item, "field": "access_token", "reason": "t"}),
            &worker(behalf),
        )
    };
    assert_eq!(read(&mut provider, None).unwrap_err(), fault::NOT_OWNER);
    // The plugin itself: renewed, other fields kept, a new field added.
    let own = worker(Some(&on_behalf_of("tools")));
    call(&mut provider, "update", update, &own).unwrap();
    call(
        &mut provider,
        "update",
        json!({"vault": vault, "item": item, "fields": {"expires_at": "9"}, "reason": "r"}),
        &own,
    )
    .unwrap();
    assert_eq!(
        read(&mut provider, Some(&on_behalf_of("tools"))).unwrap()["value"],
        "new"
    );
    let kept = call(
        &mut provider,
        "reveal",
        json!({"vault": vault, "item": item, "field": "refresh_token", "reason": "t"}),
        &own,
    )
    .unwrap();
    assert_eq!(kept["value"], "r-1");
}

#[test]
fn an_item_the_owner_saved_is_never_updated_and_a_plugin_never_reads_it() {
    let dir = TempDir::new().unwrap();
    let mut provider = provider(dir.path());
    let saved = save(&mut provider, "Agents", "GitHub", None);
    let (vault, item) = (
        saved["item"]["vault"]["id"].clone(),
        saved["item"]["id"].clone(),
    );
    let tools = worker(Some(&on_behalf_of("tools")));
    let error = call(
        &mut provider,
        "update",
        json!({"vault": vault, "item": item, "fields": {"access_token": "x"}, "reason": "r"}),
        &tools,
    )
    .unwrap_err();
    assert_eq!(code(error), ErrorCode::Denied);
    let error = call(
        &mut provider,
        "reveal",
        json!({"vault": vault, "item": item, "field": "access_token", "reason": "t"}),
        &tools,
    )
    .unwrap_err();
    assert_eq!(code(error), ErrorCode::Denied);
    // And it does not show in what a plugin searches or describes.
    let found = call(
        &mut provider,
        "search",
        json!({"query": "git", "limit": 10}),
        &tools,
    )
    .unwrap();
    assert_eq!(found["items"], json!([]));
    let error = call(
        &mut provider,
        "describe",
        json!({"reference": "local://Agents/GitHub"}),
        &tools,
    )
    .unwrap_err();
    assert_eq!(code(error), ErrorCode::NotFound);
}

#[test]
fn a_title_saves_once_and_vault_names_are_one_file_name() {
    let dir = TempDir::new().unwrap();
    let mut provider = provider(dir.path());
    save(&mut provider, "MCP", "brave", None);
    let error = call(
        &mut provider,
        "save",
        json!({"vault": "MCP", "title": "brave", "fields": {"t": "1"}, "reason": "r"}),
        &worker(None),
    )
    .unwrap_err();
    assert_eq!(code(error), ErrorCode::Exists);
    for bad in ["", ".hidden", "../x", "a/b", &"x".repeat(65)] {
        assert!(!valid_name(bad), "{bad:?}");
        let error = call(
            &mut provider,
            "save",
            json!({"vault": bad, "title": "t", "fields": {"t": "1"}, "reason": "r"}),
            &worker(None),
        )
        .unwrap_err();
        assert_eq!(error, fault::BAD_NAME);
    }
}

#[test]
fn search_and_status_list_metadata_only() {
    let dir = TempDir::new().unwrap();
    let mut provider = provider(dir.path());
    save(&mut provider, "MCP", "brave", None);
    save(&mut provider, "MCP", "plane", None);
    let found = call(
        &mut provider,
        "search",
        json!({"query": "BRA", "limit": 10}),
        &worker(None),
    )
    .unwrap();
    assert_eq!(found["items"].as_array().unwrap().len(), 1);
    assert!(!found.to_string().contains(TOKEN));
    let status = call(&mut provider, "status", json!({}), &worker(None)).unwrap();
    assert_eq!(status["state"], "ready");
    assert_eq!(status["vaults"][0]["id"], "MCP");
}

/// A stand-in `systemd-creds`: "seals" by base64, `has-tpm2` per `tpm`.
fn fake_creds(dir: &Path, tpm: bool) -> PathBuf {
    let script = dir.join("systemd-creds");
    let tpm = if tpm { 0 } else { 1 };
    fs::write(
        &script,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"$0.calls\"\n[ \"$1 $2\" = \"--user --no-ask-password\" ] || exit 3\nshift 2\ncase \"$1\" in\n has-tpm2) exit {tpm};;\n encrypt) shift; for last; do :; done; base64 > \"$last\";;\n decrypt) shift; file=\"$2\"; base64 -d \"$file\";;\n *) exit 2;;\nesac\n"
        ),
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    script
}

#[test]
fn every_systemd_creds_call_is_the_users_own_and_never_asks_for_a_password() {
    assert_eq!(
        crate::key::seal_args("n", "/p"),
        [
            "--user",
            "--no-ask-password",
            "encrypt",
            "--with-key=host+tpm2",
            "--name=n",
            "-",
            "/p"
        ]
    );
    assert_eq!(
        crate::key::open_args("n", "/p"),
        [
            "--user",
            "--no-ask-password",
            "decrypt",
            "--name=n",
            "/p",
            "-"
        ]
    );
    let dir = TempDir::new().unwrap();
    let tools = TempDir::new().unwrap();
    let script = fake_creds(tools.path(), true);
    let mut sealed = Provider::new(dir.path().join("s"), Creds(Some(script.clone())));
    save(&mut sealed, "MCP", "brave", None);
    let calls = fs::read_to_string(format!("{}.calls", script.display())).unwrap();
    assert!(!calls.is_empty());
    for call in calls.lines() {
        assert!(call.starts_with("--user --no-ask-password "), "{call}");
    }
    assert!(calls.contains("encrypt --with-key=host+tpm2 "), "{calls}");
}

#[test]
#[cfg_attr(not(target_os = "linux"), ignore = "systemd-creds is Linux only")]
fn the_key_is_sealed_by_systemd_creds_where_there_is_a_tpm_else_a_file() {
    let dir = TempDir::new().unwrap();
    let tools = TempDir::new().unwrap();
    let root = dir.path().join("sealed");
    let mut sealed = Provider::new(root.clone(), Creds(Some(fake_creds(tools.path(), true))));
    save(&mut sealed, "MCP", "brave", None);
    assert_eq!(
        fs::metadata(root.join("key.cred")).unwrap().mode() & 0o777,
        0o600,
        "the sealed key is private whatever mode the tool wrote"
    );
    assert!(
        !root.join("key.bin").exists(),
        "no plain key beside the sealed one"
    );
    let status = call(&mut sealed, "status", json!({}), &worker(None)).unwrap();
    assert_eq!(status["account"], "systemd-creds");
    // The next start opens it through the tool again.
    let mut again = Provider::new(root.clone(), Creds(Some(fake_creds(tools.path(), true))));
    assert!(
        call(
            &mut again,
            "describe",
            json!({"reference": "local://MCP/brave/access_token"}),
            &worker(None)
        )
        .is_ok()
    );
    // Without the tool the key is locked: no new key, no lost vault.
    let mut gone = Provider::new(root.clone(), Creds(None));
    let status = call(&mut gone, "status", json!({}), &worker(None)).unwrap();
    assert_eq!(status["state"], "locked");
    assert!(!root.join("key.bin").exists());

    let plain_root = dir.path().join("plain");
    let mut plain = Provider::new(
        plain_root.clone(),
        Creds(Some(fake_creds(tools.path(), false))),
    );
    save(&mut plain, "MCP", "brave", None);
    assert!(plain_root.join("key.bin").exists());
    assert!(!plain_root.join("key.cred").exists());
}

#[test]
fn a_seal_that_does_not_open_is_removed_and_the_key_falls_back_to_a_file() {
    let dir = TempDir::new().unwrap();
    let tools = TempDir::new().unwrap();
    let script = tools.path().join("systemd-creds");
    fs::write(
        &script,
        "#!/bin/sh\nshift 2\ncase \"$1\" in\n has-tpm2) exit 0;;\n encrypt) shift; for last; do :; done; base64 > \"$last\";;\n *) exit 1;;\nesac\n",
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    let root = dir.path().join("broken");
    fs::create_dir_all(&root).unwrap();
    crate::key::open(&root, &Creds(Some(script))).unwrap();
    assert!(!root.join("key.cred").exists(), "the bad seal is gone");
    assert!(root.join("key.bin").exists());
    assert!(
        fs::read_dir(&root)
            .unwrap()
            .flatten()
            .all(|entry| !entry.file_name().to_string_lossy().ends_with(".tmp"))
    );
}

#[test]
fn a_store_reports_the_vaults_it_holds() {
    let dir = TempDir::new().unwrap();
    let key = crate::key::open(dir.path(), &Creds(None)).unwrap();
    let store = Store::new(dir.path().join("v"), key).unwrap();
    assert!(store.names().is_empty());
    assert!(store.read("none").unwrap().is_none());
}

#[test]
fn settings_schema_is_current() {
    vendetta_protocol::plugin_settings::check_settings_schema::<crate::Settings>("local-secrets");
}

#[test]
fn a_field_is_checked_at_reveal_not_at_describe() {
    let dir = TempDir::new().unwrap();
    let mut provider = provider(dir.path());
    let saved = save(&mut provider, "MCP", "brave", None);
    // An item with no `password` still describes, so a plugin can update it by reference.
    let described = call(
        &mut provider,
        "describe",
        json!({"reference": "local://MCP/brave"}),
        &worker(None),
    )
    .unwrap();
    assert_eq!(described["field"], "password");
    let error = call(
        &mut provider,
        "reveal",
        json!({"vault": saved["item"]["vault"]["id"], "item": saved["item"]["id"], "field": "password", "reason": "t"}),
        &worker(None),
    )
    .unwrap_err();
    assert_eq!(error, fault::NO_FIELD);
}

#[test]
fn an_item_with_an_owner_is_invisible_to_every_call_but_its_plugin() {
    let dir = TempDir::new().unwrap();
    let mut provider = provider(dir.path());
    let saved = save(&mut provider, "MCP", "brave", Some(&on_behalf_of("tools")));
    let (vault, item) = (
        saved["item"]["vault"]["id"].clone(),
        saved["item"]["id"].clone(),
    );
    save(&mut provider, "MCP", "plain", None);
    let tools = on_behalf_of("tools");
    let titles = |provider: &mut Provider, behalf: Option<&str>| -> Vec<String> {
        call(
            provider,
            "search",
            json!({"query": "", "limit": 50}),
            &worker(behalf),
        )
        .unwrap()["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["title"].as_str().unwrap().to_owned())
            .collect()
    };
    // A call for nobody sees the unowned item alone; another plugin sees none of the tools
    // plugin's, and either is refused its value. A host's call is refused outright
    // (`a_call_on_behalf_of_anyone_but_a_plugin_is_refused`).
    for behalf in [None, Some("webhooks")] {
        let who = match behalf {
            Some("webhooks") => Some(on_behalf_of("webhooks")),
            other => other.map(str::to_owned),
        };
        let seen = titles(&mut provider, who.as_deref());
        assert!(
            !seen.iter().any(|title| title == "brave"),
            "{behalf:?}: {seen:?}"
        );
        let described = call(
            &mut provider,
            "describe",
            json!({"reference": "local://MCP/brave"}),
            &worker(who.as_deref()),
        )
        .unwrap_err();
        assert_eq!(described, fault::NOT_FOUND, "{behalf:?}");
        let revealed = call(
            &mut provider,
            "reveal",
            json!({"vault": vault, "item": item, "field": "access_token", "reason": "t"}),
            &worker(who.as_deref()),
        )
        .unwrap_err();
        assert_eq!(revealed, fault::NOT_OWNER, "{behalf:?}");
    }
    // Its own plugin sees both, and reads the value.
    assert_eq!(titles(&mut provider, Some(&tools)), ["brave"]);
    assert_eq!(titles(&mut provider, None), ["plain"]);
    let own = call(
        &mut provider,
        "reveal",
        json!({"vault": vault, "item": item, "field": "access_token", "reason": "t"}),
        &worker(Some(&tools)),
    )
    .unwrap();
    assert_eq!(own["value"], TOKEN);
}

#[test]
#[cfg_attr(not(target_os = "linux"), ignore = "systemd-creds is Linux only")]
fn a_value_or_a_vault_over_its_cap_is_refused_and_the_first_status_names_the_key() {
    let dir = TempDir::new().unwrap();
    let tools = TempDir::new().unwrap();
    let mut sealed = Provider::new(
        dir.path().join("sealed"),
        Creds(Some(fake_creds(tools.path(), true))),
    );
    // The very first status names where the key is, as it was just made.
    let status = call(&mut sealed, "status", json!({}), &worker(None)).unwrap();
    assert_eq!(status["account"], "systemd-creds");
    let big = "x".repeat(vendetta_protocol::secrets::MAX_VALUE + 1);
    let refused = call(
        &mut sealed,
        "save",
        json!({"vault": "MCP", "title": "big", "fields": {"v": big}, "reason": "test"}),
        &worker(Some(&on_behalf_of("tools"))),
    )
    .unwrap_err();
    assert_eq!(code(refused), ErrorCode::TooLarge);
    // A vault past its cap is refused when written, so it never stops reading.
    std::fs::create_dir_all(dir.path().join("plain")).unwrap();
    let key = crate::key::open(&dir.path().join("plain"), &Creds(None)).unwrap();
    let store = Store::new(dir.path().join("plain/v"), key).unwrap();
    let chunk = "y".repeat(vendetta_protocol::secrets::MAX_VALUE);
    let items = (0..600)
        .map(|index| crate::vault::Item {
            id: format!("i{index}"),
            title: format!("t{index}"),
            owner: None,
            fields: [("f".to_owned(), chunk.clone())].into(),
            username: None,
            urls: Vec::new(),
            created_ms: 0,
            updated_ms: 0,
        })
        .collect();
    let refused = store
        .write("big", &crate::vault::Vault { items })
        .unwrap_err();
    assert_eq!(code(refused), ErrorCode::TooLarge);
}

#[test]
fn a_grandchild_that_keeps_the_pipe_open_does_not_hold_the_key_up() {
    let dir = TempDir::new().unwrap();
    let tools = TempDir::new().unwrap();
    let script = tools.path().join("systemd-creds");
    // Answers at once, leaving a child that holds its stdout for seconds.
    fs::write(
        &script,
        "#!/bin/sh\nsleep 3 &\nshift 2\ncase \"$1\" in\n has-tpm2) exit 1;;\n *) exit 2;;\nesac\n",
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    let root = dir.path().join("held");
    fs::create_dir_all(&root).unwrap();
    let started = std::time::Instant::now();
    crate::key::open(&root, &Creds(Some(script))).unwrap();
    assert!(
        started.elapsed() < std::time::Duration::from_millis(1800),
        "{:?}",
        started.elapsed()
    );
    assert!(root.join("key.bin").exists());
}

#[test]
fn a_key_made_meanwhile_by_another_is_the_key() {
    let dir = TempDir::new().unwrap();
    let first = crate::key::open(dir.path(), &Creds(None)).unwrap();
    let again = crate::key::open(dir.path(), &Creds(None)).unwrap();
    assert_eq!(*first, *again);
}

#[test]
fn a_debug_print_of_a_vault_shows_no_value() {
    let item = crate::vault::Item {
        id: "i1".into(),
        title: "brave".into(),
        fields: [("access_token".to_owned(), TOKEN.to_owned())].into(),
        ..Default::default()
    };
    let shown = format!("{:?}", crate::vault::Vault { items: vec![item] });
    assert!(shown.contains("access_token") && shown.contains("brave"));
    assert!(!shown.contains(TOKEN), "{shown}");
}

#[test]
fn a_call_on_behalf_of_anyone_but_a_plugin_is_refused() {
    let dir = TempDir::new().unwrap();
    let mut provider = provider(dir.path());
    save(&mut provider, "MCP", "brave", None);
    for who in ["admin", "host", "alice@example", ""] {
        let refused = call(
            &mut provider,
            "search",
            json!({"query": "brave"}),
            &worker(Some(who)),
        )
        .unwrap_err();
        assert_eq!(code(refused), ErrorCode::Denied, "{who}");
    }
}

#[test]
#[cfg_attr(not(target_os = "linux"), ignore = "systemd-creds is Linux only")]
fn a_seal_that_fails_while_another_start_sealed_the_key_uses_that_key_and_leaves_no_file() {
    let dir = TempDir::new().unwrap();
    let tools = TempDir::new().unwrap();
    let root = dir.path().join("race");
    fs::create_dir_all(&root).unwrap();
    // This start's seal fails after another start linked its credential in.
    let script = tools.path().join("systemd-creds");
    fs::write(
        &script,
        format!(
            "#!/bin/sh\nshift 2\ncase \"$1\" in\n has-tpm2) exit 0;;\n encrypt) printf '%s' '{}' | base64 > '{}'; exit 1;;\n decrypt) base64 -d \"$3\";;\n *) exit 1;;\nesac\n",
            "k".repeat(32),
            root.join("key.cred").display()
        ),
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    let key = crate::key::open(&root, &Creds(Some(script))).unwrap();
    assert_eq!(key.as_slice(), "k".repeat(32).as_bytes());
    assert!(!root.join("key.bin").exists());
}

#[test]
fn it_runs_the_program_it_was_started_with_whatever_the_file_names() {
    let file = "[plugins.local-secrets]\nsystemd_creds = '/opt/other'\n";
    let table = vendetta_plugin_rt::parse_plugin_table::<crate::Settings>(file, "local-secrets");
    let settings = table.unwrap().settings.unwrap();
    for (given, runs) in [
        ("{}", "systemd-creds"),
        (r#"{"systemd_creds":"/opt/own"}"#, "/opt/own"),
    ] {
        let programs = crate::Programs::parse(given).unwrap();
        assert_eq!(
            crate::creds(&settings, &programs).0,
            Some(PathBuf::from(runs))
        );
    }
}

#[test]
fn a_store_is_read_with_no_plugin_and_a_read_makes_none() {
    let dir = TempDir::new().unwrap();
    let store = dir.path().join("local-secrets");
    let reference = SecretRef::parse("local://MCP/push/access_token").unwrap();
    let missing = vendetta_local_secrets::read(&store, &reference).unwrap_err();
    assert_eq!(code(missing), ErrorCode::NotFound);
    assert!(!store.exists());
    save(&mut provider(dir.path()), "MCP", "push", None);
    let value = vendetta_local_secrets::read(&store, &reference).unwrap();
    assert_eq!(value.expose(), TOKEN);
}
