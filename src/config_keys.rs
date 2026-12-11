//! The configuration reference, `docs/configuration-keys.md`: every key
//! `config.toml` takes, with its type, default, and what it sets, from the
//! config types' schema (`config::Config`). `config_reference_is_current`
//! keeps the file so; `UPDATE_SCHEMA=1` rewrites it.

use serde_json::Value;

/// The reference, as Markdown.
pub(crate) fn reference() -> String {
    let settings = schemars::generate::SchemaSettings::draft2020_12().with(|settings| {
        settings.inline_subschemas = true;
    });
    let schema = settings
        .into_generator()
        .into_root_schema_for::<vendetta_base::config::Config>()
        .to_value();
    let mut rows = Vec::new();
    table(&schema, &[], &mut rows);
    let mut text = String::from(
        "# Configuration keys\n\n\
         <!-- Generated from the config types (crates/base/src/config.rs) by \
         `UPDATE_SCHEMA=1 cargo test -p vendetta config_reference`. Do not edit. -->\n\n\
         Every key `~/.config/vendetta/config.toml` takes, with its default. \
         [Configuration](configuration.md) says how the file applies and links each table's \
         guide. `NAME` in a table stands for any name, as in `[plugins.NAME]`; a table \
         listed as `table` takes keys of its own, which its guide lists. \
         Shared says whether a coordinator may set it for every worker \
         ([shared settings](coordinator.md#shared-settings)): `yes`; `enforced`, only the \
         coordinator while joined; `some`, a table with shared keys below it; blank, this \
         worker's own.\n\n\
         | Key | Type | Default | Shared | What it sets |\n| --- | --- | --- | --- | --- |\n",
    );
    for row in rows {
        text.push_str(&row);
        text.push('\n');
    }
    text
}

/// The reference's default of the key `key` (dotted, any part a name),
/// as its Default column writes it; none when it has none or is unknown.
pub(crate) fn default_of(key: &str) -> Option<String> {
    let text = reference();
    let parts: Vec<&str> = key.split('.').collect();
    // Each part may be a name the reference writes `NAME`.
    let mut candidates: Vec<Vec<String>> = vec![Vec::new()];
    for part in &parts {
        candidates = candidates
            .into_iter()
            .flat_map(|prefix| {
                [part.to_string(), "NAME".to_string()].map(|next| {
                    let mut path = prefix.clone();
                    path.push(next);
                    path
                })
            })
            .collect();
    }
    candidates.iter().find_map(|path| {
        let (last, table) = path.split_last()?;
        let key = if table.is_empty() {
            format!("| `{last}` |")
        } else {
            format!("| `[{}] {last}` |", table.join("."))
        };
        let line = text.lines().find(|line| line.starts_with(&key))?;
        let default = line.split(" | ").nth(2)?.trim().trim_matches('`');
        (!default.is_empty()).then(|| default.to_owned())
    })
}

/// Whether the reference lists `key` (dotted, any part a name) at all.
pub(crate) fn known(key: &str) -> bool {
    let text = reference();
    let parts: Vec<&str> = key.split('.').collect();
    text.lines().any(|line| {
        let Some(cell) = line.split(" | ").next() else {
            return false;
        };
        let cell = cell.trim_start_matches("| ").replace(['`', '[', ']'], "");
        let named: Vec<&str> = cell.split(['.', ' ']).collect();
        named.len() == parts.len()
            && named
                .iter()
                .zip(&parts)
                .all(|(have, want)| *have == "NAME" || have == want)
    })
}

/// The Shared column: whether the coordinator's shared layer may set the
/// key at `path` (`NAME` any name), by the registry
/// (`vendetta_base::settings::shared`).
fn shared(path: &[String]) -> &'static str {
    use vendetta_base::settings::shared::{Sharing, partly_shared, sharing};
    let parts: Vec<&str> = path
        .iter()
        .map(|part| if part == "NAME" { "*" } else { part.as_str() })
        .collect();
    match sharing(&parts) {
        Sharing::Shared => "yes",
        Sharing::Enforced => "enforced",
        Sharing::HostOnly if partly_shared(&parts) => "some",
        Sharing::HostOnly => "",
    }
}

/// A schema without its `null` alternative.
fn real(schema: &Value) -> &Value {
    for key in ["anyOf", "oneOf"] {
        if let Some(choices) = schema[key].as_array() {
            let real: Vec<&Value> = choices.iter().filter(|c| c["type"] != "null").collect();
            if let [only] = real.as_slice() {
                return only;
            }
        }
    }
    schema
}

fn kinds(schema: &Value) -> Vec<&str> {
    match &schema["type"] {
        Value::String(kind) => vec![kind.as_str()],
        Value::Array(kinds) => kinds
            .iter()
            .filter_map(Value::as_str)
            .filter(|kind| *kind != "null")
            .collect(),
        _ => Vec::new(),
    }
}

fn is_table(schema: &Value) -> bool {
    schema["properties"].is_object()
}

/// What a key holds, in a few words.
fn kind(schema: &Value) -> String {
    let schema = real(schema);
    let values: Vec<String> = schema["enum"]
        .as_array()
        .into_iter()
        .flatten()
        .chain(
            schema["oneOf"]
                .as_array()
                .into_iter()
                .flatten()
                .flat_map(|choice| {
                    choice
                        .get("const")
                        .into_iter()
                        .chain(choice["enum"].as_array().into_iter().flatten())
                }),
        )
        .map(|value| format!("`{value}`"))
        .collect();
    if !values.is_empty() {
        return values.join(", ");
    }
    match kinds(schema).first().copied() {
        Some("array") => format!("list of {}", kind(&schema["items"])),
        Some("object") => "table".into(),
        Some("integer") => "integer".into(),
        Some("number") => "number".into(),
        Some("boolean") => "boolean".into(),
        Some("string") => "string".into(),
        _ => "value".into(),
    }
}

/// A default as TOML writes it; none for an absent optional value.
fn default(schema: &Value) -> String {
    match &schema["default"] {
        Value::Null => String::new(),
        Value::Array(items) if items.is_empty() => "`[]`".into(),
        Value::Object(map) if map.is_empty() => String::new(),
        value => format!("`{value}`"),
    }
}

/// A description on one line, safe in a table cell.
fn words(schema: &Value) -> String {
    schema["description"]
        .as_str()
        .unwrap_or_default()
        .split("\n\n")
        .next()
        .unwrap_or_default()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .replace('|', "\\|")
}

fn table(schema: &Value, path: &[String], rows: &mut Vec<String>) {
    // A table that also takes any name, as `[harnesses.NAME]` beside its keys.
    let named = &schema["additionalProperties"];
    if !path.is_empty() && is_table(real(named)) {
        let mut inner = path.to_vec();
        inner.push("NAME".into());
        rows.push(format!(
            "| `[{}]` | table | | {} | {} |",
            inner.join("."),
            shared(&inner),
            words(real(named))
        ));
        table(real(named), &inner, rows);
    }
    let Some(properties) = schema["properties"].as_object() else {
        return;
    };
    for (name, field) in properties {
        let field_real = real(field);
        let described = if words(field).is_empty() {
            words(field_real)
        } else {
            words(field)
        };
        let mut inner: Vec<String> = path.to_vec();
        inner.push(name.clone());
        if is_table(field_real) {
            rows.push(format!(
                "| `[{}]` | table | | {} | {described} |",
                inner.join("."),
                shared(&inner)
            ));
            table(field_real, &inner, rows);
            continue;
        }
        let map = &field_real["additionalProperties"];
        if kinds(field_real).contains(&"object") && map.is_object() {
            let entry = real(map);
            inner.push("NAME".into());
            if is_table(entry) {
                rows.push(format!(
                    "| `[{}]` | table | | {} | {described} |",
                    inner.join("."),
                    shared(&inner)
                ));
                table(entry, &inner, rows);
            } else {
                rows.push(format!(
                    "| `[{}]` | {} | | {} | {described} |",
                    inner.join("."),
                    kind(entry),
                    shared(&inner)
                ));
            }
            continue;
        }
        if kind(field) == "table" {
            rows.push(format!(
                "| `[{}]` | table | | {} | {described} |",
                inner.join("."),
                shared(&inner)
            ));
            continue;
        }
        let key = match path {
            [] => format!("`{name}`"),
            _ => format!("`[{}] {name}`", path.join(".")),
        };
        rows.push(format!(
            "| {key} | {} | {} | {} | {described} |",
            kind(field),
            default(field),
            shared(&inner)
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// docs/configuration-keys.md is this reference; `UPDATE_SCHEMA=1` rewrites it.
    #[test]
    fn config_reference_is_current() {
        let path =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/configuration-keys.md");
        let expected = reference();
        if vendetta_instance::var_os("UPDATE_SCHEMA").is_some() {
            std::fs::write(&path, &expected).unwrap();
        }
        let current = std::fs::read_to_string(&path).unwrap_or_default();
        assert!(
            current == expected,
            "{} is stale; run UPDATE_SCHEMA=1 cargo test -p vendetta config_reference",
            path.display()
        );
    }

    #[test]
    fn the_reference_has_keys_with_their_defaults() {
        let text = reference();
        for row in [
            "| `[teams] remind_after` | string | `\"15m\"` | yes |",
            "| `[auto_delete] ephemeral_after` | string | `\"30m\"` | yes |",
            "| `[schedules] keep_finished` | integer | `20` | yes |",
            "| `[launch] window` | list of string | `[]` |  |",
            "| `placement` | list of table | `[]` | enforced |",
            "| `[harnesses.NAME]` | table | | some |",
        ] {
            assert!(text.contains(row), "{row} not in\n{text}");
        }
        assert!(text.contains("| `[plugins.NAME]` |"), "{text}");
    }

    /// Every key the shared layer's registry names is one the reference lists
    /// (a plugin's own keys aside, which its table holds).
    #[test]
    fn the_shared_registry_names_real_keys() {
        use vendetta_base::settings::shared::{HOST_ONLY, SHARED};
        let text = reference();
        for pattern in SHARED.iter().chain(HOST_ONLY) {
            if pattern.starts_with("plugins.") {
                continue;
            }
            let parts: Vec<String> = pattern
                .split('.')
                .map(|part| {
                    if part == "*" {
                        "NAME".into()
                    } else {
                        part.to_owned()
                    }
                })
                .collect();
            let (last, table) = parts.split_last().unwrap();
            let forms = [
                format!("| `[{}]` |", parts.join(".")),
                format!("| `[{}] {last}` |", table.join(".")),
                format!("| `{}` |", parts.join(".")),
                format!("| `[{}.NAME]` |", parts.join(".")),
            ];
            assert!(
                forms.iter().any(|form| text.contains(form.as_str())),
                "{pattern} names no key of the reference"
            );
        }
    }
}
