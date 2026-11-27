//! What a machine's Claude has of its own among the names the admin shares:
//! its own skill or server of the same name wins, so the admin's is left out
//! of the machine's target. Read from its Claude's skills folders and
//! user-scope servers; only the names asked about are said.
use serde_json::{Value, json};
use std::{collections::BTreeSet, path::PathBuf};

pub fn clashes(names: &Value) -> Value {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let config = std::env::var_os("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .or_else(|| home.as_ref().map(|home| home.join(".claude")));
    let mut skills = BTreeSet::new();
    for folder in [
        config.as_ref().map(|config| config.join("skills")),
        home.as_ref().map(|home| home.join(".agents/skills")),
    ]
    .into_iter()
    .flatten()
    {
        if let Ok(entries) = std::fs::read_dir(folder) {
            skills.extend(entries.flatten().filter_map(|entry| {
                entry
                    .path()
                    .join("SKILL.md")
                    .is_file()
                    .then(|| entry.file_name().to_string_lossy().into_owned())
            }));
        }
    }
    let json_path = match std::env::var_os("CLAUDE_CONFIG_DIR") {
        Some(dir) => PathBuf::from(dir).join(".claude.json"),
        None => home
            .as_ref()
            .map(|home| home.join(".claude.json"))
            .unwrap_or_default(),
    };
    let servers: BTreeSet<String> = std::fs::read(json_path)
        .ok()
        .and_then(|raw| serde_json::from_slice::<Value>(&raw).ok())
        .and_then(|config| config["mcpServers"].as_object().cloned())
        .map(|map| map.keys().cloned().collect())
        .unwrap_or_default();
    json!({"skills": asked(names, "skills", &skills), "mcp": asked(names, "mcp", &servers)})
}

fn asked(names: &Value, key: &str, have: &BTreeSet<String>) -> Vec<String> {
    names[key]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|name| have.contains(*name))
        .map(str::to_owned)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_asked_names_it_has_are_said() {
        let have = BTreeSet::from(["mine".to_owned(), "other".to_owned()]);
        let names = json!({"skills": ["mine", "admins"], "mcp": "not a list"});
        assert_eq!(asked(&names, "skills", &have), ["mine"]);
        assert!(asked(&names, "mcp", &have).is_empty());
    }
}
