//! The config files' schemas, `docs/schema/config.schema.json` (the worker's
//! `config.toml`) and `docs/schema/coordinator.schema.json` (`coordinator.toml`),
//! from their types. `tests/config_docs.py` builds the configuration pages from
//! them; `config_reference_is_current` keeps them so, `UPDATE_SCHEMA=1` rewrites
//! them, and `config_examples_are_valid` reads every config example in the docs
//! as the worker and the coordinator do.

use serde_json::Value;
use std::path::Path;

/// A schema file, and how to make its schema.
type SchemaFile = (&'static str, fn() -> Value);

/// The worker's and the coordinator's config files, with their schema files.
const FILES: [SchemaFile; 2] = [
    ("docs/schema/config.schema.json", || {
        with_plugins(schema::<vendetta_base::config::Config>())
    }),
    ("docs/schema/coordinator.schema.json", || {
        schema::<vendetta_base::settings::coordinator_file::Config>()
    }),
];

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
/// writes it): the worker's `command` and `enabled`, then the plugin's own keys, and no
/// other. A plugin Vendetta does not ship takes the manifest keys and its own.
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
        for key in ["command", "enabled"] {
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
         type a settings_schema_is_current test (docs/dev/worker.md)"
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
