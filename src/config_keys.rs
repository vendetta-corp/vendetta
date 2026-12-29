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
        vendetta_protocol_rt::shared_keys::worker_registry().with_shipped(shipped_declarations());
    mark_shared(&mut schema, &mut Vec::new(), &registry);
    schema
}

#[cfg(test)]
/// The shipped plugins' shared keys, from their `docs/schema/plugins` files.
fn shipped_declarations() -> vendetta_protocol::shared_keys::Declarations {
    let dir =
        Path::new(&std::env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("docs/schema/plugins");
    vendetta_protocol::plugin_settings::declarations(&dir).unwrap_or_else(|error| panic!("{error}"))
}

#[cfg(test)]
/// Marks each key below `node`, at `path` (`*` any name), `x-shared`: `yes`
/// (applies at once); `confirm` (applies once confirmed on that worker);
/// `enforced` (`[[placement]]`, only the coordinator's while joined); `some`
/// (a table with both at-once and confirmed keys below it). A local key has none.
fn mark_shared(
    node: &mut Value,
    path: &mut Vec<String>,
    registry: &vendetta_protocol::shared_keys::Registry,
) {
    use vendetta_base::settings::shared::{Sharing, partly_shared};
    if !path.is_empty() {
        let parts: Vec<&str> = path.iter().map(String::as_str).collect();
        let enforced = parts
            .first()
            .is_some_and(|first| vendetta_protocol::config::ENFORCED.contains(first));
        // A map whose every entry applies at once is `yes` whole.
        let map = node
            .get("additionalProperties")
            .is_some_and(serde_json::Value::is_object)
            && registry.sharing(&[parts.as_slice(), &["*"]].concat()) == Sharing::AtOnce;
        let shared = if enforced {
            "enforced"
        } else {
            match registry.sharing(&parts) {
                Sharing::AtOnce => "yes",
                Sharing::Confirmed if map => "yes",
                Sharing::Confirmed if partly_shared(&parts) || registry.shared_below(&parts) => {
                    "some"
                }
                Sharing::Confirmed => "confirm",
                Sharing::Local => "",
            }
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

/// `config.toml`'s schema as `docs/schema/config.schema.json` holds it, the
/// shipped plugins' own keys included; `config_reference_is_current` keeps it so.
static CONFIG: std::sync::LazyLock<Value> = std::sync::LazyLock::new(|| {
    serde_json::from_str(include_str!("../docs/schema/config.schema.json"))
        .expect("docs/schema/config.schema.json is JSON")
});

/// A dotted key's parts, a quoted one whole: `hosts."git.example.com".kind` has
/// three. Any character but a dot needs no quotes, which a shell takes away.
pub(crate) fn parts(key: &str) -> anyhow::Result<Vec<String>> {
    let mut parts = vec![String::new()];
    let mut quote = None;
    for character in key.trim().chars() {
        match (quote, character) {
            (Some(open), close) if open == close => quote = None,
            (None, '"' | '\'') => quote = Some(character),
            (None, '.') => parts.push(String::new()),
            _ => parts.last_mut().expect("one part").push(character),
        }
    }
    anyhow::ensure!(
        quote.is_none() && parts.iter().all(|part| !part.is_empty()),
        "{key:?} is no key: write it as teams.idle_after"
    );
    Ok(parts)
}

/// `parts` with a name that holds dots put together again where `config` has it:
/// `hosts.git.example.com.kind`, its quotes gone, is `hosts."git.example.com".kind`.
pub(crate) fn rejoined(parts: Vec<String>, config: &toml::Table) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    let mut at = Some(config);
    let mut rest = parts.as_slice();
    while !rest.is_empty() {
        let taken = (1..=rest.len())
            .find(|&count| at.is_some_and(|table| table.contains_key(&rest[..count].join("."))))
            .unwrap_or(1);
        let name = rest[..taken].join(".");
        at = at
            .and_then(|table| table.get(&name))
            .and_then(toml::Value::as_table);
        found.push(name);
        rest = &rest[taken..];
    }
    found
}

/// `parts` as a dotted key, a part that holds a dot in quotes.
pub(crate) fn dotted<S: AsRef<str>>(parts: &[S]) -> String {
    parts
        .iter()
        .map(|part| match part.as_ref() {
            part if part.contains('.') => format!("\"{part}\""),
            part => part.to_owned(),
        })
        .collect::<Vec<_>>()
        .join(".")
}

/// `node` and each form it may take (`anyOf`, `oneOf`), nested ones too.
fn forms(node: &Value) -> Vec<&Value> {
    let mut all = vec![node];
    let mut at = 0;
    while at < all.len() {
        for choice in ["anyOf", "oneOf"] {
            all.extend(all[at][choice].as_array().into_iter().flatten());
        }
        at += 1;
    }
    all
}

/// One key of `config.toml`, as its schema has it.
#[derive(Clone, Copy)]
pub(crate) struct Node(&'static Value);

/// The key at `parts` (any part a name), if `config.toml` has it.
pub(crate) fn node<S: AsRef<str>>(parts: &[S]) -> Option<Node> {
    parts
        .iter()
        .try_fold(Node(&CONFIG), |at, part| at.child(part.as_ref()))
}

impl Node {
    pub(crate) fn child(self, name: &str) -> Option<Self> {
        let forms = forms(self.0);
        // A key by its own name in any form comes before a map's any name.
        forms
            .iter()
            .find_map(|form| form["properties"].get(name))
            .or_else(|| {
                forms
                    .iter()
                    .find_map(|form| form.get("additionalProperties"))
                    .filter(|named| named.is_object())
            })
            .map(Self)
    }

    /// The keys it lists by name, in order; a map's names are the owner's.
    pub(crate) fn children(self) -> Vec<(&'static str, Self)> {
        let mut found: Vec<(&'static str, Self)> = Vec::new();
        for form in forms(self.0) {
            for (name, node) in form["properties"].as_object().into_iter().flatten() {
                if !found.iter().any(|(known, _)| known == name) {
                    found.push((name, Self(node)));
                }
            }
        }
        found
    }

    /// Whether it takes `kind`: `string`, `boolean`, `integer`, `number`, `array`, or `object`.
    pub(crate) fn takes(self, kind: &str) -> bool {
        forms(self.0).iter().any(|form| match &form["type"] {
            Value::String(one) => one == kind,
            Value::Array(kinds) => kinds.iter().any(|one| one == kind),
            _ => kind == "string" && form["const"].is_string(),
        })
    }

    /// Whether it is a table alone, which has keys and no value of its own.
    pub(crate) fn is_table(self) -> bool {
        self.takes("object")
            && !["string", "boolean", "integer", "number", "array"]
                .iter()
                .any(|kind| self.takes(kind))
    }

    /// Whether it is a list of tables, `[[NAME]]`.
    pub(crate) fn is_tables(self) -> bool {
        self.items().is_some_and(|items| items.takes("object"))
    }

    /// What each of its list's entries is.
    pub(crate) fn items(self) -> Option<Self> {
        forms(self.0)
            .iter()
            .find_map(|form| form.get("items"))
            .map(Self)
    }

    /// The words it takes and no other, if it is a choice of them.
    pub(crate) fn choices(self) -> Vec<&'static str> {
        let forms = forms(self.0);
        let mut words = Vec::new();
        for form in &forms {
            words.extend(
                form["enum"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str),
            );
            words.extend(form["const"].as_str());
        }
        let free = forms.iter().any(|form| {
            form["enum"].is_null() && form["const"].is_null() && form["type"] == "string"
        });
        if free { Vec::new() } else { words }
    }

    /// What it sets, in one line.
    pub(crate) fn description(self) -> String {
        let text = self.0["description"].as_str().unwrap_or_default();
        let text = text.split("\n\n").next().unwrap_or_default();
        text.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    /// The keys a plugin's table must have for the plugin to start.
    pub(crate) fn needs(self) -> Vec<&'static str> {
        self.0["x-needs"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect()
    }

    /// Its guide on the docs site, for a plugin's table.
    pub(crate) fn docs(self) -> Option<&'static str> {
        self.0["x-docs"].as_str()
    }

    /// Whether it says where a credential is: `{ env }`, `{ command }`, or `{ secret }`.
    pub(crate) fn is_source(self) -> bool {
        self.is_table() && self.shape_with("secret").is_some()
    }

    /// For a table that takes one of several shapes (`{ env }`, `{ command }`, or
    /// `{ secret }`): the keys of the shape that has `key`.
    pub(crate) fn shape_with(self, key: &str) -> Option<Vec<&'static str>> {
        let shapes: Vec<&serde_json::Map<String, Value>> = forms(self.0)
            .into_iter()
            .filter(|form| form["additionalProperties"] == false)
            .filter_map(|form| form["properties"].as_object())
            .collect();
        if shapes.len() < 2 {
            return None;
        }
        shapes
            .iter()
            .find(|shape| shape.contains_key(key))
            .map(|shape| shape.keys().map(String::as_str).collect())
    }

    /// Its default, as TOML writes it.
    pub(crate) fn default(self) -> Option<String> {
        match self.0.get("default")? {
            Value::Null => None,
            Value::Object(table) if table.is_empty() => None,
            value => toml::Value::try_from(value)
                .ok()
                .map(|value| value.to_string()),
        }
    }

    /// What is wrong with `value` for it, in one line; none when it fits.
    pub(crate) fn problem(self, value: &toml::Value) -> Option<String> {
        let choices = self.choices();
        if !choices.is_empty() && !value.as_str().is_some_and(|word| choices.contains(&word)) {
            return Some(format!("it takes {}", listed(&choices)));
        }
        let json = serde_json::to_value(value).ok()?;
        let error = jsonschema::validate(self.0, &json).err()?;
        if self.is_table() && forms(self.0).len() > 1 {
            let keys: Vec<&str> = self.children().into_iter().map(|(name, _)| name).collect();
            return Some(format!("it takes a table with {}", listed(&keys)));
        }
        let at = error.instance_path().to_string();
        let at = at.trim_start_matches('/').replace('/', ".");
        let said = match error.kind() {
            jsonschema::error::ValidationErrorKind::Type { .. } if at.is_empty() => {
                let kinds: Vec<&str> = [
                    ("boolean", "on or off"),
                    ("integer", "a whole number"),
                    ("number", "a number"),
                    ("array", "a list"),
                    ("string", "text"),
                ]
                .into_iter()
                .filter(|(kind, _)| self.takes(kind))
                .map(|(_, said)| said)
                .collect();
                format!("it takes {}", listed(&kinds))
            }
            // Never its text, which may be a token.
            _ => error.masked_with("this value").to_string(),
        };
        Some(if at.is_empty() {
            said
        } else {
            format!("{at}: {said}")
        })
    }
}

/// `a, b, or c`.
pub(crate) fn listed<S: AsRef<str>>(words: &[S]) -> String {
    let words: Vec<&str> = words.iter().map(AsRef::as_ref).collect();
    match words.as_slice() {
        [] => String::new(),
        [one] => (*one).to_owned(),
        [one, two] => format!("{one} or {two}"),
        [rest @ .., last] => format!("{}, or {last}", rest.join(", ")),
    }
}

/// The word of `known` nearest to `word`, when one is near enough to be a typo of it.
pub(crate) fn nearest<'a>(word: &str, known: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
    known
        .into_iter()
        .map(|candidate| (strsim::jaro_winkler(word, candidate), candidate))
        .filter(|(score, _)| *score > 0.84)
        .max_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, candidate)| candidate)
}

/// Whether `parts` is in a table whose keys another program reads and checks: the
/// chooser's `[tui]`, the deploy scripts' `[deploy]`.
pub(crate) fn free(parts: &[String]) -> bool {
    parts.len() > 1 && matches!(parts[0].as_str(), "tui" | "deploy")
}

/// Why `parts` names no key: the first part that is none, and the key it may be a typo of.
pub(crate) fn unknown(parts: &[String]) -> String {
    let known = (1..=parts.len())
        .take_while(|&to| node(&parts[..to]).is_some())
        .count();
    let wrong = dotted(&parts[..(known + 1).min(parts.len())]);
    let siblings = node(&parts[..known])
        .map(Node::children)
        .unwrap_or_default();
    let near = parts.get(known).and_then(|part| {
        nearest(part, siblings.iter().map(|(name, _)| *name)).map(|near| {
            let mut path = parts[..known].to_vec();
            path.push(near.to_owned());
            path.extend(parts[known + 1..].iter().cloned());
            path
        })
    });
    match near {
        Some(near) => format!("{wrong} is no config key; did you mean {}?", dotted(&near)),
        None if known == 0 => {
            format!(
                "{wrong} is no config key: `vendetta config show` and docs/configuration-keys.md list them"
            )
        }
        None => format!(
            "{wrong} is no config key; {} takes {}",
            dotted(&parts[..known]),
            listed(&siblings.iter().map(|(name, _)| *name).collect::<Vec<_>>())
        ),
    }
}

/// The default of `config.toml`'s key `key` (dotted, any part a name), as
/// TOML writes it; none when it has none or is unknown.
#[cfg(test)]
pub(crate) fn default_of(key: &str) -> Option<String> {
    node(&parts(key).ok()?)?.default()
}

/// Whether `config.toml` takes the key `key` (dotted, any part a name).
#[cfg(test)]
pub(crate) fn known(key: &str) -> bool {
    parts(key).is_ok_and(|parts| node(&parts).is_some())
}

#[cfg(test)]
fn schema<T: schemars::JsonSchema>() -> Value {
    let settings = schemars::generate::SchemaSettings::draft2020_12().with(|settings| {
        settings.inline_subschemas = true;
    });
    settings
        .into_generator()
        .into_root_schema_for::<T>()
        .to_value()
}

/// The docs page `plugins/NAME/PLUGIN.md` names for its plugin.
#[cfg(test)]
fn guide(name: &str) -> Value {
    let file = Path::new(&std::env::var_os("CARGO_MANIFEST_DIR").unwrap())
        .join("plugins")
        .join(name)
        .join("PLUGIN.md");
    std::fs::read_to_string(&file)
        .unwrap_or_default()
        .lines()
        .find_map(|line| line.strip_prefix("docs:"))
        .map_or(Value::Null, |page| page.trim().into())
}

/// `[plugins.NAME]` of each plugin Vendetta ships, from its
/// `docs/schema/plugins/NAME.schema.json` (each plugin's `settings_schema_is_current`
/// writes it): the worker's `command`, `enabled`, and `source`, then the plugin's own keys, and no
/// other. A plugin Vendetta does not ship takes the manifest keys and its own.
#[cfg(test)]
fn with_plugins(mut config: Value) -> Value {
    let dir =
        Path::new(&std::env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("docs/schema/plugins");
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
                // Not `required`: a plugin turned off may lack them.
                "x-needs": own.get("required").cloned().unwrap_or_else(|| Value::Array(Vec::new())),
                "x-docs": guide(name),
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

    fn root() -> PathBuf {
        PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap())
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

    #[test]
    fn a_name_with_dots_is_found_with_its_quotes_gone() {
        let config: toml::Table =
            toml::from_str("[plugins.git-proxy.hosts.'git.example.dev']\npush = true\n").unwrap();
        let key = "plugins.git-proxy.hosts.git.example.dev.push";
        let found = rejoined(parts(key).unwrap(), &config);
        assert_eq!(found[3], "git.example.dev");
        assert_eq!(
            dotted(&found),
            "plugins.git-proxy.hosts.\"git.example.dev\".push"
        );
        assert_eq!(parts(&dotted(&found)).unwrap(), found);
        assert_eq!(
            parts("keys.vendetta:chooser").unwrap()[1],
            "vendetta:chooser"
        );
        assert!(parts("teams..x").is_err());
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
        use vendetta_base::settings::shared::{AT_ONCE, CONFIRMED, LOCAL};
        let text = std::fs::read_to_string(root().join("docs/configuration-keys.md")).unwrap();
        for pattern in AT_ONCE.iter().chain(CONFIRMED).chain(LOCAL) {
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
        use vendetta_base::settings::shared::{AT_ONCE, CONFIRMED, LOCAL};
        for pattern in AT_ONCE.iter().chain(CONFIRMED).chain(LOCAL) {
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
        assert_eq!(schema["properties"]["vms"]["x-shared"], "confirm");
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
