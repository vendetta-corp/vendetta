//! A shipped plugin's `[plugins.NAME]` keys as a schema,
//! `docs/schema/plugins/NAME.schema.json`, from its settings type. The worker's
//! config schema folds each file in, so `tests/config_docs.py` documents and checks
//! a plugin's keys as it does the core's.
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
}
