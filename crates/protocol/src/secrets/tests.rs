//! Tests for secrets protocol wire serialization and validation.

use super::*;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

/// Reads `wire`, checks it writes back the same JSON, and returns it.
fn round_trip<T: Serialize + DeserializeOwned + PartialEq + fmt::Debug>(wire: Value) -> T {
    let value: T = serde_json::from_value(wire.clone()).unwrap();
    assert_eq!(serde_json::to_value(&value).unwrap(), wire);
    let again: T = serde_json::from_value(serde_json::to_value(&value).unwrap()).unwrap();
    assert_eq!(again, value);
    value
}

fn item() -> Value {
    json!({"id": "i1", "vault": {"id": "v1", "name": "Agents"}, "title": "GitHub PAT",
        "kind": "login", "fields": ["password", "username"], "username": "bot",
        "urls": ["https://github.com"]})
}

fn agent() -> Value {
    json!({"kind": "agent", "conversation_key": "vendetta:conversation:v1/claude/abc",
        "title": "Release", "provider": "claude", "project": "vendetta"})
}

#[test]
fn a_value_never_shows_in_debug() {
    let revealed: Revealed = round_trip(json!({"value": "synthetic-secret"}));
    assert_eq!(revealed.value.expose(), "synthetic-secret");
    let save: SaveArgs = round_trip(json!({"vault": "v1", "title": "Token",
        "fields": {"password": "synthetic-secret"}, "reason": "minted for CI"}));
    let answer: ConfigSecretAnswer = round_trip(json!({"value": "synthetic-secret"}));
    let reveal: SecretRevealAnswer = round_trip(json!({
        "values": [{"reference": "pass://Agents/GitHub PAT/password", "value": "synthetic-secret"}],
        "granted": {"by": "grant", "grant": "g1"}}));
    for debug in [
        format!("{revealed:?}"),
        format!("{save:?}"),
        format!("{answer:?}"),
        format!("{reveal:?}"),
    ] {
        assert!(!debug.contains("synthetic-secret"), "{debug}");
        assert!(debug.contains("16 bytes"), "{debug}");
    }
}

#[test]
fn provider_service_shapes_round_trip() {
    round_trip::<ProviderStatus>(json!({"name": "Proton Pass", "state": "ready",
        "account": "owner@example.invalid",
        "vaults": [{"id": "v1", "name": "Agents", "writable": true}]}));
    round_trip::<ProviderStatus>(json!({"name": "Proton Pass", "state": "locked", "vaults": []}));
    round_trip::<SearchArgs>(json!({"query": "github", "vaults": ["v1"], "limit": 20}));
    round_trip::<SearchArgs>(json!({"query": "github", "limit": 20}));
    round_trip::<SearchResult>(json!({"items": [item()]}));
    round_trip::<DescribeArgs>(json!({"reference": "pass://Agents/GitHub PAT"}));
    round_trip::<Described>(json!({"item": item(), "field": "password"}));
    round_trip::<RevealArgs>(json!({"vault": "v1", "item": "i1", "field": "password",
        "reason": "Release: gh release create"}));
    round_trip::<SaveArgs>(
        json!({"vault": "v1", "title": "CI token", "username": "bot",
        "urls": ["https://ci.example.invalid"], "fields": {"password": "x"},
        "note": "scopes: read; expires 2026-12-18", "reason": "save minted token"}),
    );
    round_trip::<Saved>(json!({"item": item()}));
    round_trip::<Saved>(json!({"item": item(), "note_missing": true}));
    assert!(
        serde_json::from_value::<ProviderStatus>(json!({"name": "x", "state": "sleepy"})).is_err()
    );
    assert!(
        serde_json::from_value::<Item>({
            let mut item = item();
            item["note"] = json!("private");
            item
        })
        .is_err(),
        "an item carries no note text"
    );
}

#[test]
fn error_codes_read_from_an_error_text() {
    for code in [
        ErrorCode::Unavailable,
        ErrorCode::Locked,
        ErrorCode::SignedOut,
        ErrorCode::NotFound,
        ErrorCode::Ambiguous,
        ErrorCode::NoField,
        ErrorCode::ReadOnly,
        ErrorCode::TooLarge,
        ErrorCode::Denied,
        ErrorCode::Pending,
        ErrorCode::Expired,
        ErrorCode::Exists,
        ErrorCode::Failed,
    ] {
        assert_eq!(ErrorCode::of(code.as_str()), Some(code));
        assert_eq!(
            ErrorCode::of(&format!("{}: unlock the keyring", code.as_str())),
            Some(code)
        );
        assert_eq!(serde_json::to_value(code).unwrap(), json!(code.as_str()));
    }
    assert_eq!(ErrorCode::of("service_timeout"), None);
}

#[test]
fn worker_method_shapes_round_trip() {
    round_trip::<StatusAnswer>(json!({"yolo": false, "providers": [{"scheme": "pass",
        "plugin": "proton-pass", "agent_vaults": ["v1"],
        "status": {"name": "Proton Pass", "state": "ready",
            "vaults": [{"id": "v1", "name": "Agents", "writable": true}]}}]}));
    round_trip::<SecretSearchArgs>(json!({"query": "github", "scheme": "pass", "limit": 10}));
    round_trip::<SecretSearchAnswer>(
        json!({"items": [{"reference": "pass://Agents/GitHub PAT", "item": item()}]}),
    );
    round_trip::<SecretRequestArgs>(json!({"references": ["pass://Agents/GitHub PAT/password"],
        "reason": "publish the release", "command": ["gh", "release", "create"],
        "wait_ms": 90000}));
    round_trip::<SecretRequestArgs>(
        json!({"references": ["pass://Agents/GitHub PAT"], "request": "r7"}),
    );
    round_trip::<SecretRequestAnswer>(json!({"state": "pending", "request": "r7"}));
    round_trip::<SecretRequestAnswer>(
        json!({"state": "granted", "granted": {"by": "grant", "grant": "g1"}}),
    );
    for by in ["allow", "yolo", "owner", "config"] {
        round_trip::<GrantedBy>(json!({"by": by}));
    }
    round_trip::<SecretRevealArgs>(json!({"references": ["pass://Agents/GitHub PAT"],
        "command": ["gh", "api", "user"]}));
    round_trip::<SecretSaveArgs>(json!({"scheme": "pass", "vault": "Agents",
        "title": "Cloudflare deploy token", "fields": {"password": "x"},
        "note": "zone:read; expires 2027-01-01", "reason": "save the token I minted"}));
    round_trip::<SecretSaveAnswer>(json!({"reference": "pass://Agents/Cloudflare deploy token",
        "item": item(), "granted": {"by": "grant", "grant": "g2"}}));
    round_trip::<SecretSaveAnswer>(json!({"reference": "pass://Agents/Cloudflare deploy token",
        "item": item(), "granted": {"by": "owner"}, "note_missing": true}));
    round_trip::<DecideArgs>(
        json!({"request": "r7", "allow": true, "scope": "project", "minutes": 480}),
    );
    round_trip::<DecideArgs>(json!({"request": "r7", "allow": false}));
    round_trip::<DecideArgs>(
        json!({"request": "r8", "allow": true, "scope": "once", "vault": "v3"}),
    );
    round_trip::<GrantedBy>(json!({"by": "grant", "grant": "g1", "also": ["g2"]}));
    round_trip::<DecideAnswer>(json!({"grant": "g1"}));
    round_trip::<RevokeArgs>(json!({"grant": "g1"}));
    round_trip::<ConfigSecretArgs>(json!({"reference": "pass://Vendetta/Webhook/secret"}));
    round_trip::<SecretsEvent>(
        json!({"changed": ["requests", "grants", "audit", "policy", "providers"]}),
    );
}

#[test]
fn an_approval_card_carries_what_the_owner_decides_on() {
    let request: SecretRequest = round_trip(json!({
        "id": "r7", "access": "read", "at_ms": 1, "expires_ms": 600001,
        "requester": agent(),
        "items": [{"reference": "pass://Agents/GitHub PAT/password", "provider": "Proton Pass",
            "vault": "Agents", "title": "GitHub PAT", "kind": "login", "field": "password"}],
        "reason": "publish the release", "command": "gh release create v1.2",
        "scopes": ["session", "once", "project", "always"]}));
    assert_eq!(request.scopes[0], Scope::Session);
    round_trip::<SecretRequest>(json!({
        "id": "r8", "access": "save", "at_ms": 1, "expires_ms": 600001,
        "requester": agent(),
        "save": {"provider": "Proton Pass", "scheme": "pass",
            "vault": {"id": "v1", "name": "Agents"}, "title": "Cloudflare deploy token",
            "fields": ["password"], "vaults": [{"id": "v1", "name": "Agents"},
            {"id": "v3", "name": "Tokens"}]},
        "scopes": ["once", "session"]}));
    round_trip::<Actor>(json!({"kind": "plugin", "name": "telegram", "path": ["token"]}));
    round_trip::<Actor>(json!({"kind": "owner"}));
    round_trip::<Actor>(
        json!({"kind": "agent", "conversation_key": "k", "sandbox": "web",
        "person": "nora", "project": "web"}),
    );
}

#[test]
fn grants_and_audit_round_trip() {
    round_trip::<GrantsAnswer>(json!({"grants": [
        {"id": "g1", "subject": {"kind": "conversation", "key": "k"}, "access": "read",
            "scope": "session", "request": "r7", "created_ms": 1,
            "items": [{"scheme": "pass", "vault_id": "v1", "vault": "Agents",
                "item_id": "i1", "title": "GitHub PAT", "field": "password"}]},
        {"id": "g2", "subject": {"kind": "project", "name": "vendetta"}, "access": "read",
            "scope": "project", "request": "r8", "created_ms": 1, "expires_ms": 28800001,
            "items": [{"scheme": "pass", "vault_id": "v1", "vault": "Agents",
                "item_id": "i1", "title": "GitHub PAT", "field": "password"}]},
        {"id": "g3", "subject": {"kind": "conversation", "key": "k"}, "access": "save",
            "scope": "session", "request": "r9", "created_ms": 1,
            "items": [{"scheme": "pass", "vault_id": "v1", "vault": "Agents"}]},
    ]}));
    round_trip::<AuditArgs>(json!({"before": 120, "limit": 50}));
    round_trip::<AuditAnswer>(json!({"more": true, "entries": [
        {"seq": 119, "at_ms": 5, "action": "reveal", "actor": agent(),
            "items": [{"scheme": "pass", "vault": "Agents", "title": "GitHub PAT",
                "field": "password"}],
            "granted": {"by": "grant", "grant": "g1"}, "program": "gh",
            "reason": "publish the release", "outcome": "ok"},
        {"seq": 118, "at_ms": 4, "action": "allow", "actor": {"kind": "owner"},
            "items": [{"scheme": "pass", "vault": "Agents", "title": "GitHub PAT"}],
            "scope": "session", "outcome": "ok"},
        {"seq": 117, "at_ms": 3, "action": "reveal", "actor": agent(),
            "items": [{"scheme": "pass", "vault": "Private", "title": "Bank"}],
            "outcome": "secrets_denied"},
    ]}));
    let entry = json!({"seq": 1, "at_ms": 1, "action": "reveal", "actor": agent(),
        "outcome": "ok", "value": "x"});
    assert!(
        serde_json::from_value::<AuditEntry>(entry).is_err(),
        "an audit entry has no value"
    );
}

#[test]
fn policy_reads_from_config_and_the_wire() {
    let policy: Policy = toml::from_str(
        r#"
        yolo = false
        agent_vaults = ["pass://Agents", "pass://Work%2FDev"]
        save_vaults = ["pass://Agents"]

        [[allow]]
        item = "pass://Agents/GitHub PAT"
        projects = ["vendetta"]

        [[allow]]
        item = "pass://Agents/npm/token"
        "#,
    )
    .unwrap();
    assert_eq!(policy.agent_vaults[1].vault.as_deref(), Some("Work/Dev"));
    assert_eq!(policy.allow[1].item.field(), Some("token"));
    assert!(policy.allow[1].projects.is_empty());
    let wire = serde_json::to_value(&policy).unwrap();
    assert_eq!(
        wire["agent_vaults"],
        json!(["pass://Agents", "pass://Work%2FDev"])
    );
    assert_eq!(round_trip::<Policy>(wire), policy);

    let all: Policy = toml::from_str(r#"agent_vaults = ["pass://*"]"#).unwrap();
    assert_eq!(all.agent_vaults[0].vault, None);
    assert_eq!(all.agent_vaults[0].to_string(), "pass://*");
    // A vault named `*` stays that vault when written back.
    let star = VaultSelector::parse("pass://%2A").unwrap();
    assert_eq!(star.vault.as_deref(), Some("*"));
    assert_eq!(star.to_string(), "pass://%2A");
    assert_eq!(VaultSelector::parse(&star.to_string()).unwrap(), star);
    let approvals: Policy = toml::from_str("approvals = { telegram = false }").unwrap();
    assert_eq!(approvals.approvals.get("telegram"), Some(&false));
    assert_eq!(toml::from_str::<Policy>("").unwrap(), Policy::default());
    for text in [
        r#"agent_vaults = ["Agents"]"#,
        r#"agent_vaults = ["pass://"]"#,
        r#"agent_vaults = ["pass://Agents/item"]"#,
        r#"yolo = "yes""#,
        r#"[[allow]]
        item = "pass://Agents/x"
        access = ["read"]"#,
        r#"unknown = 1"#,
    ] {
        assert!(toml::from_str::<Policy>(text).is_err(), "{text}");
    }

    round_trip::<PolicyView>(json!({
        "effective": {"yolo": false, "agent_vaults": ["pass://Agents"]},
        "config": {"yolo": false, "agent_vaults": ["pass://Agents"]},
        "app": {"yolo": false},
        "config_pending": {"hash": "abc", "policy": {"yolo": true},
            "references": [{"plugin": "telegram", "path": ["token"],
                "reference": "pass://Vendetta/Telegram bot", "new": true},
                {"plugin": "ntfy", "path": ["token"],
                "reference": "pass://Vendetta/ntfy", "new": false}]}}));
    round_trip::<PolicySetArgs>(json!({"policy": {"yolo": true,
        "allow": [{"item": "pass://Agents/GitHub PAT", "projects": ["vendetta"]}]}}));
    round_trip::<PolicyConfirmArgs>(json!({"hash": "abc"}));
}
