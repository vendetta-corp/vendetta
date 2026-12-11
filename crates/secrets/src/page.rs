//! The Secrets settings page (docs/dev/plugin-ui-secrets.md): what the worker
//! publishes as plugin `vendetta` in the `settings` slot, built from the
//! secrets store and the providers' status as last read, and its actions,
//! each run as the caller with the `secret_*` methods' own checks. Nothing
//! here holds a value: the page shows names, states, and times only.

use super::{Secrets, Who};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use vendetta_protocol::secrets::{
    Access, Actor, AllowEntry, AuditAction, AuditAnswer, AuditEntry, Changed, Grant, GrantItem,
    GrantedBy, Item, MAX_SEARCH, PendingConfig, Policy, PolicyView, ProviderState, ProviderSummary,
    SECRET_POLICY_CONFIRM, SECRET_POLICY_SET, SECRET_REVOKE, Scope, SearchArgs, StatusAnswer,
    Subject, Vault, VaultSelector, valid_scheme,
};

/// The page and the `settings` contribution opening it.
pub const PAGE: &str = "secrets";
/// Activity rows at most; `vendetta secret audit` lists the rest.
pub(crate) const ACTIVITY: usize = 100;
/// A node key's readable part at most; a longer one is hashed.
const KEY_TEXT: usize = 120;
/// Untrusted text (agents' titles and reasons) at most, in characters.
const LINE: usize = 200;
/// A name in an ask's title at most: the worker takes titles of 120.
const ASK_NAME: usize = 100;
/// How often the loop reads the providers' status: the page's only provider call.
const STATUS_EVERY: Duration = Duration::from_secs(60);
const TICK: Duration = Duration::from_secs(1);
/// Each provider's status read for the page at most: a hung one shows as
/// Error rather than stalling the loop.
const STATUS_DEADLINE: Duration = Duration::from_secs(5);
/// The loop's heartbeat limit: well above a read of every provider.
const HUNG: Duration = Duration::from_secs(150);

/// A chat plugin that shows approval cards (Telegram, Discord), running.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ChatApprovals {
    /// The plugin's name, such as `telegram`.
    pub platform: String,
    /// As the owner knows it, such as "Telegram".
    pub title: String,
    /// Config's part: `[secrets] approvals` and the plugin's `secret_approvals`.
    pub config: bool,
    /// The apps' part.
    pub app: bool,
}

/// What the page is built from: the store's answers, the providers' status
/// as last read, the chat plugins that approve, agents' titles, and now.
pub(crate) struct Input<'a> {
    pub status: &'a StatusAnswer,
    pub policy: &'a PolicyView,
    pub grants: &'a [Grant],
    pub audit: &'a AuditAnswer,
    pub approvals: &'a [ChatApprovals],
    /// Agents' titles by conversation key.
    pub titles: &'a BTreeMap<String, String>,
    /// Config's `{ secret }` references and `{ command }` values.
    pub config: &'a super::policy::FromConfig,
    /// The items in the vaults agents see, by provider scheme, as last read.
    pub items: &'a [(String, Item)],
    /// The credentials synced through the coordinator; `None` with no coordinator.
    pub synced: Option<&'a [super::SyncedRow]>,
    pub now_ms: u64,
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
    top.push(credentials(&mut page, input));
    top.extend(synced(&mut page, input.synced));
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

/// What config's confirmation applies, each a row, and Confirm: everything
/// that loosens what's confirmed, every new or changed reference, and every
/// provider not confirmed yet.
fn confirm(page: &mut Builder, confirmed: &Policy, pending: &PendingConfig) -> String {
    let mut children = vec![page.add(
        "confirm:note",
        json!({"kind": "text", "style": "caption",
            "text": "config.toml changed what agents and plugins may read. It applies once you confirm."}),
    )];
    for (index, (title, detail)) in confirm_changes(confirmed, pending).into_iter().enumerate() {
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

/// Each change config's confirmation applies, as a title and a detail: the
/// Settings page's rows and a confirmation card's lines.
pub(crate) fn confirm_changes(
    confirmed: &Policy,
    pending: &PendingConfig,
) -> Vec<(String, String)> {
    let mut rows: Vec<(String, String)> = Vec::new();
    if pending.policy.yolo && !confirmed.yolo {
        rows.push((
            "YOLO on".into(),
            "Agents get every secret they ask for in the vaults they see".into(),
        ));
    }
    let added = |pending: &[VaultSelector], confirmed: &[VaultSelector]| {
        pending
            .iter()
            .filter(|vault| !confirmed.contains(vault))
            .map(|vault| (vault.to_string(), vault.vault.is_none()))
            .collect::<Vec<_>>()
    };
    for (vault, every) in added(&pending.policy.agent_vaults, &confirmed.agent_vaults) {
        let detail = if every {
            "Agents see every vault"
        } else {
            "Agents see this vault"
        };
        rows.push((vault, detail.into()));
    }
    for (vault, every) in added(&pending.policy.save_vaults, &confirmed.save_vaults) {
        let detail = if every {
            "Agents save in every vault without asking"
        } else {
            "Agents save here without asking"
        };
        rows.push((vault, detail.into()));
    }
    for entry in pending
        .policy
        .allow
        .iter()
        .filter(|entry| !confirmed.allow.contains(entry))
    {
        rows.push((
            line(entry.item.item()),
            format!("{} · read without asking", allow_detail(entry)),
        ));
    }
    for unit in pending
        .policy
        .fillers
        .iter()
        .filter(|unit| !confirmed.fillers.contains(unit))
    {
        rows.push((
            line(unit),
            "Types secrets agents may read into web pages".into(),
        ));
    }
    for reference in pending.references.iter().filter(|reference| reference.new) {
        let mut detail = format!("Reads {}", reference.reference);
        if !reference.command.is_empty() {
            detail.push_str(&format!(" · runs {}", command(&reference.command)));
        }
        rows.push((
            format!(
                "{} · {}",
                line(&reference.plugin),
                line(&reference.path.join("."))
            ),
            detail,
        ));
    }
    for provider in &pending.providers {
        let detail = if provider.command.is_empty() {
            "Vendetta's own plugin".to_owned()
        } else {
            format!("Runs {}", command(&provider.command))
        };
        rows.push((
            format!(
                "{} serves {}://",
                line(&provider.plugin),
                line(&provider.scheme)
            ),
            detail,
        ));
    }
    rows
}

/// A config table's command, as one line.
fn command(argv: &[String]) -> String {
    line(&argv.join(" "))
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
                "text": "Proton Pass is off: its plugin has no table in config.toml."}),
        ));
        let on = json!({"action": "proton_pass_on", "args": {}});
        children.push(page.add(
            "providers:proton-pass",
            json!({"kind": "button", "label": "Turn on Proton Pass", "style": "primary", "on": on,
                "ask": {"title": "Turn on Proton Pass?",
                    "text": "Adds [plugins.proton-pass] to config.toml; the worker starts it.",
                    "choices": [{"label": "Turn on", "style": "primary", "on": on}]}}),
        ));
    }
    let pass_ready = status.providers.iter().any(|provider| {
        provider.plugin == super::policy::SHIPPED_PROVIDER.1
            && provider.status.state == ProviderState::Ready
    });
    let pass_on = status
        .providers
        .iter()
        .any(|provider| provider.plugin == super::policy::SHIPPED_PROVIDER.1);
    if pass_on && !pass_ready {
        children.push(page.add(
            "providers:token",
            json!({"kind": "text", "style": "caption", "text": TOKEN_STEPS}),
        ));
    }
    page.section("providers", "Password managers", children)
}

/// How the owner gives the plugin its token: from a pass-cli they are
/// signed in to, never through Vendetta.
const TOKEN_STEPS: &str = "Proton Pass needs its own token. On this host, from a pass-cli you are signed in to: pass-cli agent create vendetta --expiration 1y --vault Agents | jq -r .token | secret-tool store --label \"Vendetta Proton Pass\" application vendetta credential proton-pass";

/// Every credential Vendetta knows of, by name: config's references and
/// commands, and the items in the vaults agents see. Never a value.
fn credentials(page: &mut Builder, input: &Input) -> String {
    let mut children = Vec::new();
    for reference in &input.config.references {
        let path = reference.path.join(".");
        children.push(page.add(
            &key("cred:ref", &[&reference.plugin, &path]),
            json!({"kind": "toggle_row",
                "title": format!("{} · {}", line(&reference.plugin), line(&path)),
                "detail": line(&reference.reference.to_string()), "status": "config"}),
        ));
    }
    for (plugin, path) in &input.config.commanded {
        let path = path.join(".");
        children.push(page.add(
            &key("cred:cmd", &[plugin, &path]),
            json!({"kind": "toggle_row",
                "title": format!("{} · {}", line(plugin), line(&path)),
                "detail": "Read by a command in config", "status": "config"}),
        ));
    }
    for (scheme, item) in input.items {
        children.push(page.add(
            &key("cred:item", &[scheme, &item.vault.id, &item.id]),
            json!({"kind": "toggle_row", "title": line(&item.title),
                "detail": format!("{} · {}", line(&item.vault.name), line(&item.kind)),
                "status": "vault"}),
        ));
    }
    if children.is_empty() {
        children.push(page.add(
            "credentials:empty",
            json!({"kind": "empty", "title": "No credentials",
                "text": "Config names none, and agents see no vault."}),
        ));
    }
    page.section("credentials", "Credentials", children)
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

/// Whether agents see a vault under the policy now: never the status's
/// `agent_vaults`, which holds the policy of its last read, a minute old, so a
/// switch rebuilt right after its press showed the old value.
fn sees(policy: &PolicyView, scheme: &str, vault: &Vault) -> bool {
    super::policy::agent_sees(
        &policy.effective,
        scheme,
        &vendetta_protocol::secrets::VaultName {
            id: vault.id.clone(),
            name: vault.name.clone(),
        },
    )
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
            let value = sees(input.policy, &provider.scheme, vault);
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
            if !vault.writable || !sees(policy, &provider.scheme, vault) {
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

/// An allow entry's reference, field, and projects: what it lets agents read.
fn allow_detail(entry: &AllowEntry) -> String {
    format!(
        "{} · {} · {}",
        entry.item,
        entry
            .item
            .field()
            .map_or_else(|| "every field".to_owned(), line),
        projects(&entry.projects)
    )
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
            let name = line(entry.item.item());
            let mut row = json!({"kind": "toggle_row", "title": name,
                "detail": allow_detail(entry)});
            if origin == "config" {
                row["status"] = json!("in config");
            } else {
                let on = json!({"action": "allow_remove",
                    "args": {"item": entry.item, "projects": entry.projects}});
                row["actions"] = json!([{"label": "Remove", "on": on,
                    "aria": format!("Remove {name}"),
                    "ask": {"title": format!("Remove {}?", cut(&name, ASK_NAME)),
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

/// When a grant ends: a time the app words and keeps current, so the page
/// stays the same as time passes.
fn ends(row: &mut Value, grant: &Grant) {
    match (grant.scope, grant.expires_ms) {
        (Scope::Once, _) => row["status"] = json!("this call"),
        (_, None) => row["status"] = json!("until revoked"),
        (_, Some(expires)) => {
            row["spans"] = json!([{"text": "until"}, {"time": expires, "style": "run"}]);
        }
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
        let mut row = json!({"kind": "toggle_row", "title": what, "detail": who,
            "actions": [{"label": "Revoke", "on": on, "aria": format!("Revoke {what}"),
                "ask": {"title": format!("Revoke {}?", cut(&what, ASK_NAME)),
                    "text": "It asks you again before using it.",
                    "choices": [{"label": "Revoke", "style": "destructive", "on": on}]}}]});
        ends(&mut row, grant);
        children.push(page.add(&key("grant", &[&grant.id]), row));
    }
    (!children.is_empty()).then(|| page.section("grants", "Grants", children))
}

/// What adds where a setting comes from, and the actions that move it between
/// the config's layers, to a row: the worker's, set once at start.
static MARK: std::sync::OnceLock<fn(&mut Value, &str)> = std::sync::OnceLock::new();

/// Sets what marks a row with its setting's source ([`MARK`]).
pub fn mark_with(mark: fn(&mut Value, &str)) {
    let _ = MARK.set(mark);
}

fn approvals(page: &mut Builder, chats: &[ChatApprovals]) -> Option<String> {
    let mut children = Vec::new();
    for chat in chats {
        let value = chat.config && chat.app;
        let mut row = json!({"kind": "toggle_row", "title": line(&chat.title),
            "detail": "Approval cards in its chats", "value": value,
            "on": {"action": "approvals", "args": {"platform": chat.platform, "on": !value}}});
        if !chat.config {
            row["locked"] = json!(true);
            row["status"] = json!("in config");
        }
        if let Some(mark) = MARK.get() {
            mark(
                &mut row,
                &format!("plugins.{}.secret_approvals", chat.platform),
            );
        }
        children.push(page.add(&key("approval", &[&chat.platform]), row));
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

/// Who acted, as an entry's first span: an agent's title in quotes (its own
/// words, never the row's title), you, you through a chat, or a plugin
/// reading its config.
fn actor_span(actor: &Actor) -> Value {
    match actor {
        Actor::Agent(agent) => {
            let title = agent
                .title
                .as_deref()
                .map(line)
                .filter(|title| !title.is_empty());
            match title {
                Some(title) => json!({"text": format!("“{title}”")}),
                None => json!({"text": "An agent"}),
            }
        }
        // A config read: the plugin itself, and where.
        Actor::Plugin { name, path } if !path.is_empty() => {
            json!({"text": format!("{} · {}", line(name), line(&path.join("."))), "mono": true})
        }
        // An approving plugin acts for the owner.
        Actor::Plugin { name, .. } => {
            json!({"text": format!("You · {}", capitalized(&line(name)))})
        }
        Actor::Owner => json!({"text": "You"}),
    }
}

/// What happened, in the page's words alone.
fn audit_title(entry: &AuditEntry) -> String {
    let items = list(entry.items.iter().map(|item| line(&item.title)).collect());
    let items = if items.is_empty() {
        "a secret".to_owned()
    } else {
        items
    };
    match (entry.access, entry.action) {
        (Some(Access::Ask), action) => {
            return match action {
                AuditAction::Reveal => "Used a value you gave".into(),
                AuditAction::Request => "Asked you for a value".into(),
                AuditAction::Allow => "Gave a value".into(),
                AuditAction::Deny => "Denied a value".into(),
                AuditAction::Expire => "Ask for a value expired".into(),
                _ => "A value you were asked for".into(),
            };
        }
        (Some(Access::Confirm), action) => {
            return match action {
                AuditAction::Request => "Asked you to confirm the config".into(),
                AuditAction::Allow => "Confirmed the config".into(),
                AuditAction::Deny => "Denied the config".into(),
                AuditAction::Expire => "Ask to confirm the config expired".into(),
                _ => "Changed what agents may use".into(),
            };
        }
        _ => {}
    }
    match entry.action {
        AuditAction::Reveal => format!("Read {items}"),
        AuditAction::Save => format!("Saved {items}"),
        AuditAction::Request => format!("Asked for {items}"),
        AuditAction::Allow => format!("Allowed {items}"),
        AuditAction::Deny => format!("Denied {items}"),
        AuditAction::Expire => format!("Request for {items} expired"),
        AuditAction::Revoke => format!("Revoked {items}"),
        AuditAction::Policy => "Changed what agents may use".to_owned(),
    }
}

fn granted_word(granted: &GrantedBy, scope: Option<Scope>) -> &'static str {
    match granted {
        GrantedBy::Grant { .. } => scope.map_or("grant", scope_word),
        GrantedBy::Allow => "allowed",
        GrantedBy::Yolo => "YOLO",
        GrantedBy::Owner => "you",
        GrantedBy::AnyVault => "any vault",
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
        "secrets_origin" => "not the item's site",
        other => return line(other),
    };
    words.into()
}

fn activity_row(entry: &AuditEntry) -> Value {
    let mut spans = vec![actor_span(&entry.actor)];
    // The owner's own read: "You" already says how.
    let yours = matches!(entry.actor, Actor::Owner)
        || matches!(&entry.actor, Actor::Plugin { path, .. } if path.is_empty());
    match (&entry.granted, entry.scope) {
        (Some(GrantedBy::Owner), _) if yours => {}
        (Some(granted), scope) => spans.push(json!({"text": granted_word(granted, scope)})),
        (None, Some(scope)) => spans.push(json!({"text": scope_word(scope)})),
        (None, None) => {}
    }
    if let Some(program) = &entry.program {
        spans.push(json!({"text": line(program), "mono": true}));
    }
    if let Some(origin) = &entry.origin {
        spans.push(json!({"text": line(origin), "mono": true}));
    }
    if let Some(label) = &entry.label {
        spans.push(json!({"text": format!("“{}”", line(label))}));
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

/// Characters that reorder or hide text: bidirectional controls and
/// zero-width ones, so an agent's words can't pose as the page's.
fn invisible(c: char) -> bool {
    matches!(c,
        '\u{061C}' | '\u{180E}' | '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{2064}' | '\u{2066}'..='\u{2069}' | '\u{FEFF}')
}

/// Untrusted or provider text as one line: control characters as spaces,
/// invisible ones gone, at most [`LINE`] characters.
fn line(text: &str) -> String {
    let clean: String = text
        .chars()
        .filter(|c| !invisible(*c))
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

/// Synced through the coordinator: each credential, how many workers hold it,
/// and a Give action for each worker waiting, from a worker that holds it.
fn synced(page: &mut Builder, rows: Option<&[super::SyncedRow]>) -> Option<String> {
    let rows = rows?;
    let mut children = Vec::new();
    for row in rows {
        let name = line(&row.name);
        let mut detail = format!(
            "Version {} · on {} worker{}",
            row.version,
            row.holders,
            if row.holders == 1 { "" } else { "s" }
        );
        if !row.here {
            detail.push_str(" · not on this one");
        }
        let mut actions = Vec::new();
        if row.here {
            for (id, worker) in &row.pending {
                let worker = line(worker);
                let on =
                    json!({"action": "synced_approve", "args": {"name": row.name, "worker": id}});
                actions.push(json!({"label": format!("Give to {worker}"), "on": on,
                    "aria": format!("Give {name} to {worker}"),
                    "ask": {"title": format!("Give {} to {}?", cut(&name, ASK_NAME), cut(&worker, ASK_NAME)),
                        "text": "That worker can use it from now on, and its agents and sandboxes through it.",
                        "choices": [{"label": "Give", "on": on}]}}));
            }
        } else if !row.pending.is_empty() {
            detail.push_str(" · give it from a worker that has it");
        }
        children.push(page.add(
            &key("synced", &[&row.name]),
            json!({"kind": "toggle_row", "title": name, "detail": detail, "actions": actions}),
        ));
    }
    if children.is_empty() {
        children.push(page.add(
            "synced:empty",
            json!({"kind": "text", "style": "caption",
                "text": "None synced: each credential stays on its host. `vendetta secret sync add NAME` syncs one."}),
        ));
    }
    Some(page.section("synced", "Synced credentials", children))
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

// ---- Built from the store ----

/// Agents' titles by conversation key, from the requests and audit entries
/// that name them, newest first.
fn titles(secrets: &Secrets, audit: &[AuditEntry]) -> BTreeMap<String, String> {
    let mut titles = BTreeMap::new();
    let actors = secrets
        .requests(&Who::Owner)
        .into_iter()
        .map(|request| request.requester)
        .chain(audit.iter().map(|entry| entry.actor.clone()));
    for actor in actors {
        if let Actor::Agent(agent) = actor
            && let Some(title) = agent.title
        {
            titles.entry(agent.conversation_key).or_insert(title);
        }
    }
    titles
}

/// The contribution and page from the store, the config, and `status` as
/// last read: no provider call.
pub(crate) fn build(
    secrets: &Secrets,
    status: &StatusAnswer,
    items: &[(String, Item)],
    chats: &[String],
    now_ms: u64,
) -> Result<(Value, Value)> {
    let policy = secrets.policy_view()?;
    let grants = secrets.grants(&Who::Owner)?;
    let (entries, more) = secrets.audit_page(None, Some(ACTIVITY))?;
    let audit = AuditAnswer { entries, more };
    let off = (secrets.config)()
        .map(|config| config.approvals_off)
        .unwrap_or_default();
    let approvals: Vec<ChatApprovals> = chats
        .iter()
        .map(|platform| ChatApprovals {
            platform: platform.clone(),
            title: capitalized(platform),
            config: !off.contains(platform)
                && super::policy::approvals_on(&policy.config, platform),
            app: super::policy::approvals_on(&policy.app, platform),
        })
        .collect();
    let titles = titles(secrets, &audit.entries);
    let current = (secrets.config)().unwrap_or_default();
    let synced = cache().lock().unwrap().synced.clone();
    let input = Input {
        status,
        policy: &policy,
        grants: &grants,
        audit: &audit,
        approvals: &approvals,
        titles: &titles,
        config: &current,
        items,
        synced: synced.as_deref(),
        now_ms,
    };
    Ok((contribution(&input), page(&input)))
}

/// Runs `work` with a stop flag set after `limit`, unless it ended first.
fn with_deadline<T>(limit: Duration, work: impl FnOnce(&AtomicBool) -> T) -> T {
    let stop = AtomicBool::new(false);
    let done = (Mutex::new(false), std::sync::Condvar::new());
    std::thread::scope(|scope| {
        vendetta_instance::scoped(scope, || {
            let (finished, wake) = &done;
            let (_finished, waited) = wake
                .wait_timeout_while(finished.lock().unwrap(), limit, |finished| !*finished)
                .unwrap();
            if waited.timed_out() {
                stop.store(true, Ordering::Release);
            }
        });
        let result = work(&stop);
        *done.0.lock().unwrap() = true;
        done.1.notify_all();
        result
    })
}

/// A background read: it keeps no provider that runs on demand running.
fn quiet() -> super::Asker {
    super::Asker {
        quiet: true,
        ..super::Asker::default()
    }
}

/// The providers' status as the owner sees it, as `secret_status` reads it,
/// each provider given `deadline`: one that runs out shows as Error. One that
/// runs on demand and is down keeps what it said last; read first, it starts.
pub(crate) fn read_status(secrets: &Secrets, deadline: Duration) -> Result<StatusAnswer> {
    let effective = secrets.policy_view()?.effective;
    let mut providers = Vec::new();
    let last = cached_status();
    for (scheme, plugin) in secrets.trusted_providers() {
        let kept = last
            .as_ref()
            .and_then(|last| last.providers.iter().find(|p| p.scheme == scheme));
        if let Some(kept) = kept
            && secrets.providers.asleep(&scheme)
        {
            providers.push(kept.clone());
            continue;
        }
        let asker = if kept.is_some() {
            quiet()
        } else {
            super::Asker::default()
        };
        let status = with_deadline(deadline, |stop| {
            secrets.providers.status(&scheme, &asker, stop)
        })
        .unwrap_or_else(|error| {
            vendetta_protocol::secrets::ProviderStatus::failed(plugin.clone(), &error)
        });
        let agent_vaults = status
            .vaults
            .iter()
            .filter(|vault| {
                super::policy::agent_sees(
                    &effective,
                    &scheme,
                    &vendetta_protocol::secrets::VaultName {
                        id: vault.id.clone(),
                        name: vault.name.clone(),
                    },
                )
            })
            .map(|vault| vault.id.clone())
            .collect();
        providers.push(ProviderSummary {
            scheme,
            plugin,
            status,
            agent_vaults,
        });
    }
    Ok(StatusAnswer {
        providers,
        yolo: effective.yolo,
    })
}

/// The items in the vaults agents see, of each ready provider, as the
/// owner's search reads them: names and kinds, never a value. A provider
/// that fails or runs out of `deadline` lists none.
fn read_items(secrets: &Secrets, status: &StatusAnswer, deadline: Duration) -> Vec<(String, Item)> {
    let mut items = Vec::new();
    for provider in &status.providers {
        if secrets.providers.asleep(&provider.scheme) {
            let kept = cache().lock().unwrap().items.clone();
            items.extend(
                kept.into_iter()
                    .filter(|(scheme, _)| *scheme == provider.scheme),
            );
            continue;
        }
        if provider.status.state != ProviderState::Ready || provider.agent_vaults.is_empty() {
            continue;
        }
        let args = SearchArgs {
            query: String::new(),
            vaults: Some(provider.agent_vaults.clone()),
            limit: MAX_SEARCH,
        };
        let found = with_deadline(deadline, |stop| {
            secrets
                .providers
                .search(&provider.scheme, &args, &quiet(), stop)
        });
        if let Ok(found) = found {
            let mut found = found.items;
            found.sort_by(|a, b| (&a.vault.name, &a.title).cmp(&(&b.vault.name, &b.title)));
            items.extend(
                found
                    .into_iter()
                    .map(|item| (provider.scheme.clone(), item)),
            );
        }
    }
    items
}

/// What the loop last read and built.
#[derive(Default)]
struct Cache {
    status: Option<StatusAnswer>,
    items: Vec<(String, Item)>,
    chats: Vec<String>,
    synced: Option<Vec<super::SyncedRow>>,
    built: Option<(Value, Value)>,
}

fn cache() -> &'static Mutex<Cache> {
    vendetta_instance::instance_local! {
        static CACHE: Mutex<Cache> = Mutex::new(Cache {
            status: None,
            items: Vec::new(),
            chats: Vec::new(),
            synced: None,
            built: None,
        });
    }
    &CACHE
}

vendetta_instance::instance_local! {
    /// Something the page shows changed; providers' status is read again too
    /// when they did.
    static STALE: AtomicBool = AtomicBool::new(false);
}
vendetta_instance::instance_local! {
    static PROVIDERS: AtomicBool = AtomicBool::new(false);
}
vendetta_instance::instance_local! {
    /// A synced credential changed: the loop reads them again.
    static SYNCED: AtomicBool = AtomicBool::new(false);
}

/// The worker's synced credentials changed.
pub fn synced_changed() {
    SYNCED.store(true, Ordering::Release);
}

/// The secrets store changed: the loop builds the page again.
pub(crate) fn touch(changed: &[Changed]) {
    if changed.contains(&Changed::Providers) {
        PROVIDERS.store(true, Ordering::Release);
    }
    STALE.store(true, Ordering::Release);
}

/// The providers' status as last read, for an action's `SCHEME://*`.
pub fn cached_status() -> Option<StatusAnswer> {
    cache().lock().unwrap().status.clone()
}

/// What the worker's own UI publishes: none before the first build.
pub fn published() -> Option<(Value, (String, Value))> {
    let cache = cache().lock().unwrap();
    let (contribution, page) = cache.built.clone()?;
    Some((contribution, (PAGE.to_owned(), page)))
}

/// Builds the page again from the store and the cached status; whether it
/// changed. No provider call, so `ui_call` runs it inline.
pub fn refresh(secrets: &Secrets) -> bool {
    let (status, items, chats) = {
        let cache = cache().lock().unwrap();
        (
            cache.status.clone(),
            cache.items.clone(),
            cache.chats.clone(),
        )
    };
    let Some(status) = status else {
        return false;
    };
    match build(secrets, &status, &items, &chats, super::now_ms()) {
        Ok(built) => {
            let mut cache = cache().lock().unwrap();
            let changed = cache.built.as_ref() != Some(&built);
            cache.built = Some(built);
            changed
        }
        Err(error) => {
            eprintln!("The Secrets page: {error:#}");
            false
        }
    }
}

/// Keeps the page current in a watched loop: the providers' status read
/// each minute (and when they change), the page built again when the store
/// or the chat plugins change, and published through the worker's own UI,
/// which `republish` does.
pub fn start(
    secrets: &'static Secrets,
    chats: impl Fn() -> Vec<String> + Send + 'static,
    republish: impl Fn() + Send + 'static,
) {
    let _ = vendetta_instance::Builder::new()
        .name("secrets-page".into())
        .spawn(move || {
            let heartbeat = vendetta_protocol::Heartbeat::new("Secrets page", HUNG);
            let mut read: Option<Instant> = None;
            loop {
                heartbeat.beat();
                let due = read.is_none_or(|at| at.elapsed() >= STATUS_EVERY)
                    || PROVIDERS.swap(false, Ordering::AcqRel);
                if due {
                    match read_status(secrets, STATUS_DEADLINE) {
                        Ok(status) => {
                            let items = read_items(secrets, &status, STATUS_DEADLINE);
                            let mut cache = cache().lock().unwrap();
                            cache.status = Some(status);
                            cache.items = items;
                        }
                        Err(error) => eprintln!("The Secrets page's providers: {error:#}"),
                    }
                    read = Some(Instant::now());
                }
                // The coordinator's list, with the providers' or once a credential changed.
                let synced_due = SYNCED.swap(false, Ordering::AcqRel);
                if due || synced_due {
                    let synced = secrets.synced().and_then(|synced| synced.list());
                    cache().lock().unwrap().synced = synced;
                }
                let now = chats();
                let chats_changed = {
                    let mut cache = cache().lock().unwrap();
                    let changed = cache.chats != now;
                    cache.chats = now;
                    changed
                };
                let stale = STALE.swap(false, Ordering::AcqRel);
                if (due || stale || chats_changed || synced_due) && refresh(secrets) {
                    republish();
                }
                std::thread::sleep(TICK);
            }
        });
}

// ---- Actions ----

/// Who may read the page: `secret_audit`'s check, the owner's terminal or
/// an `approves_secrets` plugin. `ui_page` asks it.
pub fn may_read(secrets: &Secrets, who: &Who) -> Result<()> {
    crate::methods::check(secrets, vendetta_protocol::secrets::SECRET_AUDIT, who)
}

/// A `ui_call` on the page, run as `who` with the methods' own checks: the
/// page's read check first, then the one of the method each action is. A
/// policy switch is one edit under the store's lock. `status` is the
/// providers' as last read, for `SCHEME://*`; no action calls a provider.
/// Switches answer `{}`: the page's next build shows the change.
pub fn act(
    secrets: &Secrets,
    who: &Who,
    action: &str,
    args: &Value,
    status: Option<&StatusAnswer>,
) -> Result<Value> {
    may_read(secrets, who)?;
    match action {
        "confirm" => {
            let hash = text(args, "hash")?;
            crate::methods::check(secrets, SECRET_POLICY_CONFIRM, who)?;
            secrets.confirm(who, &hash)?;
            Ok(json!({"notice": "Config confirmed"}))
        }
        "revoke" => {
            let grant = text(args, "grant")?;
            crate::methods::check(secrets, SECRET_REVOKE, who)?;
            secrets.revoke(who, &grant)?;
            Ok(json!({}))
        }
        "agents_see" | "save_vault" => {
            let target = VaultTarget::from_args(args)?;
            let on = flag(args)?;
            let agents = action == "agents_see";
            secrets.edit_app_policy(who, |policy| {
                let selectors = if agents {
                    &mut policy.agent_vaults
                } else {
                    &mut policy.save_vaults
                };
                if on {
                    target.add(selectors);
                } else {
                    target.remove(selectors, status)?;
                    // A vault agents don't see takes no saves.
                    if agents {
                        target.remove_named(&mut policy.save_vaults);
                    }
                }
                Ok(())
            })?;
            Ok(json!({}))
        }
        "yolo" => {
            let on = flag(args)?;
            secrets.edit_app_policy(who, |policy| {
                policy.yolo = on;
                Ok(())
            })?;
            Ok(json!({}))
        }
        "allow_remove" => {
            let entry: AllowEntry = serde_json::from_value(json!({
                "item": args["item"], "projects": args["projects"]}))
            .context("allow_remove names an item and its projects")?;
            secrets.edit_app_policy(who, |policy| {
                let before = policy.allow.len();
                policy.allow.retain(|kept| !same_entry(kept, &entry));
                ensure!(
                    policy.allow.len() < before,
                    "That entry is not one the apps added"
                );
                Ok(())
            })?;
            Ok(json!({}))
        }
        "approvals" => {
            let platform = text(args, "platform")?;
            ensure!(
                platform.len() <= 64
                    && platform
                        .chars()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'),
                "approvals names a platform"
            );
            let on = flag(args)?;
            secrets.edit_app_policy(who, |policy| {
                if on {
                    policy.approvals.remove(&platform);
                } else {
                    policy.approvals.insert(platform.clone(), false);
                }
                Ok(())
            })?;
            Ok(json!({}))
        }
        "synced_approve" => {
            let name = text(args, "name")?;
            let worker = text(args, "worker")?;
            // Giving a worker a credential is the owner's, as a policy change is.
            crate::methods::check(secrets, SECRET_POLICY_SET, who)?;
            let synced = secrets
                .synced()
                .context("This worker has joined no coordinator")?;
            synced.approve(&name, &worker)?;
            synced_changed();
            Ok(json!({"notice": format!("Gave {}", line(&name))}))
        }
        "proton_pass_on" => {
            crate::methods::check(secrets, SECRET_POLICY_SET, who)?;
            proton_pass_on(&(secrets.config_path)())?;
            Ok(json!({"notice": "Proton Pass turned on"}))
        }
        other => bail!("ui_unknown: no action {other}"),
    }
}

/// Adds `[plugins.proton-pass]` to the config the worker runs with, when no
/// such table is there; the worker's config reload starts the plugin. The
/// rest of the file is kept as written.
fn proton_pass_on(path: &std::path::Path) -> Result<()> {
    let raw = match std::fs::read_to_string(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        other => other.with_context(|| format!("Read {}", path.display()))?,
    };
    let table: toml::Table = toml::from_str(&raw).context("Parse the config")?;
    if table
        .get("plugins")
        .and_then(|plugins| plugins.get(super::policy::SHIPPED_PROVIDER.1))
        .is_some()
    {
        return Ok(());
    }
    let mut text = raw;
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text.push_str("\n[plugins.proton-pass]\n");
    let temporary = path.with_extension("toml.proton-pass");
    std::fs::write(&temporary, &text).with_context(|| format!("Write {}", temporary.display()))?;
    if let Ok(meta) = std::fs::metadata(path) {
        std::fs::set_permissions(&temporary, meta.permissions())?;
    }
    std::fs::rename(&temporary, path).with_context(|| format!("Write {}", path.display()))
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

/// The vault a switch names: its provider's scheme, id, and name.
struct VaultTarget {
    scheme: String,
    vault: Vault,
}

impl VaultTarget {
    fn from_args(args: &Value) -> Result<Self> {
        let scheme = text(args, "scheme")?;
        ensure!(valid_scheme(&scheme), "Invalid secret provider scheme");
        let target = Self {
            scheme,
            vault: Vault {
                id: text(args, "vault")?,
                name: text(args, "name")?,
                writable: false,
            },
        };
        // The selector it adds must read back as itself.
        VaultSelector::parse(&target.selector(&target.vault.id).to_string())
            .context("Invalid vault")?;
        Ok(target)
    }

    fn selector(&self, id: &str) -> VaultSelector {
        VaultSelector {
            scheme: self.scheme.clone(),
            vault: Some(id.to_owned()),
        }
    }

    /// Adds the vault by id unless a selector names it already.
    fn add(&self, selectors: &mut Vec<VaultSelector>) {
        if !held(selectors, &self.scheme, &self.vault) {
            selectors.push(self.selector(&self.vault.id));
        }
    }

    /// Drops the selectors naming this vault by id or name.
    fn remove_named(&self, selectors: &mut Vec<VaultSelector>) {
        selectors.retain(|selector| {
            selector.vault.is_none() || !names(selector, &self.scheme, &self.vault)
        });
    }

    /// Drops the selectors naming this vault; `SCHEME://*` becomes every
    /// other vault the provider reached when last read, by id.
    fn remove(
        &self,
        selectors: &mut Vec<VaultSelector>,
        status: Option<&StatusAnswer>,
    ) -> Result<()> {
        self.remove_named(selectors);
        let every =
            |selector: &VaultSelector| selector.scheme == self.scheme && selector.vault.is_none();
        if selectors.iter().any(every) {
            let provider = status
                .into_iter()
                .flat_map(|status| &status.providers)
                .find(|provider| provider.scheme == self.scheme)
                .context("secrets_unavailable: that provider's vaults aren't known yet")?;
            selectors.retain(|selector| !every(selector));
            for vault in &provider.status.vaults {
                if vault.id != self.vault.id && vault.name != self.vault.name {
                    selectors.push(self.selector(&vault.id));
                }
            }
        }
        Ok(())
    }
}

pub mod samples;
#[cfg(test)]
mod tests;
