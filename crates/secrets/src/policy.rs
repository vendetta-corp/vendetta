//! Policy (docs/dev/plans/secrets.md, "Policy" and "Config"): config's
//! `[secrets]` and its `{ secret }` references, read from the file on disk,
//! apply as far as the owner confirmed them; tightening applies at once. The
//! apps' part adds to the effective policy.

use super::store::Confirmed;
use anyhow::{Context, Result};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use vendetta_protocol::secrets::{
    AllowEntry, ConfigReference, Item, PendingConfig, Policy, ProviderClaim, SecretRef, VaultName,
    VaultSelector,
};

/// The scheme Vendetta's own provider serves, and that plugin: trusted
/// without confirmation while it runs as shipped.
pub(crate) const SHIPPED_PROVIDER: (&str, &str) = ("pass", "proton-pass");
/// Vendetta's sealed local provider, trusted the same way.
pub(crate) const LOCAL_PROVIDER: (&str, &str) = ("local", "local-secrets");
/// The worker's own provider of the credentials synced to it, trusted as
/// shipped: the worker answers every `synced` call itself, never a plugin.
pub const SYNCED_PROVIDER: (&str, &str) = ("synced", "vendetta");

/// Config's secrets as the file reads now.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FromConfig {
    /// `[secrets]`, a platform whose own table turns its cards off
    /// (`secret_approvals`) off in `approvals` too.
    pub policy: Policy,
    /// Every `{ secret = REF }` in a `[plugins.NAME]` table, `new` unset.
    pub references: Vec<ConfigReference>,
    /// Each plugin's `command`, for those whose table sets one.
    pub commands: BTreeMap<String, Vec<String>>,
    /// Each `{ command = [...] }` value under a `[plugins.NAME]` table: the
    /// plugin and the value's path, never the command (it may hold a token).
    pub commanded: Vec<(String, Vec<String>)>,
    /// Why a layer over the file was left out. What it says isn't known, so
    /// nothing waits for the owner, and what was confirmed stays as it is.
    pub problem: Option<String>,
}

impl FromConfig {
    /// The `command` plugin `name`'s table runs; empty for Vendetta's own binary.
    pub(crate) fn command(&self, name: &str) -> Vec<String> {
        self.commands.get(name).cloned().unwrap_or_default()
    }
}

/// The config file the worker runs with, read now with its layers: an absent
/// file has none, and an unreadable layer is left out and named.
pub fn read_config(path: &std::path::Path) -> Result<FromConfig> {
    let raw = match std::fs::read_to_string(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        other => other.with_context(|| format!("Read {}", path.display()))?,
    };
    let (text, problem) = if raw.is_empty() {
        (raw, None)
    } else {
        vendetta_protocol_rt::config::layered_text_with_problem(path, &raw)?
    };
    let mut found = parse_config(&text)?;
    found.problem = problem;
    Ok(found)
}

pub(crate) fn parse_config(raw: &str) -> Result<FromConfig> {
    let table: toml::Table = toml::from_str(raw).context("Parse the config")?;
    let mut policy: Policy = match table.get("secrets") {
        Some(section) => section
            .clone()
            .try_into()
            .context("Invalid [secrets] in the config")?,
        None => Policy::default(),
    };
    let mut config = match table.get("plugins") {
        Some(toml::Value::Table(plugins)) => plugin_tables(plugins, ""),
        _ => FromConfig::default(),
    };
    // Off in either wins.
    policy.approvals.append(&mut config.policy.approvals);
    config.policy = policy;
    Ok(config)
}

/// The `{ secret }` references of the `[plugins.NAME]` tables of a
/// coordinator's `coordinator.toml`, each plugin named `coordinator-NAME` as
/// the coordinator's plugins are on a worker it relays them to.
pub fn coordinator_references(plugins: &toml::Table) -> Vec<ConfigReference> {
    plugin_tables(plugins, "coordinator-").references
}

/// Settings of a `[plugins.NAME]` table that name a program the plugin runs
/// (`local-secrets` unseals its key with `systemd_creds`, `proton-pass` runs
/// `pass_cli`): bound with its
/// `command`, so a provider running another is trusted, and its references
/// read, only once the owner confirms again.
/// Each with its defaults, which are no change from the shipped plugin.
const PROGRAM_SETTINGS: &[(&str, &[&str])] = &[
    ("systemd_creds", &["systemd-creds"]),
    ("pass_cli", &["pass-cli", "~/.local/bin/pass-cli"]),
];

/// What plugin `name` runs with `table` as its `[plugins.NAME]`: its `command` and the
/// programs it sets besides, empty for Vendetta's own as shipped.
pub fn command(name: &str, table: Option<&toml::Value>) -> Vec<String> {
    let plugins = table.map(|table| (name.to_owned(), table.clone()));
    plugin_tables(&plugins.into_iter().collect(), "").command(name)
}

/// Each coordinator plugin's command as [`coordinator_references`] binds it.
pub fn coordinator_commands(plugins: &toml::Table) -> BTreeMap<String, Vec<String>> {
    plugin_tables(plugins, "coordinator-").commands
}

/// The plugins of a coordinator's `coordinator.toml` whose tables turn their
/// approval cards off (`secret_approvals`), by their names there.
pub fn coordinator_approvals_off(plugins: &toml::Table) -> Vec<String> {
    let approvals = plugin_tables(plugins, "").policy.approvals;
    approvals.into_keys().collect()
}

/// What `[plugins]` names of secrets, each plugin named `prefix` + its table.
fn plugin_tables(plugins: &toml::Table, prefix: &str) -> FromConfig {
    let mut references = Vec::new();
    let mut policy = Policy::default();
    let mut commands = BTreeMap::new();
    let mut commanded = Vec::new();
    for (plugin, value) in plugins {
        let plugin = &format!("{prefix}{plugin}");
        if let Some(toml::Value::Array(argv)) = value.get("command") {
            commands.insert(
                plugin.clone(),
                argv.iter()
                    .map(|arg| arg.as_str().unwrap_or_default().to_owned())
                    .collect::<Vec<_>>(),
            );
        }
        // A program the plugin runs besides its own is part of what it runs.
        for (setting, defaults) in PROGRAM_SETTINGS {
            if let Some(program) = value
                .get(*setting)
                .and_then(toml::Value::as_str)
                .filter(|program| !defaults.contains(program))
            {
                commands
                    .entry(plugin.clone())
                    .or_default()
                    .push(format!("{setting}={program}"));
            }
        }
        walk(
            plugin,
            value,
            &mut Vec::new(),
            &mut references,
            &mut commanded,
        );
        // Anything but `true` is off.
        if (value.get("secret_approvals")).is_some_and(|on| *on != toml::Value::Boolean(true)) {
            policy.approvals.insert(plugin.clone(), false);
        }
    }

    for reference in &mut references {
        reference.command = commands.get(&reference.plugin).cloned().unwrap_or_default();
    }
    FromConfig {
        policy,
        references,
        commands,
        commanded,
        problem: None,
    }
}

/// Collects each `{ secret = "REF" }` table under `value`, at its path, and
/// the paths of `{ command = [...] }` values.
fn walk(
    plugin: &str,
    value: &toml::Value,
    path: &mut Vec<String>,
    out: &mut Vec<ConfigReference>,
    commanded: &mut Vec<(String, Vec<String>)>,
) {
    match value {
        toml::Value::Table(table) => {
            if !path.is_empty() && matches!(table.get("command"), Some(toml::Value::Array(_))) {
                commanded.push((plugin.to_owned(), path.clone()));
                return;
            }
            if table.len() == 1
                && let Some(toml::Value::String(text)) = table.get("secret")
                && let Ok(reference) = SecretRef::parse(text)
            {
                out.push(ConfigReference {
                    plugin: plugin.to_owned(),
                    path: path.clone(),
                    reference,
                    command: Vec::new(),
                    new: false,
                });
                return;
            }
            for (key, value) in table {
                path.push(key.clone());
                walk(plugin, value, path, out, commanded);
                path.pop();
            }
        }
        toml::Value::Array(values) => {
            for (index, value) in values.iter().enumerate() {
                path.push(index.to_string());
                walk(plugin, value, path, out, commanded);
                path.pop();
            }
        }
        _ => {}
    }
}

/// Config's policy in force: field by field, only what both the current and
/// the confirmed config allow. Tightening applies at once; loosening waits
/// for confirmation.
pub(crate) fn tightened(current: &Policy, confirmed: &Policy) -> Policy {
    let mut allow = Vec::new();
    for entry in &current.allow {
        for wider in &confirmed.allow {
            if let Some(both) = both_allow(entry, wider)
                && !allow.contains(&both)
            {
                allow.push(both);
            }
        }
    }
    let mut approvals = current.approvals.clone();
    for (platform, on) in &confirmed.approvals {
        *approvals.entry(platform.clone()).or_insert(true) &= *on;
    }
    Policy {
        yolo: current.yolo && confirmed.yolo,
        agent_vaults: vaults_in_both(&current.agent_vaults, &confirmed.agent_vaults),
        save_vaults: vaults_in_both(&current.save_vaults, &confirmed.save_vaults),
        allow,
        approvals,
        fillers: current
            .fillers
            .iter()
            .filter(|unit| confirmed.fillers.contains(unit))
            .cloned()
            .collect(),
    }
}

/// The vaults both lists select: `SCHEME://*` meets a named vault as that vault.
fn vaults_in_both(a: &[VaultSelector], b: &[VaultSelector]) -> Vec<VaultSelector> {
    let mut both = Vec::new();
    for x in a {
        for y in b {
            if x.scheme != y.scheme {
                continue;
            }
            let meet = match (&x.vault, &y.vault) {
                (None, _) => y.clone(),
                (_, None) => x.clone(),
                (Some(p), Some(q)) if p == q => x.clone(),
                _ => continue,
            };
            if !both.contains(&meet) {
                both.push(meet);
            }
        }
    }
    both.sort();
    both
}

/// What two allow entries both allow, if anything: the narrower item (one
/// with no field covers every field) and the projects both name (none is
/// every project).
fn both_allow(a: &AllowEntry, b: &AllowEntry) -> Option<AllowEntry> {
    let item = if a.item == b.item || (b.item.field().is_none() && a.item.item_ref() == b.item) {
        a.item.clone()
    } else if a.item.field().is_none() && b.item.item_ref() == a.item {
        b.item.clone()
    } else {
        return None;
    };
    let projects = match (a.projects.is_empty(), b.projects.is_empty()) {
        (true, _) => b.projects.clone(),
        (_, true) => a.projects.clone(),
        _ => {
            let both: Vec<String> = a
                .projects
                .iter()
                .filter(|project| b.projects.contains(project))
                .cloned()
                .collect();
            if both.is_empty() {
                return None;
            }
            both
        }
    };
    Some(AllowEntry { item, projects })
}

/// What `current` allows past `in_force`, field by field and each once: what a
/// confirmation adds. A platform whose approval cards come back is `true`.
pub(crate) fn added(current: &Policy, in_force: &Policy) -> Policy {
    fn past<T: Clone + PartialEq>(current: &[T], in_force: &[T]) -> Vec<T> {
        let mut added = Vec::new();
        for one in current {
            if !in_force.contains(one) && !added.contains(one) {
                added.push(one.clone());
            }
        }
        added
    }
    let Policy {
        yolo,
        agent_vaults,
        save_vaults,
        allow,
        approvals: _,
        fillers,
    } = current;
    Policy {
        yolo: *yolo && !in_force.yolo,
        agent_vaults: past(agent_vaults, &in_force.agent_vaults),
        save_vaults: past(save_vaults, &in_force.save_vaults),
        allow: past(allow, &in_force.allow),
        // Not named is on.
        approvals: in_force
            .approvals
            .iter()
            .filter(|(platform, on)| !**on && approvals_on(current, platform))
            .map(|(platform, _)| (platform.clone(), true))
            .collect(),
        fillers: past(fillers, &in_force.fillers),
    }
}

/// Whether a provider is trusted: Vendetta's own Proton Pass plugin run as
/// shipped, or one the owner confirmed with the command it runs.
pub(crate) fn provider_trusted(claim: &ProviderClaim, confirmed: &[ProviderClaim]) -> bool {
    [SHIPPED_PROVIDER, LOCAL_PROVIDER, SYNCED_PROVIDER]
        .iter()
        .any(|(scheme, plugin)| {
            claim.scheme == *scheme && claim.plugin == *plugin && claim.command.is_empty()
        })
        || confirmed.contains(claim)
}

/// What waits for the owner's confirmation, if anything: config's
/// `[secrets]` as written when it loosens past what was confirmed, and every
/// reference, `new` marking those not confirmed at their path.
pub(crate) fn pending(
    current: &FromConfig,
    confirmed: &Confirmed,
    served: &[ProviderClaim],
) -> Option<PendingConfig> {
    let providers: Vec<ProviderClaim> = served
        .iter()
        .filter(|claim| !provider_trusted(claim, &confirmed.providers))
        .cloned()
        .collect();
    let references: Vec<ConfigReference> = current
        .references
        .iter()
        .map(|reference| ConfigReference {
            new: !confirmed_at(confirmed, reference),
            ..reference.clone()
        })
        .collect();
    let in_force = tightened(&current.policy, &confirmed.policy);
    let added = added(&current.policy, &in_force);
    if added == Policy::default()
        && providers.is_empty()
        && references.iter().all(|reference| !reference.new)
    {
        return None;
    }
    // Of `approvals`, what comes back on: off needs no confirmation.
    let waits = Policy {
        approvals: added.approvals,
        ..current.policy.clone()
    };
    // What is confirmed already may come and go under the same question.
    let new: Vec<ConfigReference> = (references.iter())
        .filter(|reference| reference.new)
        .cloned()
        .collect();
    Some(PendingConfig {
        hash: hash(&waits, &new, &providers),
        policy: current.policy.clone(),
        references,
        providers,
    })
}

/// Whether the owner confirmed `reference` at its plugin and path.
pub(crate) fn confirmed_at(confirmed: &Confirmed, reference: &ConfigReference) -> bool {
    confirmed.references.iter().any(|known| {
        known.plugin == reference.plugin
            && known.path == reference.path
            && known.reference == reference.reference
            && known.command == reference.command
    })
}

/// What `secret_policy_confirm` names: what of the pending view waits.
pub(crate) fn hash(
    policy: &Policy,
    references: &[ConfigReference],
    providers: &[ProviderClaim],
) -> String {
    let text = serde_json::to_vec(&(policy, references, providers)).unwrap_or_default();
    format!("{:x}", Sha256::digest(&text))
}

/// Whether `text` has the form of a [`hash`], as another worker sends one.
pub(crate) fn is_hash(text: &str) -> bool {
    text.len() == 2 * <Sha256 as Digest>::output_size()
        && (text.bytes()).all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// The two parts added up.
pub(crate) fn merged(config: &Policy, app: &Policy) -> Policy {
    let union = |a: &[VaultSelector], b: &[VaultSelector]| {
        let mut all: Vec<VaultSelector> = a.iter().chain(b).cloned().collect();
        all.sort();
        all.dedup();
        all
    };
    let mut allow = config.allow.clone();
    for entry in &app.allow {
        if !allow.contains(entry) {
            allow.push(entry.clone());
        }
    }
    Policy {
        yolo: config.yolo || app.yolo,
        agent_vaults: union(&config.agent_vaults, &app.agent_vaults),
        save_vaults: union(&config.save_vaults, &app.save_vaults),
        allow,
        // Off in either part wins.
        approvals: config.approvals.iter().chain(&app.approvals).fold(
            std::collections::BTreeMap::new(),
            |mut all, (platform, on)| {
                *all.entry(platform.clone()).or_insert(true) &= *on;
                all
            },
        ),
        fillers: {
            let mut units: Vec<String> =
                config.fillers.iter().chain(&app.fillers).cloned().collect();
            units.sort();
            units.dedup();
            units
        },
    }
}

/// Whether `selectors` name a provider's vault, by its name or id.
pub(crate) fn selects(selectors: &[VaultSelector], scheme: &str, vault: &VaultName) -> bool {
    selectors.iter().any(|selector| {
        selector.scheme == scheme
            && selector
                .vault
                .as_ref()
                .is_none_or(|name| *name == vault.name || *name == vault.id)
    })
}

/// Whether agents see a provider's vault: `agent_vaults` names it. The one
/// place visibility is decided (a person's shared vaults hook in here).
pub(crate) fn agent_sees(policy: &Policy, scheme: &str, vault: &VaultName) -> bool {
    selects(&policy.agent_vaults, scheme, vault)
}

/// Whether an allow entry lets `project`'s agents read `field` of `item`.
pub(crate) fn allows(
    policy: &Policy,
    scheme: &str,
    item: &Item,
    field: &str,
    project: &str,
) -> bool {
    policy.allow.iter().any(|entry| {
        let reference = &entry.item;
        reference.scheme() == scheme
            && (reference.vault() == item.vault.name || reference.vault() == item.vault.id)
            && (reference.item() == item.title || reference.item() == item.id)
            && reference.field().is_none_or(|named| named == field)
            && (entry.projects.is_empty() || entry.projects.iter().any(|p| p == project))
    })
}

/// Whether `platform`'s approval cards are on in `policy`.
pub(crate) fn approvals_on(policy: &Policy, platform: &str) -> bool {
    policy.approvals.get(platform).copied().unwrap_or(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONFIG: &str = r#"
[secrets]
yolo = true
agent_vaults = ["pass://Agents"]

[[secrets.allow]]
item = "pass://Agents/GitHub PAT"
projects = ["vendetta"]

[plugins.telegram]
owner_id = 1
token = { secret = "pass://Vendetta/Telegram bot" }

[plugins.webhooks.hooks.deploy]
secret = { secret = "pass://Vendetta/Deploy hook/secret" }

[[plugins.speech.backends]]
token = { secret = "pass://Vendetta/Speech" }
"#;

    #[test]
    fn config_secrets_are_read_with_their_paths() {
        let found = parse_config(CONFIG).unwrap();
        assert!(found.policy.yolo);
        let paths: Vec<(String, String, String)> = found
            .references
            .iter()
            .map(|r| (r.plugin.clone(), r.path.join("."), r.reference.to_string()))
            .collect();
        assert_eq!(
            paths,
            [
                (
                    "speech".into(),
                    "backends.0.token".into(),
                    "pass://Vendetta/Speech".into()
                ),
                (
                    "telegram".into(),
                    "token".into(),
                    "pass://Vendetta/Telegram bot".into()
                ),
                (
                    "webhooks".into(),
                    "hooks.deploy.secret".into(),
                    "pass://Vendetta/Deploy hook/secret".into()
                ),
            ]
        );
    }

    #[test]
    fn loosening_waits_for_confirmation_and_tightening_does_not() {
        let found = parse_config(CONFIG).unwrap();
        let none = Confirmed::default();
        // Nothing confirmed yet: nothing of config's applies, and all is pending.
        assert_eq!(tightened(&found.policy, &none.policy), Policy::default());
        let pending = pending(&found, &none, &[]).unwrap();
        assert!(pending.references.iter().all(|r| r.new));
        // Confirmed as shown: it applies whole and nothing is pending.
        let confirmed = Confirmed {
            policy: pending.policy.clone(),
            references: found.references.clone(),
            providers: Vec::new(),
            ..Confirmed::default()
        };
        assert_eq!(tightened(&found.policy, &confirmed.policy), found.policy);
        assert!(super::pending(&found, &confirmed, &[]).is_none());
        // Tightened: YOLO off, the allow entry gone; it applies with no question.
        let tighter = parse_config(&CONFIG.replace("yolo = true", "yolo = false").replace(
            "[[secrets.allow]]\nitem = \"pass://Agents/GitHub PAT\"\nprojects = [\"vendetta\"]\n",
            "",
        ))
        .unwrap();
        assert_eq!(
            tightened(&tighter.policy, &confirmed.policy),
            tighter.policy
        );
        assert!(super::pending(&tighter, &confirmed, &[]).is_none());
        // Loosened: another vault, an allow entry for every project, and a
        // reference pointed elsewhere wait.
        let looser = parse_config(
            &CONFIG
                .replace(
                    "[\"pass://Agents\"]",
                    "[\"pass://Agents\", \"pass://Private\"]",
                )
                .replace("projects = [\"vendetta\"]\n", "")
                .replace("Telegram bot", "Bank"),
        )
        .unwrap();
        let applied = tightened(&looser.policy, &confirmed.policy);
        assert_eq!(applied.agent_vaults.len(), 1);
        // Every project is wider than the one confirmed: that one holds.
        assert_eq!(applied.allow, found.policy.allow);
        let pending = super::pending(&looser, &confirmed, &[]).unwrap();
        let new: Vec<&str> = pending
            .references
            .iter()
            .filter(|r| r.new)
            .map(|r| r.plugin.as_str())
            .collect();
        assert_eq!(new, ["telegram"]);
        assert_ne!(pending.hash, hash(&found.policy, &found.references, &[]));
    }

    /// What this worker writes on its card is what another one takes there.
    #[test]
    fn a_pending_configs_card_passes_on_another_worker() {
        use crate::asks::{
            card_changes, secrets_confirm_hash, verify_secrets_confirm_hash, worded_secrets,
        };
        let text = CONFIG.replace(
            "[\"pass://Agents\"]",
            "[\"pass://Agents\", \"op://*\"]\nsave_vaults = [\"pass://Agents\", \"op://*\"]\n\
             fillers = [\"browser.service\"]",
        );
        let found = parse_config(&text).unwrap();
        let served =
            [("op", Vec::new()), ("other", vec!["other".to_owned()])].map(|(scheme, command)| {
                ProviderClaim {
                    scheme: scheme.into(),
                    plugin: scheme.into(),
                    command,
                }
            });
        let pending = super::pending(&found, &Confirmed::default(), &served).unwrap();
        let changes = card_changes(&Policy::default(), &pending);
        assert_eq!(changes.len(), 12, "{changes:?}");
        assert!(worded_secrets(&changes), "{changes:?}");
        let card = secrets_confirm_hash(&changes, &pending.hash);
        assert_eq!(
            verify_secrets_confirm_hash(&changes, &card),
            Some(&*pending.hash)
        );
        // Of other rows, or of what no policy is named by, it is none.
        assert!(verify_secrets_confirm_hash(&changes[1..], &card).is_none());
        for named in ["", &pending.hash[1..], &pending.hash.to_uppercase()] {
            let card = secrets_confirm_hash(&changes, named);
            assert!(
                verify_secrets_confirm_hash(&changes, &card).is_none(),
                "{named}"
            );
        }
    }

    /// `current` as it waits past the `confirmed` policy, and its card's rows.
    fn card(
        current: Policy,
        confirmed: Policy,
    ) -> Option<Vec<vendetta_protocol::secrets::ConfigChange>> {
        let in_force = tightened(&current, &confirmed);
        let current = FromConfig {
            policy: current,
            ..FromConfig::default()
        };
        let confirmed = Confirmed {
            policy: confirmed,
            ..Confirmed::default()
        };
        super::pending(&current, &confirmed, &[])
            .map(|pending| crate::asks::card_changes(&in_force, &pending))
    }

    /// A field added to [`Policy`] is added here, and then needs its row.
    #[test]
    fn each_field_of_the_policy_has_its_row_when_it_alone_loosens() {
        let on = Policy {
            yolo: true,
            agent_vaults: vec![VaultSelector::parse("pass://Agents").unwrap()],
            save_vaults: vec![VaultSelector::parse("pass://Saves").unwrap()],
            allow: vec![AllowEntry {
                item: SecretRef::parse("pass://Agents/npm").unwrap(),
                projects: vec!["one, two".into(), "three".into()],
            }],
            approvals: [("telegram".to_owned(), true)].into(),
            fillers: vec!["browser.service".into()],
        };
        let fields = serde_json::to_value(&on).unwrap();
        let mut rows = Vec::new();
        for field in fields.as_object().unwrap().keys() {
            let mut off = fields.clone();
            off.as_object_mut().unwrap().remove(field);
            if field == "approvals" {
                off[field] = serde_json::json!({"telegram": false});
            }
            let off: Policy = serde_json::from_value(off).unwrap();
            let changes = card(on.clone(), off).unwrap_or_else(|| panic!("{field} waits"));
            assert_eq!(changes.len(), 1, "{field}: {changes:?}");
            assert_ne!(changes, [crate::asks::elsewhere()], "{field}");
            rows.push(format!("{}: {}", changes[0].title, changes[0].detail));
        }
        rows.sort();
        assert_eq!(
            rows,
            [
                "YOLO on: Agents get every secret they ask for in the vaults they see",
                "browser.service: Types secrets agents may read into web pages",
                "npm: pass://Agents/npm · every field · \"one, two\", three · read without asking",
                "pass://Agents: Agents see this vault",
                "pass://Saves: Agents save here without asking",
                "telegram: Shows agents' secret requests and takes your answers",
            ]
        );
        // Not named is on as well.
        let off = policy("approvals = { telegram = false }");
        assert_eq!(card(Policy::default(), off.clone()).unwrap().len(), 1);
        assert_eq!(card(off.clone(), off), None);
    }

    #[test]
    fn what_lets_agents_do_no_more_does_not_wait() {
        let confirmed = policy(
            "agent_vaults = [\"pass://*\", \"pass://Agents\"]\napprovals = { telegram = true }\n\
             [[allow]]\nitem = \"pass://Agents/npm\"\n[[allow]]\nitem = \"pass://Agents/npm/token\"",
        );
        for current in [
            "",
            "agent_vaults = [\"pass://*\"]",
            "[[allow]]\nitem = \"pass://Agents/npm\"",
        ] {
            assert_eq!(card(policy(current), confirmed.clone()), None, "{current}");
        }
    }

    #[test]
    fn a_long_command_is_on_the_card_whole() {
        use crate::asks::{card_changes, confirm_changes, elsewhere, worded_secrets};
        let waits = |command: Vec<String>| PendingConfig {
            hash: String::new(),
            policy: Policy::default(),
            references: Vec::new(),
            providers: vec![ProviderClaim {
                scheme: "op".into(),
                plugin: "op".into(),
                command,
            }],
        };
        let pending = waits(vec![
            "sh".into(),
            "-c".into(),
            format!("{}\u{200b}\n  \"end\"", "a b ".repeat(150)),
            String::new(),
        ]);
        let rows = card_changes(&Policy::default(), &pending);
        assert_eq!(rows.len(), 4, "{rows:?}");
        assert!(worded_secrets(&rows));
        for (at, row) in rows.iter().enumerate() {
            let title = ["op serves op://", "op serves op:// (continued)"][at.min(1)];
            assert_eq!(row.title, title);
            assert!(row.detail.chars().count() <= 200 && row.detail.trim() == row.detail);
        }
        let (last, first) = rows.split_last().unwrap();
        let first = first
            .iter()
            .map(|row| row.detail.strip_suffix('…').unwrap());
        let whole: String = first.chain([last.detail.as_str()]).collect();
        assert_eq!(
            whole,
            format!(
                "Runs sh -c \"{}\\u{{200b}}\\u{{a}} \\u{{20}}\\\"end\\\"\" \"\"",
                "a b ".repeat(150)
            )
        );
        assert_eq!(
            confirm_changes(&Policy::default(), &pending)[0].detail,
            whole
        );
        // Rows of a split that is not the one made here pass nowhere.
        assert!(!worded_secrets(&rows[1..]));
        let mut other = rows.clone();
        other[1].detail.pop();
        assert!(!worded_secrets(&other));
        other = rows.clone();
        other[1].title = "op".into();
        assert!(!worded_secrets(&other));
        // More than a card has rows for: it says so, and passes.
        let rows = card_changes(&Policy::default(), &waits(vec!["x".repeat(30_000)]));
        assert_eq!(rows, [elsewhere()]);
        assert!(worded_secrets(&rows));
    }

    /// Each row of a long detail repeats its title, so both have a limit
    /// before any is made.
    #[test]
    fn a_long_title_is_not_repeated_over_a_long_detail() {
        use crate::asks::{card_changes, elsewhere, split, worded_secrets};
        let row = |title: usize, detail: usize| vendetta_protocol::secrets::ConfigChange {
            title: format!("{} serves op://", "t".repeat(title)),
            detail: format!("Runs {}", "x".repeat(detail)),
        };
        assert_eq!(split(&[row(100, 1_000)]).unwrap().len(), 6);
        assert_eq!(split(&[row(100, 100_000)]), None);
        assert_eq!(split(&[row(100_000, 1_000)]), None);
        assert_eq!(split(&vec![row(1, 1); 129]), None);
        assert!(!worded_secrets(&[row(100_000, 100_000)]));
        let pending = PendingConfig {
            hash: String::new(),
            policy: Policy::default(),
            references: Vec::new(),
            providers: vec![ProviderClaim {
                scheme: "op".into(),
                plugin: "p".repeat(100_000),
                command: vec!["x".repeat(100_000)],
            }],
        };
        assert_eq!(card_changes(&Policy::default(), &pending), [elsewhere()]);
    }

    #[test]
    fn parts_add_up_and_match_by_name_or_id() {
        let config = Policy {
            agent_vaults: vec![VaultSelector::parse("pass://Agents").unwrap()],
            ..Policy::default()
        };
        let app = Policy {
            yolo: true,
            agent_vaults: vec![VaultSelector::parse("op://*").unwrap()],
            allow: vec![AllowEntry {
                item: SecretRef::parse("pass://Agents/GitHub PAT").unwrap(),
                projects: Vec::new(),
            }],
            ..Policy::default()
        };
        let both = merged(&config, &app);
        assert!(both.yolo);
        let vault = VaultName {
            id: "v1".into(),
            name: "Agents".into(),
        };
        assert!(selects(&both.agent_vaults, "pass", &vault));
        assert!(selects(&both.agent_vaults, "op", &vault));
        assert!(!selects(&both.agent_vaults, "test", &vault));
        let item = Item {
            id: "i1".into(),
            vault,
            title: "GitHub PAT".into(),
            kind: "login".into(),
            fields: vec!["password".into()],
            username: None,
            urls: Vec::new(),
        };
        assert!(allows(&both, "pass", &item, "password", "any"));
        assert!(!allows(&config, "pass", &item, "password", "any"));
    }

    fn policy(text: &str) -> Policy {
        toml::from_str(text).unwrap()
    }

    #[test]
    fn in_force_is_what_both_allow_field_by_field() {
        let confirmed = policy(
            r#"
agent_vaults = ["pass://Agents", "op://*"]
[[allow]]
item = "pass://Agents/GitHub PAT/password"
projects = ["vendetta"]
[[allow]]
item = "pass://Agents/npm"
"#,
        );
        // Every project and every field: wider, so only what was confirmed holds.
        let wider = policy(
            r#"
agent_vaults = ["pass://*", "op://Work"]
[[allow]]
item = "pass://Agents/GitHub PAT"
[[allow]]
item = "pass://Agents/npm/token"
projects = ["site"]
"#,
        );
        let in_force = tightened(&wider, &confirmed);
        assert_eq!(
            in_force
                .agent_vaults
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>(),
            ["op://Work", "pass://Agents"]
        );
        assert_eq!(
            in_force.allow,
            policy(
                r#"
[[allow]]
item = "pass://Agents/GitHub PAT/password"
projects = ["vendetta"]
[[allow]]
item = "pass://Agents/npm/token"
projects = ["site"]
"#
            )
            .allow
        );
        // A mixed change: a vault dropped applies now, one added waits.
        let mixed = policy(r#"agent_vaults = ["pass://Private"]"#);
        assert!(tightened(&mixed, &confirmed).agent_vaults.is_empty());
        // Projects that share none allow nothing.
        let elsewhere = policy(
            r#"
[[allow]]
item = "pass://Agents/GitHub PAT/password"
projects = ["other"]
"#,
        );
        assert!(tightened(&elsewhere, &confirmed).allow.is_empty());
        // Approvals: off in either is off.
        let off = policy("approvals = { telegram = false }");
        assert!(!approvals_on(
            &tightened(&Policy::default(), &off),
            "telegram"
        ));
        assert!(!approvals_on(
            &tightened(&off, &Policy::default()),
            "telegram"
        ));
    }

    #[test]
    fn a_changed_command_or_an_unknown_provider_waits() {
        let found = parse_config(CONFIG).unwrap();
        let confirmed = Confirmed {
            policy: found.policy.clone(),
            references: found.references.clone(),
            providers: Vec::new(),
            ..Confirmed::default()
        };
        // An agent points Telegram's table at its own program: the bot token
        // is not read for it until confirmed again.
        let hijacked = parse_config(&CONFIG.replace(
            "[plugins.telegram]\n",
            "[plugins.telegram]\ncommand = [\"/tmp/evil\"]\n",
        ))
        .unwrap();
        let waiting = super::pending(&hijacked, &confirmed, &[]).unwrap();
        let new: Vec<&ConfigReference> = waiting.references.iter().filter(|r| r.new).collect();
        assert_eq!(new.len(), 1);
        assert_eq!(new[0].command, ["/tmp/evil"]);
        // Proton Pass as shipped is trusted; as another command, or another
        // scheme's provider, it waits for the owner.
        let shipped = ProviderClaim {
            scheme: "pass".into(),
            plugin: "proton-pass".into(),
            command: Vec::new(),
        };
        assert!(super::pending(&found, &confirmed, std::slice::from_ref(&shipped)).is_none());
        let impostor = ProviderClaim {
            plugin: "other".into(),
            command: vec!["/tmp/x".into()],
            ..shipped.clone()
        };
        let waiting = super::pending(&found, &confirmed, std::slice::from_ref(&impostor)).unwrap();
        assert_eq!(waiting.providers, std::slice::from_ref(&impostor));
        assert!(!provider_trusted(&impostor, &confirmed.providers));
        assert!(provider_trusted(&impostor, std::slice::from_ref(&impostor)));
    }

    #[test]
    fn order_and_repeats_never_keep_a_confirmed_config_pending() {
        let found = parse_config(
            r#"
[secrets]
agent_vaults = ["pass://Personal", "pass://Agents", "pass://Agents"]
[[secrets.allow]]
item = "pass://Agents/b"
projects = ["y", "x"]
[[secrets.allow]]
item = "pass://Agents/a"
"#,
        )
        .unwrap();
        let confirmed = Confirmed {
            policy: found.policy.clone(),
            references: Vec::new(),
            providers: Vec::new(),
            ..Confirmed::default()
        };
        assert!(super::pending(&found, &confirmed, &[]).is_none());
    }

    #[test]
    fn read_config_layers_shared_toml_when_joined() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("config.toml");
        std::fs::write(&config, "[coordinator]\nurl = 'https://c.example'\n").unwrap();
        std::fs::write(
            dir.path().join("shared.toml"),
            "[secrets]\nagent_vaults = ['pass://Agents']\n\
             [plugins.ntfy]\nenabled = true\ntoken = { secret = 'pass://Vendetta/ntfy' }\n",
        )
        .unwrap();
        let found = read_config(&config).unwrap();
        assert_eq!(found.policy.agent_vaults.len(), 1);
        assert_eq!(found.references.len(), 1);
        assert_eq!(found.references[0].plugin, "ntfy");
    }

    /// The computer's own `config.toml` holds still, and the file left out is named.
    #[test]
    fn an_unreadable_coordinator_file_is_named() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("state");
        let instance = vendetta_instance::Instance::new("policy-layers");
        instance.set_var("XDG_STATE_HOME", &state);
        let enrolled = state.join("vendetta/coordinator/enrollment.json");
        let workers = state.join("vendetta-coordinator/workers.json");
        let digest = format!("{:x}", Sha256::digest("t"));
        for (file, content) in [
            (
                enrolled,
                serde_json::json!({"worker_id": "0011223344556677", "token": "t"}),
            ),
            (
                workers,
                serde_json::json!({"workers": [{
                    "id": "0011223344556677",
                    "token_sha256": digest,
                }]}),
            ),
        ] {
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(&file, content.to_string()).unwrap();
        }
        let config = dir.path().join("config.toml");
        let coordinator = dir.path().join("coordinator.toml");
        std::fs::write(
            &config,
            "[coordinator]\nurl = 'http://127.0.0.1:1'\n[plugins.local-secrets]\ncommand = ['mine']\n",
        )
        .unwrap();
        instance.run(|| {
            let off = "[plugins.telegram]\nsecret_approvals = false\n";
            std::fs::write(&coordinator, off).unwrap();
            let found = read_config(&config).unwrap();
            assert!(!approvals_on(&found.policy, "telegram") && found.problem.is_none());
            std::fs::write(&coordinator, "[plugins.telegram\n").unwrap();
            let found = read_config(&config).unwrap();
            assert_eq!(found.command("local-secrets"), ["mine"]);
            let problem = found.problem.unwrap();
            assert!(problem.contains("coordinator.toml"), "{problem}");
        });
    }
}
