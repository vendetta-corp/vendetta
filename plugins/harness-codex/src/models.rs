//! What Codex's `/model` picker offers, read fresh from its models cache.

use serde_json::Value;
use std::{fs::File, io::Read, path::Path};

const CACHE_BYTES: u64 = 4 * 1024 * 1024;

/// What Codex's `/model` picker lists for its home `home`: the cached models
/// it shows, by priority.
pub(crate) fn listed(home: &Path) -> Vec<String> {
    let Some(cache) = read_json(&home.join("models_cache.json"), CACHE_BYTES) else {
        return Vec::new();
    };
    let mut listed: Vec<_> = cache["models"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|model| model["visibility"] == "list")
        .filter_map(|model| {
            Some((
                model["priority"].as_i64().unwrap_or(i64::MAX),
                label(&model["slug"])?,
            ))
        })
        .collect();
    listed.sort_by_key(|(priority, _)| *priority);
    listed.into_iter().map(|(_, slug)| slug).collect()
}

/// A regular file of at most `limit` bytes, as JSON.
fn read_json(path: &Path, limit: u64) -> Option<Value> {
    let file = File::open(path).ok()?;
    let metadata = file.metadata().ok()?;
    if !metadata.is_file() || metadata.len() > limit {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > limit {
        return None;
    }
    serde_json::from_slice(&bytes).ok()
}

/// A short single-line string.
fn label(value: &Value) -> Option<String> {
    value
        .as_str()
        .filter(|text| !text.is_empty() && text.len() <= 128 && !text.chars().any(char::is_control))
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;

    fn write(path: &Path, value: &Value) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, value.to_string()).unwrap();
    }

    #[test]
    fn codex_offers_its_listed_models_by_priority() {
        let home = tempfile::tempdir().unwrap();
        let home = home.path();
        assert!(listed(home).is_empty());
        fs::write(home.join("models_cache.json"), "[").unwrap();
        assert!(listed(home).is_empty());
        write(&home.join("models_cache.json"), &json!({"models": []}));
        assert!(listed(home).is_empty());
        write(
            &home.join("models_cache.json"),
            &json!({"models": [
                {"slug": "gpt-luna", "visibility": "list", "priority": 9},
                {"slug": "gpt-reserve", "visibility": "hide", "priority": 4},
                {"slug": "gpt-astra", "visibility": "list", "priority": 2},
                {"visibility": "list", "priority": 1},
            ]}),
        );
        assert_eq!(listed(home), ["gpt-astra", "gpt-luna"]);
    }
}
