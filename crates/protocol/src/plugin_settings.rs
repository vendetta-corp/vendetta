//! A shipped plugin's `[plugins.NAME]` keys as a schema,
//! `docs/schema/plugins/NAME.schema.json`, from its settings type. The worker's
//! config schema folds each file in, so `tests/config_docs.py` documents and checks
//! a plugin's keys as it does the core's. A field a coordinator may share is marked
//! `#[schemars(extend("x-shared" = true))]`; [`shared_table`] gathers the marks into
//! `crate::plugin_shared_keys`, which the worker and coordinator read at runtime.
use schemars::{JsonSchema, transform::Transform};
use serde_json::Value;
use std::path::{Path, PathBuf};

/// The schema of `T`, a plugin's settings type. Every table in it is closed: a key
/// the type does not name is one the plugin never reads.
pub fn settings_schema<T: JsonSchema>() -> Value {
    let settings = schemars::generate::SchemaSettings::draft2020_12().with(|settings| {
        settings.inline_subschemas = true;
    });
    let mut schema = settings.into_generator().into_root_schema_for::<T>();
    Closed.transform(&mut schema);
    let mut value = schema.to_value();
    if let Some(root) = value.as_object_mut() {
        root.remove("$schema");
        root.remove("title");
    }
    value
}

struct Closed;

impl Transform for Closed {
    fn transform(&mut self, schema: &mut schemars::Schema) {
        if let Some(object) = schema.as_object_mut()
            && object.contains_key("properties")
            && !object.contains_key("additionalProperties")
        {
            object.insert("additionalProperties".into(), Value::Bool(false));
        }
        schemars::transform::transform_subschemas(self, schema);
    }
}

/// The repository's `docs/schema/plugins/PLUGIN.schema.json`, from a crate's folder.
fn file(plugin: &str, manifest_dir: &str) -> PathBuf {
    let mut dir = Path::new(manifest_dir);
    while !dir.join("docs/schema").is_dir() {
        dir = dir
            .parent()
            .expect("a crate inside the Vendetta repository");
    }
    dir.join("docs/schema/plugins")
        .join(format!("{plugin}.schema.json"))
}

/// For a plugin's test: `docs/schema/plugins/PLUGIN.schema.json` is `T`'s schema;
/// `UPDATE_SCHEMA=1` rewrites it. Call with `env!("CARGO_MANIFEST_DIR")`.
pub fn check_settings_schema<T: JsonSchema>(plugin: &str, manifest_dir: &str) {
    let path = file(plugin, manifest_dir);
    let expected = serde_json::to_string_pretty(&settings_schema::<T>()).unwrap() + "\n";
    if vendetta_instance::var_os("UPDATE_SCHEMA").is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, &expected).unwrap();
    }
    let current = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(
        current == expected,
        "{} is stale; run python3 tests/config_docs.py --write",
        path.display()
    );
    if let Err(error) = shared_keys(&settings_schema::<T>()) {
        panic!("{plugin}: {error}");
    }
}

/// The leaves `schema`, a plugin's settings schema, marks `x-shared` (a
/// marked table's each key, a map's `*`), dotted, each with the kind of value
/// it takes ([`crate::shared_keys::Kind`]); an error for a mark on a key never
/// shared, on a table holding one, or on a value no kind describes.
pub fn shared_keys(schema: &Value) -> Result<Vec<(String, String)>, String> {
    let mut found = Vec::new();
    marked(schema, &mut Vec::new(), &mut found)?;
    found.sort();
    found.dedup();
    Ok(found)
}

/// The tables and variants directly below `node`.
fn inner(node: &Value) -> impl Iterator<Item = &Value> {
    ["anyOf", "oneOf"]
        .into_iter()
        .filter_map(|key| node.get(key).and_then(Value::as_array))
        .flatten()
        .chain(node.get("items"))
        .chain(
            node.get("additionalProperties")
                .filter(|named| named.is_object()),
        )
}

fn marked(
    node: &Value,
    path: &mut Vec<String>,
    found: &mut Vec<(String, String)>,
) -> Result<(), String> {
    for (name, field) in node["properties"].as_object().into_iter().flatten() {
        path.push(name.clone());
        if field.get("x-shared") == Some(&Value::Bool(true)) {
            let key = path.join(".");
            if let Some(why) = crate::shared_keys::undeclarable(&key) {
                return Err(format!("x-shared on {why}"));
            }
            names(field, &key)?;
            shared_leaves(field, &key, found)?;
        } else {
            marked(field, path, found)?;
        }
        path.pop();
    }
    for node in inner(node) {
        marked(node, path, found)?;
    }
    Ok(())
}

/// The leaves of `node`, at `key`, marked shared: each with its kind.
fn shared_leaves(node: &Value, key: &str, found: &mut Vec<(String, String)>) -> Result<(), String> {
    if let Some(properties) = node.get("properties").and_then(Value::as_object) {
        for (name, field) in properties {
            shared_leaves(field, &format!("{key}.{name}"), found)?;
        }
        return Ok(());
    }
    if let Some(named) = node
        .get("additionalProperties")
        .filter(|named| named.is_object())
    {
        return shared_leaves(named, &format!("{key}.*"), found);
    }
    found.push((
        key.to_owned(),
        kind(node).map_err(|why| format!("x-shared on {key}: {why}"))?,
    ));
    Ok(())
}

/// The kind of value `node` takes, as [`crate::shared_keys::Kind::parse`] reads it.
fn kind(node: &Value) -> Result<String, String> {
    let choices: Option<Vec<&str>> = node
        .get("oneOf")
        .or_else(|| node.get("anyOf"))
        .and_then(Value::as_array)
        .map(|choices| {
            choices
                .iter()
                .filter_map(|choice| choice.get("const").and_then(Value::as_str))
                .collect()
        })
        .or_else(|| {
            node.get("enum")
                .and_then(Value::as_array)
                .map(|values| values.iter().filter_map(Value::as_str).collect())
        });
    if let Some(choices) = choices.filter(|choices| !choices.is_empty()) {
        return Ok(format!("one of {}", choices.join(" ")));
    }
    let types: Vec<&str> = match node.get("type") {
        Some(Value::String(one)) => vec![one.as_str()],
        Some(Value::Array(many)) => many.iter().filter_map(Value::as_str).collect(),
        _ => Vec::new(),
    };
    let types: Vec<&str> = types.into_iter().filter(|kind| *kind != "null").collect();
    let bound = |name: &str| node.get(name).and_then(Value::as_f64);
    match types.as_slice() {
        ["boolean"] => Ok("bool".into()),
        ["string"] => Ok("string".into()),
        ["integer"] => {
            let max = match node.get("format").and_then(Value::as_str) {
                Some("uint8") => Some(u8::MAX as f64),
                Some("uint16") => Some(u16::MAX as f64),
                Some("uint32") => Some(u32::MAX as f64),
                _ => None,
            };
            let min = bound("minimum").map_or("-".into(), |min| (min.ceil() as i64).to_string());
            let max = bound("maximum")
                .or(max)
                .map_or("-".into(), |max| (max.floor() as i64).to_string());
            Ok(format!("integer {min} {max}"))
        }
        ["number"] => {
            let side = |name: &str| bound(name).map_or("-".into(), |at| at.to_string());
            Ok(format!("number {} {}", side("minimum"), side("maximum")))
        }
        _ => Err(format!("no kind of shared value takes {node}")),
    }
}

/// An error when a table `key`, marked shared, holds a key never shared.
fn names(node: &Value, key: &str) -> Result<(), String> {
    for (name, field) in node["properties"].as_object().into_iter().flatten() {
        if let Some(never) = crate::shared_keys::never_shared(name) {
            return Err(format!(
                "x-shared on {key}, whose {name} names a {never} of this host's: it is never shared"
            ));
        }
        names(field, key)?;
    }
    for node in inner(node) {
        names(node, key)?;
    }
    Ok(())
}

/// The shipped plugins' declared keys, from their schema files in `dir`
/// (`docs/schema/plugins`), by name, as [`crate::shared_keys::Registry::with_shipped`] takes them.
pub fn declarations(dir: &Path) -> Result<crate::shared_keys::Declarations, String> {
    let mut plugins = Vec::new();
    for entry in std::fs::read_dir(dir).map_err(|error| error.to_string())? {
        let path = entry.map_err(|error| error.to_string())?.path();
        let Some(name) = path
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| name.strip_suffix(".schema.json"))
        else {
            continue;
        };
        let text = std::fs::read_to_string(&path).map_err(|error| error.to_string())?;
        let schema: Value = serde_json::from_str(&text).map_err(|error| error.to_string())?;
        let keys = shared_keys(&schema).map_err(|error| format!("{name}: {error}"))?;
        plugins.push((name.to_owned(), keys));
    }
    plugins.sort();
    Ok(plugins)
}

/// `crate::plugin_shared_keys`' text for `declarations`.
pub fn shared_table(declarations: &crate::shared_keys::Declarations) -> String {
    let mut text = String::from(
        "//! Generated from docs/schema/plugins/*.schema.json by `python3 tests/config_docs.py --write`; do not edit.\n\
         //! Each shipped plugin's leaves a coordinator may share (`x-shared`), dotted below\n\
         //! `[plugins.NAME]`, `*` any name, each with its kind (`crate::shared_keys::Kind`).\n\n\
         /// Each shipped plugin with settings, and its shared leaves.\n\
         #[rustfmt::skip]\n\
         pub const SHIPPED: &[(&str, &[(&str, &str)])] = &[\n",
    );
    for (name, keys) in declarations {
        let keys: Vec<String> = keys
            .iter()
            .map(|(key, kind)| format!("({key:?}, {kind:?})"))
            .collect();
        text.push_str(&format!("    ({name:?}, &[{}]),\n", keys.join(", ")));
    }
    text.push_str("];\n");
    text
}
