//! Which keys of `config.toml` the coordinator's shared layer may set (the
//! registry), which take only a `pass://` reference there, and the layer
//! with only those: what every reader of `shared.toml` applies
//! (`config::layered`). `vendetta_base::settings::shared` checks entries
//! against it. A plugin's own keys are shared by its declaration: a shipped
//! plugin's `x-shared` fields ([`crate::plugin_shared_keys`]), an installed
//! one's manifest `shared` (`install.json`); never a key on the never-list.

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
    // Every plugin's; its own keys are its declaration's ([`Registry`]).
    "plugins.*.enabled",
    "plugins.*.secret_approvals",
    "plugins.*.source",
    "plugins.*.commit",
];

/// Keys under [`SHARED`] that stay host-only: a host name and a local folder.
pub const HOST_ONLY: &[&str] = &["notifications.label", "workflows.*.path"];

/// Names of keys that hold a credential: in the shared layer they take only
/// a `pass://` reference.
const SECRET_NAMES: &[&str] = &["token", "secret", "password", "api_key", "key"];

/// Names of a plugin's keys that are never shared, whatever it declares:
/// its program, and what names a path, file, folder, device, monitor, or
/// socket of this host; matched within a name too.
const NEVER_WITHIN: &[&str] = &["path", "file", "dir", "device", "monitor", "socket"];
/// Names of a plugin's keys that are never shared, matched whole.
const NEVER: &[&str] = &["command", "executable", "binary", "vault"];

/// The keys of a `[plugins.NAME]` table the core reads (its manifest, for a
/// plugin Vendetta does not ship): never shared, but for [`SHARED`]'s.
pub const PLUGIN_CORE_KEYS: &[&str] = &[
    "command",
    "enabled",
    "source",
    "commit",
    "host_only",
    "delivers_alerts",
    "exposes",
    "proxies",
    "shares_tools",
    "proxies_git",
    "draws_pictures",
    "serves_apps",
    "approves_secrets",
    "live_keys",
    "harness",
    "commands",
    "lease",
];

/// Why the name `name`, a part of a plugin's key, is never shared; none when
/// it may be.
pub fn never_shared(name: &str) -> Option<&'static str> {
    if let Some(whole) = NEVER.iter().find(|never| **never == name) {
        return Some(whole);
    }
    NEVER_WITHIN
        .iter()
        .find(|never| name.contains(**never))
        .copied()
}

/// Why `key`, a plugin's own key (dotted, below `[plugins.NAME]`), may never
/// be declared shared: a never-list name in any part, or a key of the core's.
pub fn undeclarable(key: &str) -> Option<String> {
    let parts: Vec<&str> = key.split('.').collect();
    if parts.iter().any(|part| {
        part.is_empty()
            || !part
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
    }) {
        return Some(format!(
            "{key}: a dotted key of lowercase letters, digits, `_`, and `-`"
        ));
    }
    if PLUGIN_CORE_KEYS.contains(&parts[0]) {
        return Some(format!("{key} is the core's, not the plugin's"));
    }
    parts.iter().find_map(|part| {
        never_shared(part)
            .map(|never| format!("{key} names a {never} of this host's: it is never shared"))
    })
}

/// Who reads the registry: a worker keeps an installed plugin's declared
/// keys; the coordinator, which installs no plugin, takes any key of a plugin
/// it does not ship but the never-list's, each worker filtering on load.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reader {
    Worker,
    Coordinator,
}

/// The registry: [`SHARED`] for the core's keys; for a plugin's own, the
/// shipped table, else the installed manifest's `shared`, else host-only.
pub struct Registry {
    reader: Reader,
    /// Shipped plugins' declared keys; none, [`crate::plugin_shared_keys::SHIPPED`].
    shipped: Option<Vec<(String, Vec<String>)>>,
    /// Installed plugins' declarations, read once each.
    installed: std::cell::RefCell<std::collections::BTreeMap<String, Vec<String>>>,
}

impl Registry {
    /// A worker's: an installed plugin's own declaration counts.
    pub fn worker() -> Self {
        Self::new(Reader::Worker)
    }

    /// The coordinator's: a plugin it does not ship may share any key but the never-list's.
    pub fn coordinator() -> Self {
        Self::new(Reader::Coordinator)
    }

    fn new(reader: Reader) -> Self {
        Self {
            reader,
            shipped: None,
            installed: Default::default(),
        }
    }

    /// With `shipped` as the shipped plugins' declarations, for the schema
    /// test that writes them.
    pub fn with_shipped(mut self, shipped: Vec<(String, Vec<String>)>) -> Self {
        self.shipped = Some(shipped);
        self
    }

    /// Shipped plugin `name`'s declared keys; none when Vendetta ships no such plugin.
    fn shipped(&self, name: &str) -> Option<Vec<String>> {
        match &self.shipped {
            Some(shipped) => shipped
                .iter()
                .find(|(shipped, _)| shipped == name)
                .map(|(_, keys)| keys.clone()),
            None => crate::plugin_shared_keys::SHIPPED
                .iter()
                .find(|(shipped, _)| *shipped == name)
                .map(|(_, keys)| keys.iter().map(|key| key.to_string()).collect()),
        }
    }

    /// Installed plugin `name`'s declared keys: its `install.json`'s
    /// `shared`, each but the never-list's; none when it is not installed.
    fn installed(&self, name: &str) -> Vec<String> {
        if let Some(keys) = self.installed.borrow().get(name) {
            return keys.clone();
        }
        let keys = installed_shared(name);
        self.installed
            .borrow_mut()
            .insert(name.to_owned(), keys.clone());
        keys
    }

    /// How the key at `path` (its dotted parts) may come from the shared layer.
    pub fn sharing(&self, path: &[&str]) -> Sharing {
        if path
            .first()
            .is_some_and(|first| crate::config::ENFORCED.contains(first))
        {
            return Sharing::Enforced;
        }
        if HOST_ONLY.iter().any(|pattern| matches(pattern, path)) {
            return Sharing::HostOnly;
        }
        if SHARED.iter().any(|pattern| matches(pattern, path)) {
            return Sharing::Shared;
        }
        match path {
            ["plugins", name, key @ ..] if !key.is_empty() => {
                if undeclarable(&key.join(".")).is_some() {
                    return Sharing::HostOnly;
                }
                let declared = match self.shipped(name) {
                    Some(keys) => keys,
                    None if self.reader == Reader::Coordinator => return Sharing::Shared,
                    None => self.installed(name),
                };
                if declared
                    .iter()
                    .any(|declared| matches(declared, key) && undeclarable(declared).is_none())
                {
                    Sharing::Shared
                } else {
                    Sharing::HostOnly
                }
            }
            _ => Sharing::HostOnly,
        }
    }

    /// Why the shared layer may not set `value` at `path`; none when it may.
    pub fn refusal(&self, path: &[String], value: &toml::Value) -> Option<String> {
        let parts: Vec<&str> = path.iter().map(String::as_str).collect();
        let key = path.join(".");
        match self.sharing(&parts) {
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

    /// `settings` with only what the shared layer may set, and the keys left
    /// out, which a worker logs and ignores.
    pub fn keep_shareable(&self, settings: &toml::Table) -> (toml::Table, Vec<String>) {
        let mut found = Vec::new();
        leaves(settings, &mut Vec::new(), &mut found);
        let mut kept = toml::Table::new();
        let mut ignored = Vec::new();
        for (path, value) in found {
            if let Some(reason) = self.refusal(&path, value) {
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
}

/// The keys installed plugin `name` declares shared, from its
/// `<data>/plugins/NAME/install.json`; none when it has none.
fn installed_shared(name: &str) -> Vec<String> {
    if name.is_empty()
        || !name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    {
        return Vec::new();
    }
    #[derive(serde::Deserialize)]
    struct Record {
        #[serde(default)]
        shared: Vec<String>,
    }
    let path = crate::data_directory()
        .join("plugins")
        .join(name)
        .join("install.json");
    std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Record>(&bytes).ok())
        .map(|record| record.shared)
        .unwrap_or_default()
}

fn matches(pattern: &str, path: &[&str]) -> bool {
    let pattern: Vec<&str> = pattern.split('.').collect();
    pattern.len() <= path.len()
        && pattern
            .iter()
            .zip(path)
            .all(|(want, have)| *want == "*" || want == have)
}

/// How the key at `path` (its dotted parts) may come from a worker's shared layer.
pub fn sharing(path: &[&str]) -> Sharing {
    Registry::worker().sharing(path)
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

/// Why a worker's shared layer may not set `value` at `path`; none when it may.
pub fn refusal(path: &[String], value: &toml::Value) -> Option<String> {
    Registry::worker().refusal(path, value)
}

/// `settings` with only what a worker's shared layer may set, and the keys
/// left out, which a worker logs and ignores.
pub fn keep_shareable(settings: &toml::Table) -> (toml::Table, Vec<String>) {
    Registry::worker().keep_shareable(settings)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parts(key: &str) -> Vec<&str> {
        key.split('.').collect()
    }

    fn shipped() -> Vec<(String, Vec<String>)> {
        vec![(
            "notes".into(),
            vec!["theme".into(), "sync".into(), "cache_dir".into()],
        )]
    }

    /// A shipped plugin's keys are its table's; another's, its installed
    /// manifest's on a worker and any but the never-list's on the coordinator.
    #[test]
    fn a_plugins_keys_are_shared_by_its_declaration() {
        let temp = tempfile::tempdir().unwrap();
        let instance = vendetta_instance::Instance::new("registry");
        instance.set_var("XDG_DATA_HOME", temp.path());
        instance.run(|| {
            let folder = crate::data_directory().join("plugins/extra");
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(
                folder.join("install.json"),
                r#"{"name": "extra", "shared": ["mode", "sound_file", "host_only"]}"#,
            )
            .unwrap();
            let worker = Registry::worker().with_shipped(shipped());
            let coordinator = Registry::coordinator().with_shipped(shipped());
            for registry in [&worker, &coordinator] {
                for key in [
                    "plugins.notes.theme",
                    "plugins.notes.sync.every",
                    "plugins.notes.enabled",
                    "plugins.notes.secret_approvals",
                    "plugins.notes.source",
                    "plugins.notes.commit",
                    "plugins.extra.mode",
                    "plugins.other.enabled",
                ] {
                    assert_eq!(registry.sharing(&parts(key)), Sharing::Shared, "{key}");
                }
                for key in [
                    // Undeclared, or declared but on the never-list.
                    "plugins.notes.width",
                    "plugins.notes.cache_dir",
                    "plugins.notes.command",
                    "plugins.extra.sound_file",
                    "plugins.extra.host_only",
                    "plugins.extra.path",
                    "plugins.other.command",
                    "plugins.other.vault",
                    "plugins.other.input_device",
                    "plugins.other.sockets",
                    "plugins.other.exposes",
                    "plugins.notes",
                ] {
                    assert_eq!(registry.sharing(&parts(key)), Sharing::HostOnly, "{key}");
                }
            }
            // A plugin not installed here: host-only on a worker; the
            // coordinator, which installs none, takes it for workers to filter.
            assert_eq!(
                worker.sharing(&parts("plugins.other.mode")),
                Sharing::HostOnly
            );
            assert_eq!(
                coordinator.sharing(&parts("plugins.other.mode")),
                Sharing::Shared
            );
            // A shipped plugin is its table's alone, on the coordinator too.
            assert_eq!(
                coordinator.sharing(&parts("plugins.notes.width")),
                Sharing::HostOnly
            );
            // A credential only by reference, a token's command never.
            assert!(
                coordinator
                    .refusal(
                        &["plugins".into(), "other".into(), "token".into()],
                        &"abc".into()
                    )
                    .is_some()
            );
            assert!(
                coordinator
                    .refusal(
                        &["plugins".into(), "other".into(), "token".into()],
                        &"pass://v/i".into()
                    )
                    .is_none()
            );
            let token_command: Vec<String> = parts("plugins.other.token.command")
                .into_iter()
                .map(String::from)
                .collect();
            assert!(
                coordinator
                    .refusal(&token_command, &toml::Value::Array(vec![]))
                    .is_some()
            );
            // Filtered on load: a worker keeps what is declared here.
            let layer: toml::Table = "[plugins.extra]\nmode = 'x'\nother = 1\n\
                 [plugins.other]\nmode = 'y'\nenabled = true\n"
                .parse()
                .unwrap();
            let (kept, ignored) = worker.keep_shareable(&layer);
            assert_eq!(
                kept,
                "[plugins.extra]\nmode = 'x'\n[plugins.other]\nenabled = true\n"
                    .parse::<toml::Table>()
                    .unwrap()
            );
            assert_eq!(ignored.len(), 2, "{ignored:?}");
        });
    }

    #[test]
    fn the_never_list_refuses_declarations() {
        for key in [
            "command",
            "enabled",
            "lease",
            "socket",
            "frontend.command",
            "recording.device",
            "hud_monitor",
            "log_file",
            "work_dir",
            "executable",
            "binary",
            "vault",
            "Theme",
            "a..b",
            "",
        ] {
            assert!(undeclarable(key).is_some(), "{key}");
        }
        for key in ["theme", "progress.tool_calls", "max_seconds", "keys"] {
            assert!(undeclarable(key).is_none(), "{key}");
        }
    }

    /// The generated table names every shipped plugin with settings, each key
    /// one it may declare.
    #[test]
    fn the_shipped_table_declares_only_shareable_keys() {
        assert!(!crate::plugin_shared_keys::SHIPPED.is_empty());
        for (name, keys) in crate::plugin_shared_keys::SHIPPED {
            for key in *keys {
                assert!(undeclarable(key).is_none(), "{name}.{key}");
            }
        }
    }
}
