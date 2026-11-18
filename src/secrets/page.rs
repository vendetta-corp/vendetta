//! The Secrets settings page (docs/dev/plugin-ui-secrets.md): what the worker
//! publishes as plugin `vendetta` in the `settings` slot, built from the
//! `secret_*` answers, and its actions, each run as the caller's own
//! `secret_*` calls. Nothing here holds a value: the answers it reads carry
//! names, states, and times only.

use anyhow::{Context, Result, bail, ensure};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, ops::Not};
use vendetta_protocol::secrets::{
    Access, Actor, AllowEntry, AuditAction, AuditAnswer, AuditEntry, Grant, GrantItem, GrantedBy,
    PendingConfig, Policy, PolicyView, ProviderState, ProviderSummary, SECRET_POLICY,
    SECRET_POLICY_CONFIRM, SECRET_POLICY_SET, SECRET_REVOKE, SECRET_STATUS, Scope, StatusAnswer,
    Subject, Vault, VaultSelector, valid_scheme,
};

/// The page and the `settings` contribution opening it.
pub(crate) const PAGE: &str = "secrets";
/// The apps' policy field listing chat plugins whose approval cards are off;
/// off there or in the plugin's config table (`secret_approvals = false`) wins.
pub(crate) const APPROVALS_OFF: &str = "approvals_off";
/// Activity rows at most; `vendetta secret audit` lists the rest.
pub(crate) const ACTIVITY: usize = 100;
/// A node key's readable part at most; a longer one is hashed.
const KEY_TEXT: usize = 120;
/// Untrusted text (agents' titles and reasons) at most, in characters.
const LINE: usize = 200;
/// A name in an ask's title at most: the worker takes titles of 120.
const ASK_NAME: usize = 100;

/// A chat plugin that shows approval cards (Telegram, Discord), running.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ChatApprovals {
    /// The plugin's name, such as `telegram`.
    pub plugin: String,
    /// As the owner knows it, such as "Telegram".
    pub title: String,
    /// Its config table's `secret_approvals` (on unless set false).
    pub config: bool,
    /// The apps' part: not in [`APPROVALS_OFF`].
    pub app: bool,
}

/// What the page is built from: the worker's own `secret_*` answers, the
/// chat plugins that approve, agents' titles for grants, and now.
pub(crate) struct Input<'a> {
    pub status: &'a StatusAnswer,
    pub policy: &'a PolicyView,
    pub grants: &'a [Grant],
    pub audit: &'a AuditAnswer,
    pub approvals: &'a [ChatApprovals],
    /// Agents' titles by conversation key.
    pub titles: &'a BTreeMap<String, String>,
    pub now_ms: u64,
}

/// The worker's `settings` contribution and its page, for `publish_worker`.
pub(crate) fn ui(input: &Input) -> (Value, (String, Value)) {
    (contribution(input), (PAGE.to_owned(), page(input)))
}

/// `secrets` in `settings`: a badge while a config change waits for the owner.
pub(crate) fn contribution(input: &Input) -> Value {
    let mut contribution = json!({"id": PAGE, "slot": "settings", "label": "Secrets",
        "icon": {"symbol": "key"}, "order": 10, "on": {"page": PAGE}});
    if input.policy.config_pending.is_some() {
        contribution["badge"] = json!(1);
    }
    contribution
}

/// The page: `{title, root, nodes}`.
pub(crate) fn page(input: &Input) -> Value {
    let mut page = Builder::default();
    let mut top = vec!["head".to_owned()];
    page.add("head", header(input));
    if let Some(pending) = &input.policy.config_pending {
        top.push(confirm(&mut page, &input.policy.config, pending));
    }
    top.push(providers(&mut page, input.status));
    top.extend(vaults(&mut page, input));
    top.extend(saves(&mut page, input));
    top.push(free(&mut page, input.policy));
    top.extend(grants(&mut page, input));
    top.extend(approvals(&mut page, input.approvals));
    top.push(activity(&mut page, input.audit));
    page.add(
        "top",
        json!({"kind": "stack", "axis": "column", "children": top}),
    );
    json!({"title": "Secrets", "root": "top", "nodes": page.nodes})
}

#[derive(Default)]
struct Builder {
    nodes: Map<String, Value>,
}

impl Builder {
    fn add(&mut self, key: &str, node: Value) -> String {
        self.nodes.insert(key.to_owned(), node);
        key.to_owned()
    }

    fn section(&mut self, key: &str, title: &str, children: Vec<String>) -> String {
        self.add(
            key,
            json!({"kind": "section", "title": title, "children": children}),
        )
    }
}

fn header(input: &Input) -> Value {
    let subtitle = if input.policy.config_pending.is_some() {
        "Config changes wait for you".to_owned()
    } else {
        let mut parts = Vec::new();
        if input.status.providers.is_empty() {
            parts.push("No password manager running".to_owned());
        }
        for provider in &input.status.providers {
            let (state, _) = state_word(provider.status.state);
            parts.push(format!(
                "{} {}",
                line(&provider.status.name),
                state.to_lowercase()
            ));
        }
        if input.policy.effective.yolo {
            parts.push("YOLO on".into());
        }
        let grants = live(input.grants, input.now_ms).count();
        if grants > 0 {
            parts.push(format!(
                "{grants} grant{}",
                if grants == 1 { "" } else { "s" }
            ));
        }
        parts.join(" · ")
    };
    json!({"kind": "header", "title": "Secrets", "subtitle": subtitle})
}

/// What config loosened or names anew, each a row, and Confirm.
fn confirm(page: &mut Builder, confirmed: &Policy, pending: &PendingConfig) -> String {
    let mut children = vec![page.add(
        "confirm:note",
        json!({"kind": "text", "style": "caption",
            "text": "config.toml changed what agents and plugins may read. It applies once you confirm."}),
    )];
    let mut rows: Vec<(String, String)> = Vec::new();
    if pending.policy.yolo && !confirmed.yolo {
        rows.push((
            "YOLO on".into(),
            "Agents get every secret they ask for in the vaults they see".into(),
        ));
    }
    for vault in pending
        .policy
        .agent_vaults
        .iter()
        .filter(|vault| !confirmed.agent_vaults.contains(vault))
    {
        let detail = if vault.vault.is_none() {
            "Agents see every vault"
        } else {
            "Agents see this vault"
        };
        rows.push((vault.to_string(), detail.into()));
    }
    for vault in pending
        .policy
        .save_vaults
        .iter()
        .filter(|vault| !confirmed.save_vaults.contains(vault))
    {
        rows.push((vault.to_string(), "Agents save here without asking".into()));
    }
    for entry in pending
        .policy
        .allow
        .iter()
        .filter(|entry| !confirmed.allow.contains(entry))
    {
        rows.push((
            line(entry.item.item()),
            format!(
                "{} · read without asking · {}",
                entry.item,
                projects(&entry.projects)
            ),
        ));
    }
    for reference in pending.references.iter().filter(|reference| reference.new) {
        rows.push((
            format!(
                "{} · {}",
                line(&reference.plugin),
                line(&reference.path.join("."))
            ),
            format!("Reads {}", reference.reference),
        ));
    }
    for (index, (title, detail)) in rows.into_iter().enumerate() {
        children.push(page.add(
            &format!("confirm:{index}"),
            json!({"kind": "toggle_row", "title": title, "detail": detail}),
        ));
    }
    let on = json!({"action": "confirm", "args": {"hash": pending.hash}});
    children.push(page.add(
        "confirm:button",
        json!({"kind": "button", "label": "Confirm", "style": "primary", "on": on,
            "ask": {"title": "Use this config?",
                "text": "Agents and plugins get what config.toml names now.",
                "choices": [{"label": "Confirm", "style": "primary", "on": on}]}}),
    ));
    page.section("confirm", "Waiting for you", children)
}

fn state_word(state: ProviderState) -> (&'static str, &'static str) {
    match state {
        ProviderState::Ready => ("Ready", "ok"),
        ProviderState::Locked => ("Locked", "ask"),
        ProviderState::SignedOut => ("Signed out", "ask"),
        ProviderState::Error => ("Error", "alarm"),
    }
}

fn providers(page: &mut Builder, status: &StatusAnswer) -> String {
    let mut children = Vec::new();
    for provider in &status.providers {
        let (state, tone) = state_word(provider.status.state);
        let detail = match &provider.status.account {
            Some(account) => format!("{} · {}://", line(account), provider.scheme),
            None => format!("{}://", provider.scheme),
        };
        children.push(page.add(
            &key("provider", &[&provider.scheme]),
            json!({"kind": "toggle_row", "title": line(&provider.status.name),
                "detail": detail, "status": state, "tone": tone}),
        ));
    }
    if children.is_empty() {
        children.push(page.add(
            "providers:empty",
            json!({"kind": "empty", "title": "No password manager",
                "text": "Turn on a provider plugin, such as proton-pass, in config.toml."}),
        ));
    }
    page.section("providers", "Password managers", children)
}

/// Whether a selector names this vault: by id, by name, or `SCHEME://*`.
fn names(selector: &VaultSelector, scheme: &str, vault: &Vault) -> bool {
    selector.scheme == scheme
        && selector
            .vault
            .as_ref()
            .is_none_or(|name| *name == vault.id || *name == vault.name)
}

fn held(selectors: &[VaultSelector], scheme: &str, vault: &Vault) -> bool {
    selectors
        .iter()
        .any(|selector| names(selector, scheme, vault))
}

/// A vault's detail: its provider and whether its session writes there.
fn vault_detail(provider: &ProviderSummary, vault: &Vault) -> String {
    let name = line(&provider.status.name);
    if vault.writable {
        name
    } else {
        format!("{name} · read only")
    }
}

/// A switch for a vault, locked while config holds it.
fn vault_switch(
    action: &str,
    provider: &ProviderSummary,
    vault: &Vault,
    value: bool,
    in_config: bool,
) -> Value {
    let mut row = json!({"kind": "toggle_row", "title": line(&vault.name),
        "detail": vault_detail(provider, vault), "value": value,
        "on": {"action": action, "args": {"scheme": provider.scheme, "vault": vault.id,
            "name": vault.name, "on": !value}}});
    if in_config {
        row["locked"] = json!(true);
        row["status"] = json!("in config");
    }
    row
}

fn vaults(page: &mut Builder, input: &Input) -> Option<String> {
    let mut children = Vec::new();
    for provider in &input.status.providers {
        for vault in &provider.status.vaults {
            let value = provider.agent_vaults.contains(&vault.id);
            let in_config = held(&input.policy.config.agent_vaults, &provider.scheme, vault);
            children.push(page.add(
                &key("vault", &[&provider.scheme, &vault.id]),
                vault_switch("agents_see", provider, vault, value, in_config),
            ));
        }
    }
    (!children.is_empty()).then(|| page.section("vaults", "Vaults agents see", children))
}

fn saves(page: &mut Builder, input: &Input) -> Option<String> {
    let mut children = Vec::new();
    let policy = input.policy;
    for provider in &input.status.providers {
        for vault in &provider.status.vaults {
            if !vault.writable || !provider.agent_vaults.contains(&vault.id) {
                continue;
            }
            let value = held(&policy.effective.save_vaults, &provider.scheme, vault);
            let in_config = held(&policy.config.save_vaults, &provider.scheme, vault);
            children.push(page.add(
                &key("save", &[&provider.scheme, &vault.id]),
                vault_switch("save_vault", provider, vault, value, in_config),
            ));
        }
    }
    (!children.is_empty()).then(|| page.section("saves", "Saves without asking", children))
}

fn projects(projects: &[String]) -> String {
    if projects.is_empty() {
        "every project".into()
    } else {
        projects
            .iter()
            .map(|project| line(project))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

/// YOLO, then each allow entry: config's marked, the apps' with Remove.
fn free(page: &mut Builder, policy: &PolicyView) -> String {
    let value = policy.effective.yolo;
    let on = json!({"action": "yolo", "args": {"on": !value}});
    let mut yolo = json!({"kind": "toggle_row", "title": "YOLO",
        "detail": "Every read and save agents ask for in the vaults they see, without asking you. Still audited.",
        "value": value, "on": on});
    if !value {
        yolo["ask"] = json!({"title": "Turn on YOLO?",
            "text": "Agents get every secret they ask for, and save without asking, in the vaults they see.",
            "note": "Each one is still in Activity. Values still reach only the commands agents run.",
            "choices": [{"label": "Turn on YOLO", "style": "destructive", "on": on}]});
    }
    if policy.config.yolo {
        yolo["locked"] = json!(true);
        yolo["status"] = json!("in config");
    }
    let mut children = vec![page.add("yolo", yolo)];
    for (origin, entries) in [("config", &policy.config.allow), ("app", &policy.app.allow)] {
        for entry in entries {
            let mut row = json!({"kind": "toggle_row", "title": line(entry.item.item()),
                "detail": format!("{} · {}", entry.item, projects(&entry.projects))});
            if origin == "config" {
                row["status"] = json!("in config");
            } else {
                let on = json!({"action": "allow_remove",
                    "args": {"item": entry.item, "projects": entry.projects}});
                row["actions"] = json!([{"label": "Remove", "on": on,
                    "aria": format!("Remove {}", line(entry.item.item())),
                    "ask": {"title": format!("Remove {}?", cut(&line(entry.item.item()), ASK_NAME)),
                        "text": "Agents ask you again before reading it.",
                        "choices": [{"label": "Remove", "style": "destructive", "on": on}]}}]);
            }
            children.push(page.add(&allow_key(origin, entry), row));
        }
    }
    page.section("free", "Without asking", children)
}

fn allow_key(origin: &str, entry: &AllowEntry) -> String {
    format!(
        "allow:{origin}:{}",
        digest(&format!("{}\n{}", entry.item, entry.projects.join("\n")))
    )
}

/// Grants still in force.
fn live(grants: &[Grant], now_ms: u64) -> impl Iterator<Item = &Grant> {
    grants
        .iter()
        .filter(move |grant| grant.expires_ms.is_none_or(|expires| expires > now_ms))
}

fn grant_items(grant: &Grant) -> String {
    if grant.access == Access::Save {
        let vaults: Vec<String> = grant.items.iter().map(|item| line(&item.vault)).collect();
        return format!("Saves to {}", vaults.join(", "));
    }
    let item = |item: &GrantItem| {
        let title = item
            .title
            .as_deref()
            .or(item.item_id.as_deref())
            .unwrap_or(&item.vault);
        match &item.field {
            Some(field) => format!("{} · {}", line(title), line(field)),
            None => line(title),
        }
    };
    list(grant.items.iter().map(item).collect())
}

fn scope_word(scope: Scope) -> &'static str {
    match scope {
        Scope::Once => "once",
        Scope::Session => "this session",
        Scope::Project => "project",
        Scope::Always => "always",
    }
}

fn grant_who(grant: &Grant, titles: &BTreeMap<String, String>) -> String {
    match &grant.subject {
        Subject::Conversation { key } => format!(
            "{} · {}",
            titles
                .get(key)
                .map(|title| line(title))
                .unwrap_or_else(|| "An agent".into()),
            scope_word(grant.scope)
        ),
        Subject::Project { name, person } => match person {
            Some(person) => format!("{}'s {} · project", line(person), line(name)),
            None => format!("{} · project", line(name)),
        },
    }
}

/// How long a grant has left, in whole minutes, hours, or days.
fn left(grant: &Grant, now_ms: u64) -> String {
    if grant.scope == Scope::Once {
        return "this call".into();
    }
    let Some(expires) = grant.expires_ms else {
        return "until revoked".into();
    };
    let minutes = expires.saturating_sub(now_ms).div_ceil(60_000);
    match minutes {
        0..60 => format!("{minutes} min left"),
        60..2880 => format!("{} h left", minutes / 60),
        _ => format!("{} d left", minutes / 1440),
    }
}

fn grants(page: &mut Builder, input: &Input) -> Option<String> {
    let mut grants: Vec<&Grant> = live(input.grants, input.now_ms).collect();
    grants.sort_by(|a, b| b.created_ms.cmp(&a.created_ms).then(a.id.cmp(&b.id)));
    let mut children = Vec::new();
    for grant in grants {
        let what = grant_items(grant);
        let who = grant_who(grant, input.titles);
        let on = json!({"action": "revoke", "args": {"grant": grant.id}});
        children.push(page.add(
            &key("grant", &[&grant.id]),
            json!({"kind": "toggle_row", "title": what, "detail": who,
                "status": left(grant, input.now_ms),
                "actions": [{"label": "Revoke", "on": on, "aria": format!("Revoke {what}"),
                    "ask": {"title": format!("Revoke {}?", cut(&what, ASK_NAME)),
                        "text": "It asks you again before using it.",
                        "choices": [{"label": "Revoke", "style": "destructive", "on": on}]}}]}),
        ));
    }
    (!children.is_empty()).then(|| page.section("grants", "Grants", children))
}

fn approvals(page: &mut Builder, chats: &[ChatApprovals]) -> Option<String> {
    let mut children = Vec::new();
    for chat in chats {
        let value = chat.config && chat.app;
        let mut row = json!({"kind": "toggle_row", "title": line(&chat.title),
            "detail": "Approval cards in its chats", "value": value,
            "on": {"action": "approvals", "args": {"plugin": chat.plugin, "on": !value}}});
        if !chat.config {
            row["locked"] = json!(true);
            row["status"] = json!("in config");
        }
        children.push(page.add(&key("approval", &[&chat.plugin]), row));
    }
    (!children.is_empty()).then(|| page.section("approvals", "Approve from", children))
}

fn capitalized(word: &str) -> String {
    let mut chars = word.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

/// Who acted, as a row's title starts, and the plugin a decision came through.
fn actor(actor: &Actor) -> (String, Option<String>) {
    match actor {
        Actor::Agent(agent) => (
            agent
                .title
                .as_deref()
                .map(line)
                .unwrap_or_else(|| "An agent".into()),
            None,
        ),
        // A config read: the plugin itself.
        Actor::Plugin { name, path } if !path.is_empty() => (line(name), None),
        // An approving plugin acts for the owner.
        Actor::Plugin { name, .. } => ("You".into(), Some(capitalized(&line(name)))),
        Actor::Owner => ("You".into(), None),
    }
}

fn audit_title(entry: &AuditEntry) -> String {
    let (who, _) = actor(&entry.actor);
    let items = list(entry.items.iter().map(|item| line(&item.title)).collect());
    let items = if items.is_empty() {
        "a secret".to_owned()
    } else {
        items
    };
    match entry.action {
        AuditAction::Reveal => format!("{who} read {items}"),
        AuditAction::Save => format!("{who} saved {items}"),
        AuditAction::Request => format!("{who} asked for {items}"),
        AuditAction::Allow => format!("{who} allowed {items}"),
        AuditAction::Deny => format!("{who} denied {items}"),
        AuditAction::Expire => format!("{who}'s request for {items} expired"),
        AuditAction::Revoke => format!("{who} revoked {items}"),
        AuditAction::Policy => format!("{who} changed what agents may use"),
    }
}

fn granted_word(granted: &GrantedBy, scope: Option<Scope>) -> &'static str {
    match granted {
        GrantedBy::Grant { .. } => scope.map_or("grant", scope_word),
        GrantedBy::Allow => "allowed",
        GrantedBy::Yolo => "YOLO",
        GrantedBy::Owner => "you",
        GrantedBy::Config => "config",
    }
}

fn outcome_word(outcome: &str) -> String {
    let words = match outcome {
        "secrets_denied" => "denied",
        "secrets_expired" => "expired",
        "secrets_pending" => "pending",
        "secrets_locked" => "locked",
        "secrets_signed_out" => "signed out",
        "secrets_not_found" => "not found",
        "secrets_ambiguous" => "ambiguous",
        "secrets_no_field" => "no such field",
        "secrets_read_only" => "read only",
        "secrets_too_large" => "too large",
        "secrets_unavailable" => "unavailable",
        "secrets_failed" => "failed",
        other => return line(other),
    };
    words.into()
}

fn activity_row(entry: &AuditEntry) -> Value {
    let mut spans = Vec::new();
    let (_, through) = actor(&entry.actor);
    if let Some(plugin) = through {
        spans.push(json!({"text": plugin}));
    }
    if let Actor::Plugin { path, .. } = &entry.actor
        && !path.is_empty()
    {
        spans.push(json!({"text": line(&path.join(".")), "mono": true}));
    }
    match (&entry.granted, entry.scope) {
        (Some(granted), scope) => spans.push(json!({"text": granted_word(granted, scope)})),
        (None, Some(scope)) => spans.push(json!({"text": scope_word(scope)})),
        (None, None) => {}
    }
    if let Some(program) = &entry.program {
        spans.push(json!({"text": line(program), "mono": true}));
    }
    if let Some(reason) = &entry.reason {
        spans.push(json!({"text": format!("“{}”", line(reason)), "faint": true}));
    }
    let failed = entry.outcome != "ok" && entry.outcome != "pending";
    if failed {
        spans.push(json!({"text": outcome_word(&entry.outcome), "tone": "alarm"}));
    }
    spans.push(json!({"time": entry.at_ms, "style": "age"}));
    let mut row = json!({"kind": "row", "title": audit_title(entry), "spans": spans});
    if failed || entry.action == AuditAction::Deny {
        row["tone"] = json!("alarm");
    }
    if let Actor::Agent(agent) = &entry.actor
        && let Some(project) = &agent.project
    {
        row["project"] = json!({"name": project});
        if let Some(person) = &agent.person {
            row["project"]["person"] = json!(person);
        }
    }
    row
}

fn activity(page: &mut Builder, audit: &AuditAnswer) -> String {
    let rows: Vec<String> = audit
        .entries
        .iter()
        .take(ACTIVITY)
        .map(|entry| page.add(&format!("audit:{}", entry.seq), activity_row(entry)))
        .collect();
    let mut children = vec![page.add(
        "activity:list",
        json!({"kind": "list", "empty": "Nothing yet", "children": rows}),
    )];
    if audit.more || audit.entries.len() > ACTIVITY {
        children.push(page.add(
            "activity:more",
            json!({"kind": "text", "style": "caption",
                "text": "Older entries: vendetta secret audit"}),
        ));
    }
    page.section("activity", "Activity", children)
}

/// Untrusted or provider text as one line: control characters as spaces,
/// at most [`LINE`] characters.
fn line(text: &str) -> String {
    let clean: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    cut(clean.trim(), LINE)
}

/// At most `max` characters, the last an ellipsis when cut.
fn cut(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let mut cut: String = text.chars().take(max - 1).collect();
    cut.push('…');
    cut
}

/// Up to three names, then how many more.
fn list(names: Vec<String>) -> String {
    match names.len() {
        0..=3 => names.join(", "),
        more => format!("{} and {} more", names[..3].join(", "), more - 3),
    }
}

fn digest(text: &str) -> String {
    let hash = Sha256::digest(text.as_bytes());
    hash[..8].iter().map(|byte| format!("{byte:02x}")).collect()
}

/// A node key: the prefix and parts, or their digest when long or unusual.
fn key(prefix: &str, parts: &[&str]) -> String {
    let joined = parts.join(":");
    if joined.len() <= KEY_TEXT && !joined.chars().any(char::is_control) {
        format!("{prefix}:{joined}")
    } else {
        format!("{prefix}:{}", digest(&joined))
    }
}

// ---- Actions ----

/// A `ui_call` on the page: refuses agents, then runs the action as the
/// caller's own `secret_*` calls through `call` (method, params), so each
/// method's own check applies. Switches answer `{}`: the page's next build
/// shows the change.
pub(crate) fn act(
    action: &str,
    args: &Value,
    caller: &Value,
    call: &mut dyn FnMut(&str, Value) -> Result<Value>,
) -> Result<Value> {
    ensure!(
        caller["owner"] == true && caller["conversation_key"].is_null(),
        "owner_only: only you change Secrets settings, from the apps or a terminal"
    );
    match action {
        "confirm" => {
            let hash = text(args, "hash")?;
            call(SECRET_POLICY_CONFIRM, json!({"hash": hash}))?;
            Ok(json!({"notice": "Config confirmed"}))
        }
        "revoke" => {
            let grant = text(args, "grant")?;
            call(SECRET_REVOKE, json!({"grant": grant}))?;
            Ok(json!({}))
        }
        "agents_see" | "save_vault" => {
            let target = VaultTarget::from_args(args)?;
            let on = flag(args)?;
            edit_app_policy(call, |app, call| {
                let field = if action == "agents_see" {
                    "agent_vaults"
                } else {
                    "save_vaults"
                };
                if on {
                    target.add(app, field)?;
                } else {
                    target.remove(app, field, call)?;
                    // A vault agents don't see takes no saves.
                    if action == "agents_see" {
                        target.remove_named(app, "save_vaults")?;
                    }
                }
                Ok(())
            })
        }
        "yolo" => {
            let on = flag(args)?;
            edit_app_policy(call, |app, _| {
                app.insert("yolo".into(), json!(on));
                Ok(())
            })
        }
        "allow_remove" => {
            let entry: AllowEntry = serde_json::from_value(json!({
                "item": args["item"], "projects": args["projects"]}))
            .context("allow_remove names an item and its projects")?;
            edit_app_policy(call, |app, _| {
                let allow = app
                    .get_mut("allow")
                    .and_then(Value::as_array_mut)
                    .context("That entry is not one the apps added")?;
                let before = allow.len();
                allow.retain(|kept| {
                    serde_json::from_value::<AllowEntry>(kept.clone())
                        .is_ok_and(|kept| same_entry(&kept, &entry))
                        .not()
                });
                ensure!(allow.len() < before, "That entry is not one the apps added");
                Ok(())
            })
        }
        "approvals" => {
            let plugin = text(args, "plugin")?;
            ensure!(
                plugin
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
                    && !plugin.is_empty()
                    && plugin.len() <= 64,
                "approvals names a plugin"
            );
            let on = flag(args)?;
            edit_app_policy(call, |app, _| {
                let mut off: Vec<String> = app
                    .get(APPROVALS_OFF)
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(|name| name.as_str().map(str::to_owned))
                    .filter(|name| *name != plugin)
                    .collect();
                if !on {
                    off.push(plugin.clone());
                    off.sort();
                }
                app.insert(APPROVALS_OFF.into(), json!(off));
                Ok(())
            })
        }
        other => bail!("ui_unknown: no action {other}"),
    }
}

fn text(args: &Value, field: &str) -> Result<String> {
    args[field]
        .as_str()
        .filter(|text| !text.is_empty() && text.len() <= 1024)
        .map(str::to_owned)
        .with_context(|| format!("The action names its {field}"))
}

fn flag(args: &Value) -> Result<bool> {
    args["on"].as_bool().context("on is true or false")
}

fn same_entry(a: &AllowEntry, b: &AllowEntry) -> bool {
    let mut left = a.projects.clone();
    let mut right = b.projects.clone();
    left.sort();
    right.sort();
    a.item == b.item && left == right
}

/// Reads the apps' policy as the worker has it, changes it, and sets it
/// whole, keeping every field this page doesn't know as it was.
fn edit_app_policy(
    call: &mut dyn FnMut(&str, Value) -> Result<Value>,
    edit: impl FnOnce(
        &mut Map<String, Value>,
        &mut dyn FnMut(&str, Value) -> Result<Value>,
    ) -> Result<()>,
) -> Result<Value> {
    let view = call(SECRET_POLICY, json!({}))?;
    let mut app = match &view["app"] {
        Value::Object(app) => app.clone(),
        Value::Null => Map::new(),
        _ => bail!("secret_policy answered without the apps' policy"),
    };
    edit(&mut app, call)?;
    call(SECRET_POLICY_SET, json!({"policy": app}))?;
    Ok(json!({}))
}

/// The vault a switch names: its provider's scheme, id, and name.
struct VaultTarget {
    scheme: String,
    vault: Vault,
}

impl VaultTarget {
    fn from_args(args: &Value) -> Result<Self> {
        let scheme = text(args, "scheme")?;
        ensure!(valid_scheme(&scheme), "Invalid secret provider scheme");
        Ok(Self {
            scheme,
            vault: Vault {
                id: text(args, "vault")?,
                name: text(args, "name")?,
                writable: false,
            },
        })
    }

    fn selectors(app: &Map<String, Value>, field: &str) -> Vec<Value> {
        app.get(field)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    }

    fn parsed(selector: &Value) -> Option<VaultSelector> {
        selector
            .as_str()
            .and_then(|text| VaultSelector::parse(text).ok())
    }

    fn add(&self, app: &mut Map<String, Value>, field: &str) -> Result<()> {
        let mut selectors = Self::selectors(app, field);
        if !selectors.iter().any(|selector| {
            Self::parsed(selector).is_some_and(|parsed| names(&parsed, &self.scheme, &self.vault))
        }) {
            let selector = VaultSelector {
                scheme: self.scheme.clone(),
                vault: Some(self.vault.id.clone()),
            };
            VaultSelector::parse(&selector.to_string()).context("Invalid vault")?;
            selectors.push(json!(selector.to_string()));
        }
        app.insert(field.into(), Value::Array(selectors));
        Ok(())
    }

    /// Drops the selectors naming this vault by id or name.
    fn remove_named(&self, app: &mut Map<String, Value>, field: &str) -> Result<()> {
        let mut selectors = Self::selectors(app, field);
        selectors.retain(|selector| {
            Self::parsed(selector).is_none_or(|parsed| {
                parsed.vault.is_none() || !names(&parsed, &self.scheme, &self.vault)
            })
        });
        app.insert(field.into(), Value::Array(selectors));
        Ok(())
    }

    /// Drops the selectors naming this vault; `SCHEME://*` becomes every
    /// other vault the provider reaches now, by id.
    fn remove(
        &self,
        app: &mut Map<String, Value>,
        field: &str,
        call: &mut dyn FnMut(&str, Value) -> Result<Value>,
    ) -> Result<()> {
        self.remove_named(app, field)?;
        let mut selectors = Self::selectors(app, field);
        let every = |selector: &Value| {
            Self::parsed(selector)
                .is_some_and(|parsed| parsed.scheme == self.scheme && parsed.vault.is_none())
        };
        if selectors.iter().any(every) {
            let status: StatusAnswer = serde_json::from_value(call(SECRET_STATUS, json!({}))?)
                .context("secret_status answered in another shape")?;
            let provider = status
                .providers
                .iter()
                .find(|provider| provider.scheme == self.scheme)
                .context("secrets_unavailable: that provider isn't running")?;
            selectors.retain(|selector| !every(selector));
            for vault in &provider.status.vaults {
                if vault.id != self.vault.id && vault.name != self.vault.name {
                    let selector = VaultSelector {
                        scheme: self.scheme.clone(),
                        vault: Some(vault.id.clone()),
                    };
                    selectors.push(json!(selector.to_string()));
                }
            }
        }
        app.insert(field.into(), Value::Array(selectors));
        Ok(())
    }
}

#[cfg(test)]
mod tests;
