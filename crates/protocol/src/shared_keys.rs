//! Which keys of `config.toml` the coordinator's shared layer may set (the
//! registry), which take only a `pass://` reference there, and the layer
//! with only those: what every reader of `shared.toml` applies
//! (`config::layered`). `vendetta_base::settings::shared` checks entries
//! against it.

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
    // A plugin's: by name only, never its program, files, or anything else
    // it reads (`executable`, `vault`, ...); each other key stays each worker's.
    "plugins.*.enabled",
    "plugins.*.secret_approvals",
    // Where a plugin is installed from where it is enabled, and the commit an
    // owner's confirmation pinned (docs/coordinator.md, "Fleet installs").
    "plugins.*.source",
    "plugins.*.commit",
];

/// Keys under [`SHARED`] that stay host-only: a host name and a local folder.
pub const HOST_ONLY: &[&str] = &["notifications.label", "workflows.*.path"];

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
        .is_some_and(|first| crate::config::ENFORCED.contains(first))
    {
        return Sharing::Enforced;
    }
    if HOST_ONLY.iter().any(|pattern| matches(pattern, path)) {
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
