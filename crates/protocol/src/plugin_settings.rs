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

/// The dotted keys `schema`, a plugin's settings schema, marks `x-shared`;
/// an error for a mark on a key never shared, or on a table holding one.
pub fn shared_keys(schema: &Value) -> Result<Vec<String>, String> {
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

fn marked(node: &Value, path: &mut Vec<String>, found: &mut Vec<String>) -> Result<(), String> {
    for (name, field) in node["properties"].as_object().into_iter().flatten() {
        path.push(name.clone());
        if field.get("x-shared") == Some(&Value::Bool(true)) {
            let key = path.join(".");
            if let Some(why) = crate::shared_keys::undeclarable(&key) {
                return Err(format!("x-shared on {why}"));
            }
            names(field, &key)?;
            found.push(key);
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
pub fn declarations(dir: &Path) -> Result<Vec<(String, Vec<String>)>, String> {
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
pub fn shared_table(declarations: &[(String, Vec<String>)]) -> String {
    let mut text = String::from(
        "//! Generated from docs/schema/plugins/*.schema.json by `python3 tests/config_docs.py --write`; do not edit.\n\
         //! Each shipped plugin's keys a coordinator may share (`x-shared`), dotted below `[plugins.NAME]`.\n\n\
         /// Each shipped plugin with settings, and its shared keys.\n\
         #[rustfmt::skip]\n\
         pub const SHIPPED: &[(&str, &[&str])] = &[\n",
    );
    for (name, keys) in declarations {
        let keys: Vec<String> = keys.iter().map(|key| format!("{key:?}")).collect();
        text.push_str(&format!("    ({name:?}, &[{}]),\n", keys.join(", ")));
    }
    text.push_str("];\n");
    text
}
