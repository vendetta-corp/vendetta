//! The config files' schemas, `docs/schema/config.schema.json` (the worker's
//! `config.toml`) and `docs/schema/coordinator.schema.json` (`coordinator.toml`),
//! from their types. `tests/config_docs.py` builds the configuration pages from
//! them; `config_reference_is_current` keeps them so, `UPDATE_SCHEMA=1` rewrites
//! them, and `config_examples_are_valid` reads every config example in the docs
//! as the worker and the coordinator do.

use serde_json::Value;

/// A schema file, and how to make its schema.
type SchemaFile = (&'static str, fn() -> Value);

/// The worker's and the coordinator's config files, with their schema files.
const FILES: [SchemaFile; 2] = [
    ("docs/schema/config.schema.json", || {
        let mut schema = schema::<vendetta_base::config::Config>();
        annotate_shared(&mut schema, &[]);
        schema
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

/// Marks each key of `config.toml` a coordinator may set for every worker
/// with `x-shared` (the pages' Shared column), by the shared layer's registry
/// (`vendetta_base::settings::shared`): `yes`; `enforced`, only the
/// coordinator while joined; `some`, a table with shared keys below it.
fn annotate_shared(schema: &mut Value, path: &[&str]) {
    let schema = real_mut(schema);
    if let Some(named) = schema
        .get_mut("additionalProperties")
        .filter(|v| v.is_object())
    {
        let inner = [path, &["*"]].concat();
        mark(named, &inner);
        annotate_shared(named, &inner);
    }
    if let Some(items) = schema.get_mut("items").filter(|v| v.is_object()) {
        annotate_shared(items, path);
    }
    let Some(props) = schema.get_mut("properties").and_then(Value::as_object_mut) else {
        return;
    };
    for (name, field) in props.iter_mut() {
        let inner = [path, &[name.as_str()]].concat();
        mark(field, &inner);
        annotate_shared(field, &inner);
    }
}

fn mark(field: &mut Value, path: &[&str]) {
    use vendetta_base::settings::shared::{Sharing, partly_shared, sharing};
    let shared = match sharing(path) {
        Sharing::Shared => "yes",
        Sharing::Enforced => "enforced",
        Sharing::HostOnly if partly_shared(path) => "some",
        Sharing::HostOnly => return,
    };
    if let Some(map) = field.as_object_mut() {
        map.insert("x-shared".into(), shared.into());
    }
}

/// A schema without its `null` alternative.
fn real_mut(schema: &mut Value) -> &mut Value {
    for key in ["anyOf", "oneOf"] {
        let index = schema[key].as_array().and_then(|choices| {
            (choices.len() == 2)
                .then(|| choices.iter().position(|c| c["type"] != "null"))
                .flatten()
        });
        if let Some(index) = index {
            return &mut schema[key][index];
        }
    }
    schema
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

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

    /// Every key the shared layer's registry names is one `config.toml`
    /// takes (a plugin's own keys aside, which its table holds).
    #[test]
    fn the_shared_registry_names_real_keys() {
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
}
