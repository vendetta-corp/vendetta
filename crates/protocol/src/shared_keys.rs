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

/// Words of keys that hold a credential: in the shared layer they take only
/// a `pass://` reference.
const SECRET_WORDS: &[&str] = &[
    "token",
    "tokens",
    "secret",
    "secrets",
    "password",
    "passwords",
    "passphrase",
    "key",
    "credential",
    "credentials",
    "auth",
    "bearer",
    "cookie",
    "cookies",
    "pat",
    "pin",
];

/// Names a [`SECRET_WORDS`] word would make a credential that are not one:
/// whom a secret's use asks, a switch.
const NOT_SECRET: &[&str] = &["secret_approvals"];

/// Words of a plugin's keys that are never shared, whatever it declares:
/// its program and what it runs, and a path, file, folder, device, monitor,
/// socket, or vault of this host.
const NEVER: &[&str] = &[
    "command",
    "commands",
    "cmd",
    "executable",
    "exec",
    "binary",
    "program",
    "programs",
    "script",
    "scripts",
    "shell",
    "hook",
    "hooks",
    "args",
    "argv",
    "run",
    "path",
    "paths",
    "file",
    "files",
    "dir",
    "dirs",
    "directory",
    "folder",
    "device",
    "devices",
    "monitor",
    "monitors",
    "socket",
    "sockets",
    "vault",
];

/// Names a [`NEVER`] word would refuse that are shared all the same: a
/// switch, not a program.
const NOT_NEVER: &[&str] = &["program_status"];

/// The `_`- and `-`-separated words of `name`.
fn words(name: &str) -> impl Iterator<Item = &str> {
    name.split(['_', '-'])
}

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

/// Why the name `name`, a part of a plugin's key, is never shared (one of
/// its words on the never-list); none when it may be.
pub fn never_shared(name: &str) -> Option<&'static str> {
    if NOT_NEVER.contains(&name) {
        return None;
    }
    words(name).find_map(|word| NEVER.iter().find(|never| **never == word).copied())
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

/// Shipped plugins' shared leaves, by plugin: each leaf's dotted key (`*`
/// any name) and its [`Kind`], as `crate::plugin_shared_keys` holds them.
pub type Declarations = Vec<(String, Vec<(String, String)>)>;

/// The kind of value a shipped plugin's shared leaf takes, from its schema:
/// a shared value of another kind would stop the plugin on every worker.
#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    Bool,
    Integer { min: i64, max: i64 },
    Number { min: f64, max: f64 },
    Text,
    OneOf(Vec<String>),
}

impl Kind {
    /// The kind `text` writes: `bool`, `string`, `integer MIN MAX`,
    /// `number MIN MAX` (`-` unbounded), or `one of A B …`.
    pub fn parse(text: &str) -> Option<Kind> {
        let words: Vec<&str> = text.split(' ').collect();
        match words.as_slice() {
            ["bool"] => Some(Kind::Bool),
            ["string"] => Some(Kind::Text),
            ["integer", min, max] => Some(Kind::Integer {
                min: if *min == "-" {
                    i64::MIN
                } else {
                    min.parse().ok()?
                },
                max: if *max == "-" {
                    i64::MAX
                } else {
                    max.parse().ok()?
                },
            }),
            ["number", min, max] => Some(Kind::Number {
                min: if *min == "-" {
                    f64::MIN
                } else {
                    min.parse().ok()?
                },
                max: if *max == "-" {
                    f64::MAX
                } else {
                    max.parse().ok()?
                },
            }),
            ["one", "of", choices @ ..] if !choices.is_empty() => {
                Some(Kind::OneOf(choices.iter().map(|c| c.to_string()).collect()))
            }
            _ => None,
        }
    }

    /// Whether `value` is of this kind.
    pub fn takes(&self, value: &toml::Value) -> bool {
        match (self, value) {
            (Kind::Bool, toml::Value::Boolean(_)) => true,
            (Kind::Text, toml::Value::String(_)) => true,
            (Kind::Integer { min, max }, toml::Value::Integer(at)) => (min..=max).contains(&at),
            (Kind::Number { min, max }, toml::Value::Integer(at)) => {
                (min..=max).contains(&&(*at as f64))
            }
            (Kind::Number { min, max }, toml::Value::Float(at)) => (min..=max).contains(&at),
            (Kind::OneOf(choices), toml::Value::String(text)) => choices.contains(text),
            _ => false,
        }
    }

    /// What it takes, for a refusal.
    fn words(&self) -> String {
        fn bounds<T: PartialEq + std::fmt::Display>(min: &T, max: &T, low: T, high: T) -> String {
            match (*min == low, *max == high) {
                (true, true) => String::new(),
                (false, true) => format!(", at least {min}"),
                (true, false) => format!(", at most {max}"),
                (false, false) => format!(", {min} to {max}"),
            }
        }
        match self {
            Kind::Bool => "true or false".into(),
            Kind::Text => "a string".into(),
            Kind::Integer { min, max } => {
                format!("a whole number{}", bounds(min, max, i64::MIN, i64::MAX))
            }
            Kind::Number { min, max } => {
                format!("a number{}", bounds(min, max, f64::MIN, f64::MAX))
            }
            Kind::OneOf(choices) => format!("one of {}", choices.join(", ")),
        }
    }
}

/// The registry: [`SHARED`] for the core's keys; for a plugin's own, the
/// shipped table's leaves, else the installed manifest's `shared`, else host-only.
pub struct Registry {
    reader: Reader,
    /// Shipped plugins' declared leaves; none, [`crate::plugin_shared_keys::SHIPPED`].
    shipped: Option<Declarations>,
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
        }
    }

    /// With `shipped` as the shipped plugins' declarations, for the schema
    /// test that writes them.
    pub fn with_shipped(mut self, shipped: Declarations) -> Self {
        self.shipped = Some(shipped);
        self
    }

    /// Shipped plugin `name`'s declared leaves and their kinds; none when
    /// Vendetta ships no such plugin.
    fn shipped(&self, name: &str) -> Option<Vec<(String, String)>> {
        match &self.shipped {
            Some(shipped) => shipped
                .iter()
                .find(|(shipped, _)| shipped == name)
                .map(|(_, keys)| keys.clone()),
            None => crate::plugin_shared_keys::SHIPPED
                .iter()
                .find(|(shipped, _)| *shipped == name)
                .map(|(_, keys)| {
                    keys.iter()
                        .map(|(key, kind)| (key.to_string(), kind.to_string()))
                        .collect()
                }),
        }
    }

    /// The kind shipped plugin `name`'s declared leaf at `key` takes; none
    /// when it declares no such leaf.
    fn leaf(&self, name: &str, key: &[&str]) -> Option<Option<Kind>> {
        self.shipped(name)?
            .into_iter()
            .find(|(declared, _)| leaf_matches(declared, key))
            .map(|(_, kind)| Kind::parse(&kind))
    }

    /// Whether a declared shipped leaf lies below the table at `path`
    /// (`plugins.NAME…`): a table partly shared.
    pub fn shared_below(&self, path: &[&str]) -> bool {
        let ["plugins", name, key @ ..] = path else {
            return false;
        };
        self.shipped(name).is_some_and(|leaves| {
            leaves.iter().any(|(declared, _)| {
                let declared: Vec<&str> = declared.split('.').collect();
                declared.len() > key.len()
                    && declared
                        .iter()
                        .zip(key.iter())
                        .all(|(want, have)| *want == "*" || want == have)
            })
        })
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
                // A shipped plugin's map leaf takes any name (`keys."dictation:toggle"`),
                // but never a core key or a never-list word.
                if PLUGIN_CORE_KEYS.contains(&key[0])
                    || key.iter().any(|part| never_shared(part).is_some())
                {
                    return Sharing::HostOnly;
                }
                if self.shipped(name).is_some() {
                    return match self.leaf(name, key) {
                        Some(_) => Sharing::Shared,
                        None => Sharing::HostOnly,
                    };
                }
                if undeclarable(&key.join(".")).is_some() {
                    return Sharing::HostOnly;
                }
                let declared = match self.reader {
                    Reader::Coordinator => return Sharing::Shared,
                    Reader::Worker => installed_shared(name),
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
        if user_info(value) {
            return Some(format!(
                "{key} names a URL with user info, which may hold a credential: it is never shared"
            ));
        }
        // The core's keys [`SHARED`] admits for every plugin take a fixed kind;
        // the install still checks a commit's 40 hex digits.
        // Shared as a table (`secret_approvals.x = …`) is no value of its kind either.
        if let ["plugins", _, core, _, ..] = parts.as_slice()
            && matches!(*core, "enabled" | "secret_approvals" | "source" | "commit")
        {
            return Some(format!(
                "{key}: plugins' {core} takes one value, not a table"
            ));
        }
        if let ["plugins", _, core] = parts.as_slice()
            && let Some(kind) = match *core {
                "enabled" | "secret_approvals" => Some(Kind::Bool),
                "source" | "commit" => Some(Kind::Text),
                _ => None,
            }
        {
            if !kind.takes(value) {
                return Some(format!("{key} takes {}, not {value}", kind.words()));
            }
            return None;
        }
        if let ["plugins", name, leaf @ ..] = parts.as_slice()
            && let Some(kind) = self.leaf(name, leaf)
        {
            match kind {
                Some(kind) if kind.takes(value) => {}
                Some(kind) => {
                    return Some(format!("{key} takes {}, not {value}", kind.words()));
                }
                None => return Some(format!("{key}: its kind is unknown here")),
            }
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
    let modified = std::fs::metadata(&path)
        .and_then(|metadata| metadata.modified())
        .ok();
    type Cache =
        std::collections::HashMap<std::path::PathBuf, (std::time::SystemTime, Vec<String>)>;
    static READ: std::sync::Mutex<Option<Cache>> = std::sync::Mutex::new(None);
    let Some(modified) = modified else {
        return Vec::new();
    };
    let mut read = READ.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let read = read.get_or_insert_with(Default::default);
    if let Some((at, keys)) = read.get(&path)
        && *at == modified
    {
        return keys.clone();
    }
    let keys = std::fs::read(&path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Record>(&bytes).ok())
        .map(|record| record.shared)
        .unwrap_or_default();
    read.insert(path, (modified, keys.clone()));
    keys
}

/// Whether the declared leaf `declared` (dotted, `*` any name) is the key `path`, whole.
fn leaf_matches(declared: &str, path: &[&str]) -> bool {
    let declared: Vec<&str> = declared.split('.').collect();
    declared.len() == path.len()
        && declared
            .iter()
            .zip(path)
            .all(|(want, have)| *want == "*" || want == have)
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

/// Whether the key at `path` holds a credential: a word of one of its parts names one.
pub fn secret(path: &[&str]) -> bool {
    path.iter()
        .filter(|part| !NOT_SECRET.contains(part))
        .flat_map(|part| words(part))
        .any(|word| SECRET_WORDS.contains(&word))
}

/// Whether `value`, or a string in it, names a URL with user info
/// (`https://user:pass@host`), which may hold a credential.
fn user_info(value: &toml::Value) -> bool {
    match value {
        toml::Value::String(text) => text.match_indices("://").any(|(at, _)| {
            let rest = &text[at + 3..];
            let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
            authority.contains('@')
        }),
        toml::Value::Array(values) => values.iter().any(user_info),
        toml::Value::Table(table) => table.values().any(user_info),
        _ => false,
    }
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

    fn shipped() -> Declarations {
        vec![(
            "notes".into(),
            vec![
                ("theme".into(), "one of light dark".into()),
                ("sync.every".into(), "integer 1 60".into()),
                ("sync.size".into(), "number 6 36".into()),
                ("keys.*".into(), "string".into()),
                ("cache_dir".into(), "string".into()),
            ],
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
                    "plugins.notes.keys.chooser",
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
                    // Declared leaves only, never a table's other keys.
                    "plugins.notes.sync.other",
                    "plugins.notes.sync",
                    "plugins.notes.keys.chooser.more",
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

    fn path(key: &str) -> Vec<String> {
        key.split('.').map(String::from).collect()
    }

    /// A shipped plugin's shared leaf takes only a value of its kind, on the
    /// coordinator and on a worker: another would stop the plugin everywhere.
    #[test]
    fn a_shipped_leaf_takes_only_its_kind() {
        for registry in [
            Registry::worker().with_shipped(shipped()),
            Registry::coordinator().with_shipped(shipped()),
        ] {
            for (key, value) in [
                ("plugins.notes.theme", toml::Value::from("dark")),
                ("plugins.notes.sync.every", 60.into()),
                ("plugins.notes.sync.size", 12.into()),
                ("plugins.notes.sync.size", 12.5.into()),
                ("plugins.notes.keys.chooser", "alt+s".into()),
                ("plugins.notes.keys.dictation:toggle", "super+d".into()),
            ] {
                assert_eq!(
                    registry.refusal(&path(key), &value),
                    None,
                    "{key} = {value}"
                );
            }
            for (key, value) in [
                ("plugins.notes.theme", toml::Value::from("blue")),
                ("plugins.notes.sync.every", 0.into()),
                ("plugins.notes.sync.every", "5".into()),
                ("plugins.notes.sync.size", 40.into()),
                ("plugins.notes.sync.size", "12".into()),
                ("plugins.notes.keys.chooser", true.into()),
            ] {
                assert!(
                    registry.refusal(&path(key), &value).is_some(),
                    "{key} = {value}"
                );
            }
            // Shared settings whole: a wrong value refuses the entry.
            let (kept, ignored) = registry.keep_shareable(
                &"[plugins.notes]\ntheme = 'dark'\nsync = { every = 'x', size = 7 }\n"
                    .parse()
                    .unwrap(),
            );
            assert_eq!(
                kept,
                "[plugins.notes]\ntheme = 'dark'\nsync = { size = 7 }\n"
                    .parse::<toml::Table>()
                    .unwrap()
            );
            assert_eq!(ignored.len(), 1, "{ignored:?}");
        }
    }

    /// The core's keys every plugin shares take a fixed kind, shipped or not:
    /// a wrong one is logged and dropped, never handed to the plugin.
    #[test]
    fn the_cores_shared_plugin_keys_take_their_kind() {
        let commit = "0123456789abcdef0123456789abcdef01234567";
        for registry in [
            Registry::worker().with_shipped(shipped()),
            Registry::coordinator().with_shipped(shipped()),
        ] {
            for plugin in ["telegram", "notes", "not-shipped"] {
                let key = |leaf: &str| format!("plugins.{plugin}.{leaf}");
                for (leaf, value) in [
                    ("enabled", toml::Value::from(true)),
                    ("secret_approvals", false.into()),
                    ("source", "shipped".into()),
                    ("commit", commit.into()),
                ] {
                    assert_eq!(registry.refusal(&path(&key(leaf)), &value), None, "{leaf}");
                }
                for (leaf, value) in [
                    ("enabled", toml::Value::from("yes")),
                    ("secret_approvals", "off".into()),
                    ("secret_approvals", 0.into()),
                    ("source", true.into()),
                    ("commit", 123.into()),
                ] {
                    assert!(
                        registry
                            .refusal(&path(&key(leaf)), &value)
                            .is_some_and(|why| why.contains("takes")),
                        "{leaf} = {value}"
                    );
                }
                for leaf in ["enabled.x", "secret_approvals.x", "source.a.b", "commit.x"] {
                    assert!(
                        registry
                            .refusal(&path(&key(leaf)), &true.into())
                            .is_some_and(|why| why.contains("not a table")),
                        "{leaf}"
                    );
                }
            }
            let (kept, ignored) = registry.keep_shareable(
                &"[plugins.telegram]\nenabled = true\nsecret_approvals = 'off'\n"
                    .parse()
                    .unwrap(),
            );
            assert_eq!(
                kept,
                "[plugins.telegram]\nenabled = true\n"
                    .parse::<toml::Table>()
                    .unwrap()
            );
            assert_eq!(ignored.len(), 1, "{ignored:?}");
        }
    }

    /// A URL with user info is never shared, whatever the key.
    #[test]
    fn a_url_with_user_info_is_refused() {
        let registry = Registry::coordinator().with_shipped(shipped());
        for value in [
            "https://user:pass@host/topic",
            "https://token@host",
            "see ssh://me@host/x",
        ] {
            assert!(
                registry
                    .refusal(&path("plugins.other.url"), &value.into())
                    .is_some(),
                "{value}"
            );
        }
        for value in ["https://host/topic", "https://host/a@b", "me@host"] {
            assert_eq!(
                registry.refusal(&path("plugins.other.url"), &value.into()),
                None,
                "{value}"
            );
        }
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
            "cmd",
            "program",
            "exec",
            "script",
            "shell",
            "hook",
            "on_start.args",
            "argv",
            "run",
            "pre-run",
            "sockets",
            "input_devices",
            "Theme",
            "a..b",
            "",
        ] {
            assert!(undeclarable(key).is_some(), "{key}");
        }
        for key in [
            "theme",
            "progress.tool_calls",
            "max_seconds",
            "keys",
            // Whole words: these only contain a never-list word.
            "direction",
            "redirect",
            "profile",
            "running",
            "program_status",
        ] {
            assert!(undeclarable(key).is_none(), "{key}");
        }
    }

    /// Credential words, whole, take only a reference.
    #[test]
    fn credential_words_take_a_reference() {
        for key in [
            "token",
            "api_key",
            "passphrase",
            "credentials",
            "auth",
            "bearer_value",
            "cookie",
            "pat",
            "pin",
            "access-token",
        ] {
            assert!(secret(&[key]), "{key}");
        }
        for key in [
            "keys",
            "author",
            "pattern",
            "spinner",
            "tokenizer",
            "secret_approvals",
        ] {
            assert!(!secret(&[key]), "{key}");
        }
    }

    /// The generated table names every shipped plugin with settings, each key
    /// one it may declare.
    #[test]
    fn the_shipped_table_declares_only_shareable_keys() {
        assert!(!crate::plugin_shared_keys::SHIPPED.is_empty());
        for (name, keys) in crate::plugin_shared_keys::SHIPPED {
            for (key, kind) in *keys {
                assert!(
                    undeclarable(&key.replace(".*", "")).is_none(),
                    "{name}.{key}"
                );
                assert!(Kind::parse(kind).is_some(), "{name}.{key}: {kind}");
            }
        }
    }
}
