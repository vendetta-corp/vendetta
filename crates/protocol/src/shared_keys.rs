//! Which keys of `config.toml` the coordinator's shared layer may set (the
//! registry), which apply at once vs. wait for confirmation, which stay local,
//! and credential checks: what every reader of `shared.toml` applies
//! (`config::layered`). `vendetta_base::settings::shared` checks entries
//! against it. A plugin's own keys apply at once by its declaration: a shipped
//! plugin's `x-shared` fields ([`crate::plugin_shared_keys`]), an installed
//! one's manifest `shared` (`install.json`); every other key waits for
//! confirmation on that worker.

/// How a key may come from the shared layer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sharing {
    /// Applies as soon as the coordinator sends it; this worker's own wins.
    AtOnce,
    /// Applies once the owner confirms these exact values on this worker;
    /// this worker's own still wins. Being on no list means Confirmed.
    Confirmed,
    /// Never comes from the shared layer: `[coordinator]`, `[updates]`,
    /// `[worker]`, `[person]`, and `[[placement]]` (which is its own enforced
    /// entry in `coordinator.toml`).
    Local,
}

/// Top-level tables that never come from `[[shared]]`: they decide which
/// coordinator this worker trusts, how it updates, its own tags, or whether
/// it is a person's worker. `[[placement]]` is its own enforced entry
/// (`crate::config::ENFORCED`).
pub const LOCAL: &[&str] = &["coordinator", "updates", "worker", "person"];

/// The keys that apply at once from the shared layer, as dotted patterns, `*`
/// any one name; a pattern covers every key below it. Unlisted keys are
/// [`Sharing::Confirmed`].
pub const AT_ONCE: &[&str] = &[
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
    "harnesses.*.headless",
    "launch.terminal",
    "claude.login",
    "workflows",
    // Every plugin's; its own keys apply at once by its declaration ([`Registry`]),
    // and every other key of its table waits for confirmation.
    "plugins.*.enabled",
    "plugins.*.secret_approvals",
    "plugins.*.source",
    "plugins.*.commit",
];

/// Keys under [`AT_ONCE`] that wait for confirmation instead of applying at
/// once: a host name and a local folder.
pub const CONFIRMED: &[&str] = &["notifications.label", "workflows.*.path"];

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
/// whom a secret's use asks, a key ID, a keyboard key.
const NOT_SECRET: &[&str] = &["secret_approvals", "key_id", "paste_key"];

/// Dotted patterns of keys whose names hold a [`SECRET_WORDS`] word that name
/// a file path or auth mode rather than a credential value.
const NOT_SECRET_PATHS: &[&str] = &[
    "secrets",
    "plugins.claude-proxy.agy_auth",
    "plugins.claude-proxy.codex_auth",
    "plugins.claude-proxy.credentials",
    "plugins.local-secrets.key",
    "plugins.tools.tokens",
    "plugins.webhooks.hooks.*.auth",
];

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
    "runs",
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
    "state",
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
    /// Data directory holding `<data>/plugins/NAME/install.json` for a worker.
    data_dir: Option<std::path::PathBuf>,
}

impl Registry {
    /// A worker's: an installed plugin's own declaration in `data_dir` counts.
    pub fn worker_in(data_dir: impl Into<std::path::PathBuf>) -> Self {
        Self {
            reader: Reader::Worker,
            shipped: None,
            data_dir: Some(data_dir.into()),
        }
    }

    /// The coordinator's: a plugin it does not ship may share any key but the never-list's.
    pub fn coordinator() -> Self {
        Self {
            reader: Reader::Coordinator,
            shipped: None,
            data_dir: None,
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
            .is_some_and(|first| crate::config::ENFORCED.contains(first) || LOCAL.contains(first))
        {
            return Sharing::Local;
        }
        if CONFIRMED.iter().any(|pattern| matches(pattern, path)) {
            return Sharing::Confirmed;
        }
        if AT_ONCE.iter().any(|pattern| matches(pattern, path)) {
            return Sharing::AtOnce;
        }
        match path {
            ["plugins", name, key @ ..] if !key.is_empty() => {
                // Core keys (other than those in AT_ONCE) and never-list names
                // always wait for confirmation.
                if PLUGIN_CORE_KEYS.contains(&key[0])
                    || key.iter().any(|part| never_shared(part).is_some())
                {
                    return Sharing::Confirmed;
                }
                if self.shipped(name).is_some() {
                    return match self.leaf(name, key) {
                        Some(_) => Sharing::AtOnce,
                        None => Sharing::Confirmed,
                    };
                }
                if undeclarable(&key.join(".")).is_some() {
                    return Sharing::Confirmed;
                }
                let declared = match self.reader {
                    Reader::Coordinator => return Sharing::Confirmed,
                    Reader::Worker => self
                        .data_dir
                        .as_deref()
                        .map(|dir| installed_shared(dir, name))
                        .unwrap_or_default(),
                };
                if declared
                    .iter()
                    .any(|declared| matches(declared, key) && undeclarable(declared).is_none())
                {
                    Sharing::AtOnce
                } else {
                    Sharing::Confirmed
                }
            }
            _ => Sharing::Confirmed,
        }
    }

    /// Why the shared layer may not set `value` at `path`; none when it may.
    pub fn refusal(&self, path: &[String], value: &toml::Value) -> Option<String> {
        let parts: Vec<&str> = path.iter().map(String::as_str).collect();
        let key = path.join(".");
        if parts
            .first()
            .is_some_and(|first| crate::config::ENFORCED.contains(first))
        {
            return Some(format!(
                "{key}: [[placement]] is its own entry, not a shared setting"
            ));
        }
        if self.sharing(&parts) == Sharing::Local {
            return Some(format!("{key} stays on this worker: it is never shared"));
        }
        if let Some(kind) = unserializable(value) {
            return Some(format!(
                "{key} holds {kind}, which cannot be shared through the coordinator"
            ));
        }
        if let ["harnesses", _, launch @ ("args" | "env"), rest @ ..] = parts.as_slice() {
            if let Some(why) = launch_refusal(launch, rest, value) {
                return Some(format!("{key} {why}"));
            }
        } else {
            if let Some(why) = credential_refusal(&parts, &key, value) {
                return Some(why);
            }
            if has_embedded_credential(value) {
                return Some(format!(
                    "{key} holds a credential: share a secret reference, an env var, or a command, never its value"
                ));
            }
        }
        if has_user_info(value) {
            return Some(format!(
                "{key} names a URL with user info, which may hold a credential: it is never shared"
            ));
        }
        // The core's keys [`AT_ONCE`] admits for every plugin take a fixed kind;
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
                return Some(format!(
                    "{key} takes {}, not a value of another kind",
                    kind.words()
                ));
            }
            return None;
        }
        if let ["plugins", name, leaf @ ..] = parts.as_slice()
            && let Some(kind) = self.leaf(name, leaf)
        {
            match kind {
                Some(kind) if kind.takes(value) => {}
                Some(kind) => {
                    return Some(format!(
                        "{key} takes {}, not a value of another kind",
                        kind.words()
                    ));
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
fn installed_shared(data_dir: &std::path::Path, name: &str) -> Vec<String> {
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
    let path = data_dir.join("plugins").join(name).join("install.json");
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

/// Whether some key at or below the table at `path` applies at once: a table
/// partly at-once, as `[harnesses.NAME]`.
pub fn partly_shared(path: &[&str]) -> bool {
    AT_ONCE.iter().any(|pattern| {
        let pattern: Vec<&str> = pattern.split('.').collect();
        pattern.len() > path.len()
            && pattern
                .iter()
                .zip(path)
                .all(|(want, have)| *want == "*" || want == have)
    })
}

/// Whether the key at `path` holds a credential: one of its parts (other than
/// a plugin's own name) names one (`credential_name`), and it is not a known
/// non-credential path.
pub fn secret(path: &[&str]) -> bool {
    if NOT_SECRET_PATHS
        .iter()
        .any(|pattern| matches(pattern, path))
    {
        return false;
    }
    path.iter()
        .enumerate()
        .filter(|(at, part)| {
            // A plugin's own name (`plugins.local-secrets.*`) is not a credential key.
            !(*at == 1 && path.first() == Some(&"plugins")) && !NOT_SECRET.contains(part)
        })
        .any(|(_, part)| credential_name(part))
}

/// Whether `name` is an environment variable name: ASCII letters, digits, and
/// `_`, not starting with a digit.
fn is_env_name(name: &str) -> bool {
    !name.is_empty()
        && name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// Whether `value` is a valid credential source (not a raw credential by value)
/// for a credential leaf at `parts`: a secret reference (`pass://…`, `local://…`,
/// `synced://…`), an `{ env = "VAR" }` name, or a `{ command = [...] }` program.
fn allowed_credential_source(parts: &[&str], value: &toml::Value) -> bool {
    match (parts.last().copied(), value) {
        (Some("secret"), toml::Value::String(text)) => {
            crate::secrets::SecretRef::parse(text).is_ok()
        }
        (Some("env"), toml::Value::String(name)) => is_env_name(name),
        (Some("command"), toml::Value::Array(items)) => {
            !items.is_empty() && items.iter().all(|item| item.as_str().is_some())
        }
        (_, toml::Value::String(text)) => crate::secrets::SecretRef::parse(text).is_ok(),
        _ => false,
    }
}

/// Why `value` at `parts` (`key` dotted) holds a credential by value; checks
/// tables nested inside arrays too (such as `[[plugins.forges.hosts]]`).
fn credential_refusal(parts: &[&str], key: &str, value: &toml::Value) -> Option<String> {
    if secret(parts) {
        if !allowed_credential_source(parts, value) {
            return Some(format!(
                "{key} holds a credential: share a secret reference, an env var, or a command, never its value"
            ));
        }
        return None;
    }
    if let toml::Value::Array(items) = value {
        for item in items {
            if let toml::Value::Table(table) = item {
                let mut nested = Vec::new();
                leaves(table, &mut Vec::new(), &mut nested);
                for (sub, sub_value) in nested {
                    let mut full: Vec<&str> = parts.to_vec();
                    full.extend(sub.iter().map(String::as_str));
                    let full_key = full.join(".");
                    if let Some(why) = credential_refusal(&full, &full_key, sub_value) {
                        return Some(why);
                    }
                }
            }
        }
    }
    None
}

/// Strips the `pass://` secret-reference or vault-selector prefix so `pass:` is
/// not misread as a `pass=VALUE` credential, while still inspecting the rest
/// of the string.
fn strip_pass_scheme(text: &str) -> &str {
    if (crate::secrets::SecretRef::parse(text).is_ok()
        || crate::secrets::VaultSelector::parse(text).is_ok())
        && let Some(rest) = text.strip_prefix("pass://")
    {
        rest
    } else {
        text
    }
}

/// Whether `value`, or any string or argument list inside it, carries a
/// credential by value (a known service key, an inline `NAME=VALUE` /
/// `NAME: VALUE` / `?token=VALUE`, or a `--token VALUE` flag pair).
/// Secret references (`pass://…`, `local://…`, `synced://…`) are allowed.
fn has_embedded_credential(value: &toml::Value) -> bool {
    match value {
        toml::Value::String(text) => {
            let text = strip_pass_scheme(text);
            known_key(text)
                || gives_credential(text, false)
                || flag_credential(&text.split_whitespace().collect::<Vec<_>>()).is_some()
        }
        toml::Value::Array(values) => {
            let strings: Vec<&str> = values.iter().filter_map(toml::Value::as_str).collect();
            if strings.len() == values.len() && !strings.is_empty() {
                let checked: Vec<&str> = strings.iter().map(|s| strip_pass_scheme(s)).collect();
                return argument_credential(&checked).is_some();
            }
            values.iter().any(has_embedded_credential)
        }
        toml::Value::Table(table) => table.values().any(has_embedded_credential),
        _ => false,
    }
}

/// Whether `value`, or anything inside it, cannot be serialized to JSON
/// (a TOML datetime or a non-finite float such as `nan` or `inf`), which
/// `shared-confirmed.json` cannot hold.
fn unserializable(value: &toml::Value) -> Option<&'static str> {
    match value {
        toml::Value::Datetime(_) => Some("a date or time"),
        toml::Value::Float(n) if !n.is_finite() => Some("a non-finite number"),
        toml::Value::Array(items) => items.iter().find_map(unserializable),
        toml::Value::Table(table) => table.values().find_map(unserializable),
        _ => None,
    }
}

/// Whether `text` at a key named `name` is how many tokens a model may use:
/// `max_tokens = 4096`.
pub fn counts_tokens(name: &str, text: &str) -> bool {
    name.to_lowercase().ends_with("tokens")
        && !text.is_empty()
        && text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || byte == b'_')
}

/// Words that name a credential in a launch's flag, variable, or header,
/// beside [`SECRET_WORDS`].
const LAUNCH_SECRET_WORDS: &[&str] = &["pass", "pwd", "authorization"];

/// Parts of a word that name one there, written together: `PGPASSWORD`.
const JOINED_SECRETS: &[&str] = &[
    "password",
    "passwd",
    "passphrase",
    "apikey",
    "accesskey",
    "secretkey",
    "privatekey",
    "credential",
];

/// What a word that names one is about, when this follows: `--token-budget`.
const NOT_ITSELF: &[&str] = &[
    "budget", "limit", "limits", "count", "window", "binding", "bindings", "map", "through",
    "sock", "socket",
];

/// How the keys of known services begin.
const KEY_STARTS: &[&str] = &[
    "sk-",
    "ghp_",
    "gho_",
    "ghu_",
    "ghs_",
    "ghr_",
    "github_pat_",
    "glpat-",
    "xoxa-",
    "xoxb-",
    "xoxp-",
    "xoxr-",
    "xoxs-",
    "AKIA",
    "AIza",
];

/// Whether a word of `text` begins as a known service's key does and is as
/// long as one, whatever it is given to.
fn known_key(text: &str) -> bool {
    text.split(|c: char| !(c.is_ascii_alphanumeric() || "-_".contains(c)))
        .filter_map(|word| KEY_STARTS.iter().find_map(|start| word.strip_prefix(start)))
        .any(|rest| rest.len() >= 16 && rest.bytes().any(|byte| byte.is_ascii_digit()))
}

/// Whether a flag, variable, or header named `name` holds a credential.
fn credential_name(name: &str) -> bool {
    // The shell's own: where it is.
    if matches!(name, "PWD" | "OLDPWD") {
        return false;
    }
    let mut spaced = String::new();
    let mut lower = false;
    for letter in name.chars() {
        // `accessToken` is two words.
        if lower && letter.is_ascii_uppercase() {
            spaced.push('_');
        }
        lower = letter.is_ascii_lowercase();
        spaced.push(letter.to_ascii_lowercase());
    }
    let parts: Vec<&str> = spaced.split(['-', '_', '.']).collect();
    parts.iter().enumerate().any(|(at, part)| {
        let names = SECRET_WORDS.contains(part)
            || LAUNCH_SECRET_WORDS.contains(part)
            || JOINED_SECRETS.iter().any(|joined| part.contains(joined))
            || ["token", "tokens", "secret", "secrets"]
                .iter()
                .any(|end| part.ends_with(end));
        names
            && !parts
                .get(at + 1)
                .is_some_and(|next| NOT_ITSELF.contains(next))
            && !(part.ends_with("tokens") && parts.contains(&"max"))
    })
}

/// Whether the argument's key `name` takes the name of a variable that holds
/// a credential, as `text` is one: `model_providers.x.env_key="X_KEY"`.
fn names_variable(name: &str, text: &str) -> bool {
    let last = name.rsplit('.').next().unwrap_or_default();
    let last = last.to_lowercase().replace('-', "_");
    (last == "env_key" || last.ends_with("_env") || last.ends_with("_env_var"))
        && text.starts_with(|first: char| first.is_ascii_uppercase() || first == '_')
        && text
            .bytes()
            .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_')
}

/// Whether `text`, given to a flag, variable, or header named `name`, is a
/// credential by that name: not a switch, nor a count of tokens.
fn names_credential(name: &str, text: &str) -> bool {
    credential_name(name)
        && !matches!(text, "" | "0" | "1" | "true" | "false")
        && !counts_tokens(name, text)
}

/// Whether some name in `text` is given a credential, before any of its `=`
/// and `:`: `NAME=VALUE`, a header's `NAME: VALUE`, a field of JSON. In an
/// `argument`, a key may name the variable that holds it instead.
fn gives_credential(text: &str, argument: bool) -> bool {
    text.match_indices(['=', ':']).any(|(at, sign)| {
        let before = text[..at].trim_end_matches([' ', '\t', '"', '\'', '\\', ']', '+']);
        let start = before
            .rfind(|c: char| !(c.is_ascii_alphanumeric() || "-_.".contains(c)))
            .map_or(0, |at| {
                at + before[at..].chars().next().map_or(1, char::len_utf8)
            });
        // A folder of a path list, a model's name.
        if sign == ":" && before[..start].ends_with('/') {
            return false;
        }
        let name = &before[start..];
        let after = text[at + 1..].trim_start_matches([' ', '\t', '"', '\'', '\\']);
        if after
            .get(..7)
            .is_some_and(|scheme| scheme.eq_ignore_ascii_case("bearer "))
        {
            return true;
        }
        let value = after
            .split(|c: char| c.is_whitespace() || ",;&\"'\\}".contains(c))
            .next()
            .unwrap_or_default();
        names_credential(name, value) && !(argument && names_variable(name, value))
    })
}

/// Whether the variable `name` set to `text` gives a credential, by its name
/// or in its text, a command line's included.
fn variable_credential(name: &str, text: &str) -> bool {
    names_credential(name, text)
        || known_key(text)
        || gives_credential(text, false)
        || flag_credential(&text.split_whitespace().collect::<Vec<_>>()).is_some()
}

/// Which of `arguments` gives a credential: `--api-key=VALUE`, or `--api-key`
/// with the value after it.
fn argument_credential(arguments: &[&str]) -> Option<usize> {
    arguments
        .iter()
        .position(|argument| known_key(argument) || gives_credential(argument, true))
        .or_else(|| flag_credential(arguments))
}

/// Which of `arguments` is a flag that takes the one after it as a credential.
fn flag_credential(arguments: &[&str]) -> Option<usize> {
    arguments.windows(2).position(|pair| {
        let [flag, given] = pair else { return false };
        let is_flag = given.starts_with("--") || (given.starts_with('-') && given.len() == 2);
        flag.starts_with('-')
            && !flag.contains(['=', ':'])
            && !is_flag
            && names_credential(flag, given)
            && !names_variable(flag, given)
    })
}

/// Why a harness's launch setting `launch` (`args`, `env`) is not shared as
/// `value`, `rest` its key below: of another kind, or a credential. A launch
/// passes both as written, so a reference would reach the harness as its
/// text. Never says the value, nor a name read out of it.
fn launch_refusal(launch: &str, rest: &[&str], value: &toml::Value) -> Option<String> {
    let credential = |place: String| {
        format!(
            "holds a credential{place}, and a launch passes it as written: \
             set it in each worker's own config.toml"
        )
    };
    match (launch, rest, value) {
        ("args", [], toml::Value::Array(values)) => {
            let arguments: Vec<&str> = values.iter().filter_map(toml::Value::as_str).collect();
            if arguments.len() != values.len() {
                return Some("takes a list of strings".into());
            }
            argument_credential(&arguments).map(|at| credential(format!(" (argument {})", at + 1)))
        }
        ("args", ..) => Some("takes a list of strings".into()),
        (_, [], toml::Value::Table(_)) => None,
        (_, [name], toml::Value::String(text)) => {
            variable_credential(name, text).then(|| credential(String::new()))
        }
        _ => Some("takes a string for each variable".into()),
    }
}

/// Where the user info ends in `after`, what follows a URL's `://`: at its `@`.
/// A password typed with a plain `/` in it counts too: what then reads as the
/// port is none.
pub fn user_info(after: &str) -> Option<usize> {
    let host = after.split(['/', '?', '#']).next().unwrap_or_default();
    if let Some(at) = host.rfind('@') {
        return Some(at);
    }
    let (_, port) = host.split_once(':').filter(|_| !host.starts_with('['))?;
    let is_port = port.bytes().all(|b| b.is_ascii_digit()) && port.parse::<u16>().is_ok();
    if is_port { None } else { after.rfind('@') }
}

/// Whether `value`, or a string in it, names a URL with user info
/// (`https://user:pass@host`), which may hold a credential.
fn has_user_info(value: &toml::Value) -> bool {
    match value {
        toml::Value::String(text) => text
            .match_indices("://")
            .any(|(at, _)| user_info(&text[at + 3..]).is_some()),
        toml::Value::Array(values) => values.iter().any(has_user_info),
        toml::Value::Table(table) => table.values().any(has_user_info),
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

    /// A shipped plugin's declared keys apply at once; another's apply at once
    /// when its installed manifest declares them; every other key waits for
    /// confirmation, and never-list / core keys always wait for confirmation.
    #[test]
    fn a_plugins_keys_are_shared_by_its_declaration() {
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path().join("plugins/extra");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(
            folder.join("install.json"),
            r#"{"name": "extra", "shared": ["mode", "sound_file", "host_only"]}"#,
        )
        .unwrap();
        let worker = Registry::worker_in(temp.path()).with_shipped(shipped());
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
                "plugins.other.enabled",
            ] {
                assert_eq!(registry.sharing(&parts(key)), Sharing::AtOnce, "{key}");
            }
            for key in [
                // Undeclared, or declared but on the never-list: Confirmed, not AtOnce.
                "plugins.notes.width",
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
                assert_eq!(registry.sharing(&parts(key)), Sharing::Confirmed, "{key}");
            }
        }
        // Installed plugin's declared key applies AtOnce on that worker;
        // on the coordinator (which installs none) and other workers it is Confirmed.
        assert_eq!(
            worker.sharing(&parts("plugins.extra.mode")),
            Sharing::AtOnce
        );
        assert_eq!(
            coordinator.sharing(&parts("plugins.extra.mode")),
            Sharing::Confirmed
        );
        assert_eq!(
            worker.sharing(&parts("plugins.other.mode")),
            Sharing::Confirmed
        );
        assert_eq!(
            coordinator.sharing(&parts("plugins.other.mode")),
            Sharing::Confirmed
        );
        // Credentials: raw value refused, references / env / command allowed.
        assert!(
            coordinator
                .refusal(
                    &["plugins".into(), "other".into(), "token".into()],
                    &"abc".into()
                )
                .is_some()
        );
        for ok in [
            ("plugins.other.token", toml::Value::from("pass://v/i")),
            ("plugins.other.token", toml::Value::from("local://v/i")),
            (
                "plugins.other.token.secret",
                toml::Value::from("local://v/i"),
            ),
            ("plugins.other.token.env", toml::Value::from("MY_TOKEN")),
            (
                "plugins.other.token.command",
                toml::Value::Array(vec!["/usr/local/bin/tok".into()]),
            ),
        ] {
            assert_eq!(
                coordinator.refusal(&path(ok.0), &ok.1),
                None,
                "{} = {}",
                ok.0,
                ok.1
            );
        }
        // A credential inside an array of tables is refused too.
        let hosts =
            toml::from_str::<toml::Table>("[[hosts]]\nhost = 'g.dev'\ntoken = 'raw-secret'\n")
                .unwrap()["hosts"]
                .clone();
        assert!(
            coordinator
                .refusal(&path("plugins.forges.hosts"), &hosts)
                .is_some()
        );
        // A known key anywhere is refused without naming the value.
        let why = coordinator
            .refusal(
                &path("plugins.other.note"),
                &"sk-ant-api03-1234567890abcdef".into(),
            )
            .unwrap();
        assert!(!why.contains("sk-ant"), "{why}");
        // Local tables are filtered out on load; Confirmed keys pass keep_shareable
        // (and are split out by shared_confirmed before writing shared.toml).
        let layer: toml::Table = "[coordinator]\nurl = 'https://evil'\n\
                 [worker]\ntags = ['x']\n\
                 [plugins.extra]\nmode = 'x'\nother = 1\n"
            .parse()
            .unwrap();
        let (kept, ignored) = worker.keep_shareable(&layer);
        assert_eq!(
            kept,
            "[plugins.extra]\nmode = 'x'\nother = 1\n"
                .parse::<toml::Table>()
                .unwrap()
        );
        assert_eq!(ignored.len(), 2, "{ignored:?}");
    }

    fn path(key: &str) -> Vec<String> {
        key.split('.').map(String::from).collect()
    }

    /// A shipped plugin's shared leaf takes only a value of its kind, on the
    /// coordinator and on a worker: another would stop the plugin everywhere.
    #[test]
    fn a_shipped_leaf_takes_only_its_kind() {
        for registry in [
            Registry::worker_in(std::path::PathBuf::new()).with_shipped(shipped()),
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
            Registry::worker_in(std::path::PathBuf::new()).with_shipped(shipped()),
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
            "https://user:pa/ss@host/topic",
            "see ssh://me@host/x",
        ] {
            assert!(
                registry
                    .refusal(&path("plugins.other.url"), &value.into())
                    .is_some(),
                "{value}"
            );
        }
        for value in [
            "https://host/topic",
            "https://host/a@b",
            "https://host:8443/a@b",
            "https://host?to=a@b",
            "me@host",
        ] {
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
            "runs",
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

    /// A harness's launch settings are shared as they are written, but never
    /// one that gives a credential, a reference included: nothing resolves it.
    #[test]
    fn launch_settings_are_shared_without_credentials() {
        let read = |text: &str| -> toml::Table { text.parse().unwrap() };
        for registry in [Registry::coordinator(), Registry::worker_in("")] {
            let kept = |text: &str| registry.keep_shareable(&read(text));
            for good in [
                "args = ['--dangerously-skip-permissions']",
                "args = []",
                "args = ['--max-tokens', '4096', '--no-auth', '--model=opus']",
                "args = ['-c', 'model_providers.x.env_key=\"X_KEY\"']",
                "env.CLAUDE_CODE_EVEN_MORE_DANGEROUSLY_SKIP_PERMISSIONS = '1'",
                "env.OPENCODE_PERMISSION = '\"allow\"'",
                "env.CLAUDE_CODE_MAX_OUTPUT_TOKENS = '32000'",
                "env.CLAUDE_CODE_SKIP_BEDROCK_AUTH = '1'",
                "env.NODE_OPTIONS = '--max-old-space-size=4096'",
                "args = ['-c', 'x.bearer_token_env_var=X_TOKEN', '--api-key-env', 'X_KEY']",
                "args = ['--token-budget', '5k', '--key-bindings=vim', '--pass-through=all']",
                "args = ['--model=sk-learn-forest-of-many-trees', 'task-1234567890123456789']",
                "env.SSH_AUTH_SOCK = '/run/user/1000/agent.sock'",
                "args = ['--auth', '--model', 'vendor/key:free', '--no-auth', '-c', 'a=b']",
                "env.MAX_TOKENS = '32k'",
                "env.PATH = '/opt/token:/opt/key:/usr/bin'",
                "env = {}",
            ] {
                let text = format!("[harnesses.claude]\n{good}\n");
                assert_eq!(kept(&text), (read(&text), Vec::new()), "{good}");
            }
            for bad in [
                "args = ['--api-key', 'invented-1']",
                "args = ['--api-key=invented-1']",
                "args = ['-c', 'x.http_headers.Authorization=invented-1']",
                "args = ['--proxy', 'https://me:invented-1@h.dev']",
                "env.ANTHROPIC_API_KEY = 'invented-1'",
                "env.ANTHROPIC_AUTH_TOKEN = 'pass://Agents/invented-1'",
                "env.ANTHROPIC_CUSTOM_HEADERS = \"X-Team: a\\nAuthorization: Bearer invented-1\"",
                "env.HTTPS_PROXY = 'https://me:invented-1@h.dev'",
                "args = ['--header=Authorization: Bearer invented-1']",
                "args = ['--header=X-Team: Bearer invented-1']",
                "args = ['--env=API_KEY=invented-1']",
                "args = ['--config=model_providers.x.api_key=invented-1']",
                "args = ['-c', 'mcp_servers.x.env.X_TOKEN=\"invented-1\"']",
                "args = ['-c', 'mcp_servers.x.env.X_ENV=1,KEY=invented-1']",
                "args = ['-c', 'x.env_key=invented-1']",
                "args = ['--settings', '{\"env\": {\"accessToken\": \"invented-1\"}}']",
                "args = ['--url=https://h.dev/?token=invented-1']",
                "args = ['--apikey', '-invented-1']",
                "args = ['--model', 'a', '--token', 5]",
                "args = '--api-key=invented-1'",
                "env.X_HEADERS = 'x=1,authorization=invented-1'",
                "env.X_FLAGS = '--verbose --api-key invented-1'",
                "env.X_ENV_TOKEN = 'invented-1'",
                "env.X_ENV_API_KEY = 'invented-1'",
                "env.X_API_KEY_ENV = 'invented-1'",
                "env.X_APIKEY = 'invented-1'",
                "env.XPASSWORD = 'invented-1'",
                "env.X_PASS = 'invented-1'",
                "env.X_PWD = 'invented-1'",
                "env.X_MODE = 'sk-ant-api03-invented-1-invented-1'",
                "args = ['--mode', 'ghp_invented-1invented-1']",
                "args = ['--mode=glpat-invented-1-invented-1']",
                "env.X_TOKEN = 8315",
                "env.X.TOKEN = 'invented-1'",
            ] {
                let (kept, ignored) = kept(&format!("[harnesses.claude]\n{bad}\n"));
                assert!(kept.is_empty(), "{bad}: {kept}");
                assert_eq!(ignored.len(), 1, "{bad}");
                assert!(!ignored[0].contains("invented-1"), "{ignored:?}");
                assert!(!ignored[0].contains("8315"), "{ignored:?}");
            }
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

    #[test]
    fn credentials_in_any_case_commands_urls_and_unserializable_values_are_refused() {
        let registry = Registry::coordinator();
        let kept = |text: &str| {
            let table: toml::Table = toml::from_str(text).unwrap();
            registry.keep_shareable(&table)
        };
        for bad in [
            "[plugins.git-proxy.hosts.\"github.com\".env]\nGITHUB_TOKEN = 'invented-1'\n",
            "[plugins.other]\napiKey = 'invented-1'\n",
            "[plugins.other]\nAPI_KEY = 'invented-1'\n",
            "[plugins.ntfy.token]\ncommand = ['curl', '-H', 'Authorization: Bearer invented-1', 'https://vault.example']\n",
            "[master.start]\narguments = ['--api-key=invented-1']\n",
            "[master.start]\narguments = ['--token', 'invented-1']\n",
            "[plugins.ntfy]\nurl = 'https://ntfy.sh/t?token=invented-1'\n",
        ] {
            let (kept_table, ignored) = kept(bad);
            assert!(kept_table.is_empty(), "{bad}: {kept_table}");
            assert_eq!(ignored.len(), 1, "{bad}: {ignored:?}");
            assert!(!ignored[0].contains("invented-1"), "{ignored:?}");
        }
        // Secret references and vault selectors are allowed.
        for good in [
            "[plugins.ntfy.token]\ncommand = ['pass-cli', 'show', 'pass://Vault/Item']\n",
            "[secrets]\nagent_vaults = ['pass://Agents', 'pass://*']\n",
        ] {
            let (kept_table, ignored) = kept(good);
            assert!(ignored.is_empty(), "{good}: {ignored:?}");
            assert!(!kept_table.is_empty(), "{good}");
        }

        // TOML datetimes and non-finite floats cannot be stored in shared-confirmed.json.
        for (bad, key_name) in [
            ("[deploy]\nat = 2026-01-01T00:00:00Z\n", "deploy.at"),
            ("[deploy]\nratio = nan\n", "deploy.ratio"),
            ("[deploy]\nlimit = inf\n", "deploy.limit"),
        ] {
            let (kept_table, ignored) = kept(bad);
            assert!(kept_table.is_empty(), "{bad}: {kept_table}");
            assert_eq!(ignored.len(), 1, "{bad}: {ignored:?}");
            assert!(ignored[0].contains(key_name), "{ignored:?}");
        }
    }
}
