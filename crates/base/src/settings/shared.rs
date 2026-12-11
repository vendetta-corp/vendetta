//! The coordinator's shared layer: which keys it may set (the registry),
//! which take only a `pass://` reference there, and its checks.

use anyhow::{Result, bail, ensure};

/// How a key may come from the shared layer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sharing {
    /// The coordinator may set it for every worker; a worker's own wins.
    Shared,
    /// Only the coordinator sets it while the worker is joined (`[[placement]]`).
    Enforced,
    /// This worker's alone: paths, sockets, devices, runtimes, its own identity.
    HostOnly,
}

/// The keys the shared layer may set, as dotted patterns, `*` any one name;
/// a pattern covers every key below it. Unlisted keys are host-only.
pub const SHARED: &[&str] = &[
    "icons",
    "tui",
    "notifications",
    "schedules.keep_finished",
    "auto_delete",
    "teams",
    "harnesses.default",
    "harnesses.restart_stale_when_idle",
    "harnesses.resume_after_limit",
    "harnesses.*.models",
    "harnesses.*.login",
    "harnesses.*.logins",
    "launch.terminal",
    "claude.login",
    "workflows",
    "plugins",
];

/// Keys under [`SHARED`] that stay host-only: a host name, a local folder,
/// and a plugin's program, sockets, addresses, devices, and files.
pub const HOST_ONLY: &[&str] = &[
    "notifications.label",
    "workflows.*.path",
    "plugins.*.command",
    "plugins.*.commands",
    "plugins.*.args",
    "plugins.*.env",
    "plugins.*.socket",
    "plugins.*.listen",
    "plugins.*.public_url",
    "plugins.*.path",
    "plugins.*.dir",
    "plugins.*.directory",
    "plugins.*.file",
    "plugins.*.device",
    "plugins.*.input",
    "plugins.*.output",
    "plugins.*.monitor",
    "plugins.*.monitors",
];

/// A plugin key named like a local resource (`*_path`, `*_dir`, `*_file`,
/// `*_socket`, `*_device`, `*_command`, `*_program`) is host-only too.
const LOCAL_SUFFIXES: &[&str] = &[
    "_path", "_dir", "_file", "_socket", "_device", "_command", "_program",
];

/// Names of keys that hold a credential: in the shared layer they take only
/// a `pass://` reference.
const SECRET_NAMES: &[&str] = &["token", "secret", "password", "api_key", "key"];

fn matches(pattern: &str, path: &[&str]) -> bool {
    let pattern: Vec<&str> = pattern.split('.').collect();
    pattern.len() <= path.len()
        && pattern
            .iter()
            .zip(path)
            .all(|(want, have)| *want == "*" || want == have)
}

/// How the key at `path` (its dotted parts) may come from the shared layer.
pub fn sharing(path: &[&str]) -> Sharing {
    if path
        .first()
        .is_some_and(|first| vendetta_protocol::config::ENFORCED.contains(first))
    {
        return Sharing::Enforced;
    }
    if HOST_ONLY.iter().any(|pattern| matches(pattern, path)) {
        return Sharing::HostOnly;
    }
    if path.first() == Some(&"plugins")
        && path.len() > 2
        && path[2..]
            .iter()
            .any(|part| LOCAL_SUFFIXES.iter().any(|suffix| part.ends_with(suffix)))
    {
        return Sharing::HostOnly;
    }
    if SHARED.iter().any(|pattern| matches(pattern, path)) {
        Sharing::Shared
    } else {
        Sharing::HostOnly
    }
}

/// Whether some key at or below the table at `path` is shared: a table
/// partly shared, as `[harnesses.NAME]`.
pub fn partly_shared(path: &[&str]) -> bool {
    SHARED.iter().any(|pattern| {
        let pattern: Vec<&str> = pattern.split('.').collect();
        pattern.len() > path.len()
            && pattern
                .iter()
                .zip(path)
                .all(|(want, have)| *want == "*" || want == have)
    })
}

/// Whether the key at `path` holds a credential.
pub fn secret(path: &[&str]) -> bool {
    path.iter().any(|part| {
        SECRET_NAMES
            .iter()
            .any(|name| part == name || part.ends_with(&format!("_{name}")))
    })
}

/// Each leaf of `table` (an array is one) as its dotted path and value.
pub fn leaves<'a>(
    table: &'a toml::Table,
    path: &mut Vec<String>,
    out: &mut Vec<(Vec<String>, &'a toml::Value)>,
) {
    for (key, value) in table {
        path.push(key.clone());
        match value {
            toml::Value::Table(inner) if !inner.is_empty() => leaves(inner, path, out),
            value => out.push((path.clone(), value)),
        }
        path.pop();
    }
}

/// Why the shared layer may not set `value` at `path`; none when it may.
pub fn refusal(path: &[String], value: &toml::Value) -> Option<String> {
    let parts: Vec<&str> = path.iter().map(String::as_str).collect();
    let key = path.join(".");
    match sharing(&parts) {
        Sharing::Enforced => {
            return Some(format!(
                "{key}: [[placement]] is its own entry, not a shared setting"
            ));
        }
        Sharing::HostOnly => {
            return Some(format!("{key} is this worker's own: it is never shared"));
        }
        Sharing::Shared => {}
    }
    if secret(&parts)
        && !value
            .as_str()
            .is_some_and(|text| text.starts_with("pass://"))
    {
        return Some(format!(
            "{key} holds a credential: share a pass:// reference, never its value"
        ));
    }
    None
}

/// `settings`, a shared entry's table, checked whole: every key shareable,
/// every credential a reference, and the table a valid config's.
pub fn check(settings: &toml::Table) -> Result<()> {
    let mut found = Vec::new();
    leaves(settings, &mut Vec::new(), &mut found);
    let refused: Vec<String> = found
        .iter()
        .filter_map(|(path, value)| refusal(path, value))
        .collect();
    if !refused.is_empty() {
        bail!("{}", refused.join("; "));
    }
    let text = toml::to_string(settings)?;
    crate::config::Config::parse(&text, std::path::Path::new("shared settings"))?;
    Ok(())
}

/// `settings` with only what the shared layer may set, and the keys left
/// out, which a worker logs and ignores.
pub fn keep_shareable(settings: &toml::Table) -> (toml::Table, Vec<String>) {
    let mut found = Vec::new();
    leaves(settings, &mut Vec::new(), &mut found);
    let mut kept = toml::Table::new();
    let mut ignored = Vec::new();
    for (path, value) in found {
        if let Some(reason) = refusal(&path, value) {
            ignored.push(reason);
            continue;
        }
        let mut at = &mut kept;
        for part in &path[..path.len() - 1] {
            at = at
                .entry(part.clone())
                .or_insert_with(|| toml::Value::Table(toml::Table::new()))
                .as_table_mut()
                .expect("a leaf's parents are tables");
        }
        at.insert(path[path.len() - 1].clone(), value.clone());
    }
    (kept, ignored)
}

/// A selector of `[[shared]]` and `[[placement]]`: a worker by name, OS, or
/// tag; absent parts match any.
#[derive(
    Clone, Debug, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize, schemars::JsonSchema,
)]
#[serde(default, deny_unknown_fields)]
pub struct On {
    /// A worker by its name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub worker: Option<String>,
    /// The worker's OS: `linux` or `macos`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub os: Option<crate::settings::placement::Os>,
    /// One of the worker's `[worker] tags`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
}

impl On {
    pub fn validate(&self) -> Result<()> {
        for (what, value) in [("worker", &self.worker), ("tag", &self.tag)] {
            if let Some(value) = value {
                ensure!(!value.trim().is_empty(), "on.{what} is empty");
            }
        }
        Ok(())
    }

    /// Whether a worker named `name`, on `os`, tagged `tags`, is selected.
    pub fn selects(&self, name: &str, os: &str, tags: &[String]) -> bool {
        self.worker.as_deref().is_none_or(|worker| worker == name)
            && self.os.is_none_or(|want| want.name() == os)
            && self.tag.as_ref().is_none_or(|tag| tags.contains(tag))
    }
}

/// One `[[shared]]` entry: whom it applies to, and its settings in
/// config.toml's shape.
#[derive(
    Clone, Debug, Default, PartialEq, serde::Deserialize, serde::Serialize, schemars::JsonSchema,
)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    /// The workers it applies to; absent: every joined worker.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on: Option<On>,
    /// The settings, in config.toml's shape.
    #[serde(default)]
    #[schemars(schema_with = "settings_table")]
    pub settings: toml::Table,
}

/// `settings`: config.toml's tables.
fn settings_table(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({"type": "object"})
}

/// The shared layer `entries` give a worker named `name` on `os` tagged
/// `tags`: each selecting entry in order, a later one winning per key.
pub fn resolve(entries: &[Entry], name: &str, os: &str, tags: &[String]) -> toml::Table {
    let mut layer = toml::Table::new();
    for entry in entries {
        if entry
            .on
            .as_ref()
            .is_none_or(|on| on.selects(name, os, tags))
        {
            vendetta_protocol::config::merge(&mut layer, entry.settings.clone());
        }
    }
    layer
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(text: &str) -> toml::Table {
        toml::from_str(text).unwrap()
    }

    #[test]
    fn the_registry_shares_preferences_and_keeps_local_keys() {
        for shared in [
            "icons",
            "auto_delete.after",
            "harnesses.claude.login",
            "harnesses.omp.logins.claude",
            "plugins.telegram.enabled",
            "launch.terminal",
            "workflows.default.enabled",
            "tui.layout",
        ] {
            let parts: Vec<&str> = shared.split('.').collect();
            assert_eq!(sharing(&parts), Sharing::Shared, "{shared}");
        }
        for local in [
            "harnesses.claude.command",
            "launch.window",
            "sandboxes.runtime",
            "coordinator.url",
            "worker.tags",
            "notifications.label",
            "plugins.terminal-tmux.socket",
            "plugins.hud.monitor",
            "plugins.dictation.input_device",
            "workflows.mine.path",
            "vms.dir",
        ] {
            let parts: Vec<&str> = local.split('.').collect();
            assert_eq!(sharing(&parts), Sharing::HostOnly, "{local}");
        }
        assert_eq!(sharing(&["placement"]), Sharing::Enforced);
        assert!(partly_shared(&["harnesses", "*"]));
        assert!(!partly_shared(&["sandboxes"]));
    }

    #[test]
    fn shared_settings_take_shareable_keys_and_credential_references_only() {
        check(&table(
            "[auto_delete]\nenabled = true\n[plugins.ntfy]\ntoken = 'pass://v/i'\n",
        ))
        .unwrap();
        for bad in [
            "[launch]\nwindow = ['kitty']\n",
            "[plugins.ntfy]\ntoken = 'abc'\n",
            "[auto_delete]\nafter = 'soon'\n",
            "placement = []\n",
        ] {
            assert!(check(&table(bad)).is_err(), "{bad}");
        }
        let (kept, ignored) = keep_shareable(&table(
            "icons = 'nerd'\n[launch]\nterminal = 'kitty'\nwindow = ['x']\n",
        ));
        assert_eq!(
            kept,
            table("icons = 'nerd'\n[launch]\nterminal = 'kitty'\n")
        );
        assert_eq!(ignored.len(), 1);
    }

    #[test]
    fn entries_apply_in_order_to_the_workers_they_select() {
        let entries: Vec<Entry> = toml::from_str::<toml::Table>(
            "[[shared]]\nsettings.icons = 'nerd'\nsettings.auto_delete.after = '1d'\n\
             [[shared]]\non = { os = 'macos' }\nsettings.icons = 'text'\n\
             [[shared]]\non = { tag = 'gpu', worker = 'box' }\nsettings.auto_delete.enabled = true\n",
        )
        .unwrap()["shared"]
            .clone()
            .try_into()
            .unwrap();
        assert_eq!(
            resolve(&entries, "arch", "linux", &[]),
            table("icons = 'nerd'\n[auto_delete]\nafter = '1d'\n")
        );
        assert_eq!(
            resolve(&entries, "mac", "macos", &[]),
            table("icons = 'text'\n[auto_delete]\nafter = '1d'\n")
        );
        assert_eq!(
            resolve(&entries, "box", "linux", &["gpu".into()]),
            table("icons = 'nerd'\n[auto_delete]\nafter = '1d'\nenabled = true\n")
        );
        assert!(toml::from_str::<On>("os = 'windows'").is_err());
        assert!(toml::from_str::<On>("kind = 'host'").is_err());
        assert!(
            On {
                tag: Some(" ".into()),
                ..On::default()
            }
            .validate()
            .is_err()
        );
    }
}

/// Where an effective value comes from, as `vendetta config show` and the
/// settings pages say it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Default,
    Coordinator,
    /// The coordinator's, which this worker's own cannot override.
    Enforced,
    Here,
}

impl Source {
    pub fn label(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Coordinator => "coordinator",
            Self::Enforced => "coordinator, enforced",
            Self::Here => "this worker",
        }
    }

    /// As a settings row carries it.
    pub fn wire(self) -> vendetta_protocol::rpc::ui::SettingSource {
        use vendetta_protocol::rpc::ui::SettingSource;
        match self {
            Self::Default => SettingSource::Default,
            Self::Coordinator | Self::Enforced => SettingSource::Coordinator,
            Self::Here => SettingSource::Here,
        }
    }
}

/// A worker's two written layers: its own config.toml, and the shared layer
/// it applies while joined.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Layers {
    pub own: toml::Table,
    pub shared: Option<toml::Table>,
}

/// The value at `path` in `table`, if set.
pub fn lookup<'a>(table: &'a toml::Table, path: &[&str]) -> Option<&'a toml::Value> {
    let (last, parents) = path.split_last()?;
    let mut at = table;
    for part in parents {
        at = at.get(*part)?.as_table()?;
    }
    at.get(*last)
}

impl Layers {
    /// The layers of the config file at `config`; a missing file is empty.
    pub fn read(config: &std::path::Path) -> anyhow::Result<Self> {
        use anyhow::Context;
        let table = |path: &std::path::Path| -> anyhow::Result<Option<toml::Table>> {
            match std::fs::read_to_string(path) {
                Ok(text) => Ok(Some(
                    text.parse()
                        .with_context(|| format!("Parse {}", path.display()))?,
                )),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(error) => Err(error).with_context(|| format!("Read {}", path.display())),
            }
        };
        let own = table(config)?.unwrap_or_default();
        let shared = table(&vendetta_protocol::config::shared_path(config))?
            .filter(|_| own.contains_key("coordinator"));
        Ok(Self { own, shared })
    }

    /// The effective table: own over shared, enforced keys the shared layer's.
    pub fn effective(&self) -> toml::Table {
        vendetta_protocol::config::layered(self.own.clone(), self.shared.clone())
    }

    /// Where the value at `path` comes from.
    pub fn source(&self, path: &[&str]) -> Source {
        let enforced = path
            .first()
            .is_some_and(|first| vendetta_protocol::config::ENFORCED.contains(first));
        if let Some(shared) = &self.shared {
            if enforced {
                return if lookup(shared, path).is_some() {
                    Source::Enforced
                } else {
                    Source::Default
                };
            }
            if lookup(&self.own, path).is_some() {
                return Source::Here;
            }
            if lookup(shared, path).is_some() {
                return Source::Coordinator;
            }
            return Source::Default;
        }
        if lookup(&self.own, path).is_some() {
            Source::Here
        } else {
            Source::Default
        }
    }

    /// Whether the shared layer sets `path`.
    pub fn shared_has(&self, path: &[&str]) -> bool {
        self.shared
            .as_ref()
            .is_some_and(|shared| lookup(shared, path).is_some())
    }
}

#[cfg(test)]
mod source_tests {
    use super::*;

    #[test]
    fn each_value_says_where_it_comes_from() {
        let layers = Layers {
            own: toml::from_str("[coordinator]\nurl = 'x'\n[auto_delete]\nafter = '1d'\n[[placement]]\ndeny = 'a'\n")
                .unwrap(),
            shared: Some(
                toml::from_str("[auto_delete]\nafter = '3d'\nenabled = true\n[[placement]]\ndeny = 'b'\n")
                    .unwrap(),
            ),
        };
        assert_eq!(layers.source(&["auto_delete", "after"]), Source::Here);
        assert_eq!(
            layers.source(&["auto_delete", "enabled"]),
            Source::Coordinator
        );
        assert_eq!(layers.source(&["icons"]), Source::Default);
        assert_eq!(layers.source(&["placement"]), Source::Enforced);
        assert!(layers.shared_has(&["auto_delete", "after"]));
        let alone = Layers {
            shared: None,
            ..layers.clone()
        };
        assert_eq!(alone.source(&["placement"]), Source::Here);
        assert_eq!(alone.source(&["auto_delete", "enabled"]), Source::Default);
    }
}
