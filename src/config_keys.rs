//! The config files' schemas, `docs/schema/config.schema.json` (the worker's
//! `config.toml`) and `docs/schema/coordinator.schema.json` (`coordinator.toml`),
//! from their types. `tests/config_docs.py` builds the configuration pages from
//! them; `config_reference_is_current` keeps them so, `UPDATE_SCHEMA=1` rewrites
//! them, and `config_examples_are_valid` reads every config example in the docs
//! as the worker and the coordinator do. Each key of `config.toml`'s schema
//! says whether a coordinator may share it (`x-shared`, from
//! `vendetta_base::settings::shared`), which `vendetta config show` reads too.

use serde_json::Value;
#[cfg(test)]
use std::path::Path;

#[cfg(test)]
/// A schema file, and how to make its schema.
type SchemaFile = (&'static str, fn() -> Value);

#[cfg(test)]
/// The worker's and the coordinator's config files, with their schema files.
const FILES: [SchemaFile; 2] = [
    ("docs/schema/config.schema.json", config_schema),
    ("docs/schema/coordinator.schema.json", || {
        schema::<vendetta_base::settings::coordinator_file::Config>()
    }),
];

#[cfg(test)]
/// `config.toml`'s schema, each key marked with whether it is shared.
fn config_schema() -> Value {
    let mut schema = with_plugins(schema::<vendetta_base::config::Config>());
    // The plugins' marks as their files hold them, not as last compiled.
    let registry =
        vendetta_protocol::shared_keys::Registry::worker().with_shipped(shipped_declarations());
    mark_shared(&mut schema, &mut Vec::new(), &registry);
    schema
}

#[cfg(test)]
/// The shipped plugins' shared keys, from their `docs/schema/plugins` files.
fn shipped_declarations() -> vendetta_protocol::shared_keys::Declarations {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/schema/plugins");
    vendetta_protocol::plugin_settings::declarations(&dir).unwrap_or_else(|error| panic!("{error}"))
}

#[cfg(test)]
/// Marks each key below `node`, at `path` (`*` any name), `x-shared`: `yes`;
/// `enforced`, only the coordinator's while joined; `some`, a table with
/// shared keys below it. A key of this worker's own has none.
fn mark_shared(
    node: &mut Value,
    path: &mut Vec<String>,
    registry: &vendetta_protocol::shared_keys::Registry,
) {
    use vendetta_base::settings::shared::{Sharing, partly_shared};
    if !path.is_empty() {
        let parts: Vec<&str> = path.iter().map(String::as_str).collect();
        // A map whose every entry is shared is shared whole.
        let map = node
            .get("additionalProperties")
            .is_some_and(serde_json::Value::is_object)
            && registry.sharing(&[parts.as_slice(), &["*"]].concat()) == Sharing::Shared;
        let shared = match registry.sharing(&parts) {
            Sharing::Shared => "yes",
            Sharing::HostOnly if map => "yes",
            Sharing::Enforced => "enforced",
            Sharing::HostOnly if partly_shared(&parts) || registry.shared_below(&parts) => "some",
            Sharing::HostOnly => "",
        };
        if let Some(object) = node.as_object_mut() {
            // A plugin's own mark (`true`) becomes the registry's word.
            object.remove("x-shared");
            if !shared.is_empty() {
                object.insert("x-shared".into(), Value::from(shared));
            }
        }
    }
    // What a shared key holds is shared with it.
    if path.first().is_some_and(|first| first == "placement") {
        return;
    }
    if let Some(properties) = node.get_mut("properties").and_then(Value::as_object_mut) {
        for (name, field) in properties.iter_mut() {
            path.push(name.clone());
            mark_shared(field, path, registry);
            path.pop();
        }
    }
    if let Some(named) = node
        .get_mut("additionalProperties")
        .filter(|named| named.is_object())
    {
        path.push("*".into());
        mark_shared(named, path, registry);
        path.pop();
    }
    for key in ["anyOf", "oneOf"] {
        if let Some(choices) = node.get_mut(key).and_then(Value::as_array_mut) {
            for choice in choices {
                mark_inner(choice, path, registry);
            }
        }
    }
    if let Some(items) = node.get_mut("items") {
        mark_inner(items, path, registry);
    }
}

#[cfg(test)]
/// The keys below a variant or a list's entries, at the same `path`.
fn mark_inner(
    node: &mut Value,
    path: &mut Vec<String>,
    registry: &vendetta_protocol::shared_keys::Registry,
) {
    if let Some(properties) = node.get_mut("properties").and_then(Value::as_object_mut) {
        for (name, field) in properties.iter_mut() {
            path.push(name.clone());
            mark_shared(field, path, registry);
            path.pop();
        }
    }
    if let Some(named) = node
        .get_mut("additionalProperties")
        .filter(|named| named.is_object())
    {
        path.push("*".into());
        mark_shared(named, path, registry);
        path.pop();
    }
}

/// The schema of `config.toml`'s key `key` (dotted, any part a name), if it has one.
fn key_schema(key: &str) -> Option<Value> {
    let mut at = schema::<vendetta_base::config::Config>();
    for part in key.split('.') {
        let next = [&at]
            .into_iter()
            .chain(
                ["anyOf", "oneOf"]
                    .iter()
                    .filter_map(|choice| at[*choice].as_array())
                    .flatten(),
            )
            .find_map(|node| {
                node["properties"]
                    .get(part)
                    .or_else(|| {
                        node.get("additionalProperties")
                            .filter(|named| named.is_object())
                    })
                    .cloned()
            })?;
        at = next;
    }
    Some(at)
}

/// The default of `config.toml`'s key `key` (dotted, any part a name), as
/// TOML writes it; none when it has none or is unknown.
pub(crate) fn default_of(key: &str) -> Option<String> {
    let default = key_schema(key)?.get("default").cloned()?;
    match default {
        Value::Null => None,
        Value::Object(table) if table.is_empty() => None,
        value => toml::Value::try_from(value)
            .ok()
            .map(|value| value.to_string()),
    }
}

/// Whether `config.toml` takes the key `key` (dotted, any part a name).
pub(crate) fn known(key: &str) -> bool {
    key_schema(key).is_some()
}

fn schema<T: schemars::JsonSchema>() -> Value {
    let settings = schemars::generate::SchemaSettings::draft2020_12().with(|settings| {
        settings.inline_subschemas = true;
    });
    settings
        .into_generator()
        .into_root_schema_for::<T>()
        .to_value()
}

/// `[plugins.NAME]` of each plugin Vendetta ships, from its
/// `docs/schema/plugins/NAME.schema.json` (each plugin's `settings_schema_is_current`
/// writes it): the worker's `command`, `enabled`, and `source`, then the plugin's own keys, and no
/// other. A plugin Vendetta does not ship takes the manifest keys and its own.
#[cfg(test)]
fn with_plugins(mut config: Value) -> Value {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/schema/plugins");
    let plugins = &mut config["properties"]["plugins"];
    let any = plugins["additionalProperties"].clone();
    let mut named = serde_json::Map::new();
    let mut missing = Vec::new();
    for name in vendetta_plugins::shipped_with_settings() {
        let Ok(text) = std::fs::read_to_string(dir.join(format!("{name}.schema.json"))) else {
            missing.push(name);
            continue;
        };
        let own: Value = serde_json::from_str(&text).unwrap();
        assert!(
            own.get("$defs").is_none(),
            "{name}: a plugin's settings schema holds no $defs"
        );
        let mut properties = serde_json::Map::new();
        for key in ["command", "enabled", "source"] {
            properties.insert(key.into(), any["properties"][key].clone());
        }
        for (key, value) in own["properties"].as_object().into_iter().flatten() {
            assert!(
                !properties.contains_key(key),
                "{name}: `{key}` is the worker's; skip it in the plugin's schema"
            );
            properties.insert(key.clone(), value.clone());
        }
        named.insert(
            name.into(),
            serde_json::json!({
                "type": "object",
                "description": own["description"],
                "properties": properties,
                "additionalProperties": false,
            }),
        );
    }
    assert!(
        missing.is_empty(),
        "no docs/schema/plugins/NAME.schema.json for {missing:?}: give each plugin's settings \
         type a settings_schema_is_current test (website/AGENTS.md)"
    );
    plugins["properties"] = Value::Object(named);
    config
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn root() -> &'static Path {
        Path::new(env!("CARGO_MANIFEST_DIR"))
    }

    /// The schema files are the config types'; `UPDATE_SCHEMA=1` rewrites them.
    /// `python3 tests/config_docs.py --write` runs this, then the pages.
    #[test]
    fn config_reference_is_current() {
        let mut stale = Vec::new();
        for (file, schema) in FILES {
            let path = root().join(file);
            let expected = serde_json::to_string_pretty(&schema()).unwrap() + "\n";
            if vendetta_instance::var_os("UPDATE_SCHEMA").is_some() {
                std::fs::write(&path, &expected).unwrap();
            }
            if std::fs::read_to_string(&path).unwrap_or_default() != expected {
                stale.push(file);
            }
        }
        // The shipped plugins' shared keys, as the worker and coordinator read them.
        let table = "crates/protocol/src/plugin_shared_keys.rs";
        let expected = vendetta_protocol::plugin_settings::shared_table(&shipped_declarations());
        let path = root().join(table);
        if vendetta_instance::var_os("UPDATE_SCHEMA").is_some() {
            std::fs::write(&path, &expected).unwrap();
        }
        if std::fs::read_to_string(&path).unwrap_or_default() != expected {
            stale.push(table);
        }
        assert!(
            stale.is_empty(),
            "{stale:?} stale; run python3 tests/config_docs.py --write"
        );
    }

    /// The pages whose TOML examples are config: `docs/*.md`, and the docs
    /// site's own pages, those not copied from `docs/`.
    fn pages() -> Vec<PathBuf> {
        let mut pages = Vec::new();
        for (dir, nested) in [("docs", false), ("website/docs/src/content/docs", true)] {
            let mut stack = vec![root().join(dir)];
            while let Some(dir) = stack.pop() {
                for entry in std::fs::read_dir(&dir).unwrap() {
                    let path = entry.unwrap().path();
                    if path.is_dir() {
                        if nested {
                            stack.push(path);
                        }
                    } else if path
                        .extension()
                        .is_some_and(|ext| ext == "md" || ext == "mdx")
                        && !std::fs::read_to_string(&path)
                            .unwrap()
                            .contains("Generated by")
                    {
                        pages.push(path);
                    }
                }
            }
        }
        pages.sort();
        pages
    }

    /// Each ```toml block of `text`, with its line, and the file it is a part of:
    /// the name on its first line's comment (`# coordinator.toml`), else `config.toml`.
    /// `tests/config_docs.py` reads them the same way.
    fn blocks(text: &str) -> Vec<(usize, String, String)> {
        let mut blocks = Vec::new();
        let mut lines = text.lines().enumerate();
        while let Some((at, line)) = lines.next() {
            if line.trim_start() != "```toml" {
                continue;
            }
            let indent = line.len() - line.trim_start().len();
            let body: Vec<&str> = lines
                .by_ref()
                .map(|(_, line)| line)
                .take_while(|line| line.trim_start() != "```")
                .map(|line| line.get(indent..).unwrap_or(line.trim_start()))
                .collect();
            let file = body
                .iter()
                .find(|line| !line.trim().is_empty())
                .and_then(|line| line.strip_prefix('#'))
                .and_then(|comment| comment.split_whitespace().next())
                .filter(|word| word.ends_with(".toml"))
                .map(|word| word.rsplit('/').next().unwrap().to_owned())
                .unwrap_or_else(|| "config.toml".into());
            blocks.push((at + 1, file, body.join("\n")));
        }
        blocks
    }

    /// Every config example in the docs, and config.example.toml, is read as
    /// `vendetta config check` and the coordinator read their file.
    #[test]
    fn config_examples_are_valid() {
        let mut failures = Vec::new();
        let mut checked = 0;
        let check = |file: &str, toml: &str| -> anyhow::Result<()> {
            match file {
                "coordinator.toml" => {
                    vendetta_base::settings::coordinator_file::Config::parse(toml).map(drop)
                }
                _ => vendetta_base::config::Config::parse(toml, Path::new(file)).map(drop),
            }
        };
        let example = root().join("config.example.toml");
        if let Err(error) = check("config.toml", &std::fs::read_to_string(&example).unwrap()) {
            failures.push(format!("config.example.toml: {error:#}"));
        }
        for page in pages() {
            let text = std::fs::read_to_string(&page).unwrap();
            for (line, file, toml) in blocks(&text) {
                if file != "config.toml" && file != "coordinator.toml" {
                    continue;
                }
                checked += 1;
                if let Err(error) = check(&file, &toml) {
                    let page = page.strip_prefix(root()).unwrap().display();
                    failures.push(format!("{page}:{line} ({file}): {error:#}"));
                }
            }
        }
        assert!(checked > 50, "only {checked} config examples found");
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    /// Every key the shared layer's registry names is one the keys page lists
    /// (a plugin's own keys aside, which its table holds).
    #[test]
    fn the_shared_registry_names_documented_keys() {
        use vendetta_base::settings::shared::{HOST_ONLY, SHARED};
        let text = std::fs::read_to_string(root().join("docs/configuration-keys.md")).unwrap();
        for pattern in SHARED.iter().chain(HOST_ONLY) {
            if pattern.starts_with("plugins.") {
                continue;
            }
            let parts: Vec<&str> = pattern
                .split('.')
                .map(|part| if part == "*" { "NAME" } else { part })
                .collect();
            let (last, table) = parts.split_last().unwrap();
            let forms = [
                format!("| `[{}]` |", parts.join(".")),
                format!("| `[{}] {last}` |", table.join(".")),
                format!("| `{}` |", parts.join(".")),
                format!("| `[[{}]]` |", parts.join(".")),
                format!("| `[{}.NAME]` |", parts.join(".")),
            ];
            assert!(
                forms.iter().any(|form| text.contains(form.as_str())),
                "{pattern} names no key of docs/configuration-keys.md"
            );
        }
    }

    /// Each pattern of the shared registry names a key `config.toml` takes.
    #[test]
    fn the_shared_registry_names_real_keys() {
        use vendetta_base::settings::shared::{HOST_ONLY, SHARED};
        for pattern in SHARED.iter().chain(HOST_ONLY) {
            if pattern.starts_with("plugins.") {
                continue;
            }
            assert!(known(pattern), "{pattern} names no key of config.toml");
        }
        assert!(!known("auto_delete.nope"));
        assert_eq!(default_of("auto_delete.after").as_deref(), Some("\"72h\""));
        assert_eq!(default_of("harnesses.claude.models"), None);
        let schema = config_schema();
        assert_eq!(schema["properties"]["placement"]["x-shared"], "enforced");
        assert_eq!(schema["properties"]["auto_delete"]["x-shared"], "yes");
        assert!(
            schema["properties"]["coordinator"]
                .get("x-shared")
                .is_none()
        );
    }

    #[test]
    fn blocks_name_their_file() {
        let text = "a\n```toml\n# ~/.config/vendetta/coordinator.toml\n[coordinator]\n```\n\
                    ```toml\n[teams]\n```\n  ```toml\n  # vendetta.toml\n  x = 1\n  ```\n";
        let found: Vec<_> = blocks(text)
            .into_iter()
            .map(|(line, file, _)| (line, file))
            .collect();
        assert_eq!(
            found,
            [
                (2, "coordinator.toml".into()),
                (6, "config.toml".into()),
                (9, "vendetta.toml".into())
            ]
        );
    }
}
